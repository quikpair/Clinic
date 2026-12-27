#!/usr/bin/env bash
# ClinicFlow 2 backup on the VPS (root). Nightly from clinicflow2-backup.timer, or when super admin presses "Back up
# now" (clinicflow2-backup.path sees data/backup-request). Installed by install.sh.
#
# What: every Postgres database owned by the clinicflow2 role (control, shared, one per company) as pg_dump custom
# format, plus the data folder (uploaded documents, the sealing key, the device id; not the logs).
# How: one tar, compressed, encrypted with a fresh random key; that key is encrypted to deploy/backup-public.pem.
# The server can make backups but cannot read them: the private key stays with the owner (restore.sh).
# Where: /var/backups/clinicflow2/<UTC time>/ — the 14 newest are kept. Then to a bucket, if backup-offsite.sh is on.
# history.log lists each run: "<time> ok <size> N databases" or "<time> failed <why>". A copy the app may read is in
# shared/ops/, a folder only root writes to.
set -euo pipefail
ROOT=/var/www/clinicflow2
OUT=/var/backups/clinicflow2
PUB="$ROOT/shared/backup-public.pem"
OPS="$ROOT/shared/ops"
KEEP=14

# First, so that a failure below does not start this again and again.
rm -f /var/www/clinicflow2/data/backup-request

umask 077
mkdir -p "$OUT"
install -d -m 755 "$OPS"
# One at a time; a second one waits for the first.
exec 9>"$OUT/.lock"
flock 9
STAMP="$(date -u +%Y-%m-%dT%H%MZ)"
WORK="$(mktemp -d /run/clinicflow2-backup.XXXXXX)"   # tmpfs: plain dumps never touch the disk
trap 'rm -rf "${WORK:?}"; rm -f /var/www/clinicflow2/shared/ops/running' EXIT
touch "$OPS/running"

make_backup() {
  mkdir -p "$WORK/db"
  DBS="$(runuser -u postgres -- psql -Atc "SELECT datname FROM pg_database WHERE NOT datistemplate AND pg_get_userbyid(datdba) = 'clinicflow2' ORDER BY 1")"
  test -n "$DBS" || { echo "no databases found" >&2; return 1; }
  for db in $DBS; do
    runuser -u clinicflow2 -- pg_dump --format=custom --no-owner --dbname="$db" > "$WORK/db/$db.dump"
  done
  # Which company is where, for restore.sh: account, name, schema in the common database, where its data is.
  runuser -u postgres -- psql -d clinicflow2_control -At -F $'\t' \
    -c "SELECT slug, name, COALESCE(schema_name, '-'), COALESCE(database_label, '-') FROM tenants ORDER BY slug" > "$WORK/companies.tsv"
  tar -C "$ROOT" --exclude=data/logs --exclude=data/backup-request -cf "$WORK/data.tar" data
  printf 'ClinicFlow 2 backup %s\ndatabases: %s\n' "$STAMP" "$(echo $DBS)" > "$WORK/README.txt"

  openssl rand -out "$WORK/key" 32
  DEST="$OUT/$STAMP"
  mkdir -p "$DEST.partial"
  tar -C "$WORK" -cf - README.txt companies.tsv db data.tar | zstd -q -10 \
    | openssl enc -aes-256-cbc -pbkdf2 -iter 100000 -salt -pass "file:$WORK/key" -out "$DEST.partial/backup.tar.zst.enc"
  openssl pkeyutl -encrypt -pubin -inkey "$PUB" -pkeyopt rsa_padding_mode:oaep -in "$WORK/key" -out "$DEST.partial/key.enc"
  ( cd "$DEST.partial" && sha256sum backup.tar.zst.enc key.enc > SHA256SUMS )
  mv "$DEST.partial" "$DEST"

  # Keep the newest $KEEP.
  ls -1d "$OUT"/20*Z/ 2>/dev/null | sort | head -n -"$KEEP" | xargs -r rm -rf
  echo "ok $(du -sh "$DEST" | cut -f1) $(echo $DBS | wc -w) databases" > "$WORK/result"
}

# In a shell of its own: "set -e" is off inside an "if", so its result is taken afterwards.
set +e
( set -e; make_backup ) 2> "$WORK/errors"
CODE=$?
COPIED=0
if [ "$CODE" = 0 ]; then
  bash "$ROOT/shared/backup-offsite.sh" copy "$OUT/$STAMP" 2> "$WORK/errors"
  COPIED=$?
fi
set -e
rm -rf "${OUT:?}"/*.partial
cat "$WORK/errors" >&2
if [ "$COPIED" != 0 ]; then
  CODE=1
  LINE="$STAMP failed Saved on this server, but not copied to the other storage: $(tail -n 1 "$WORK/errors" | tr -s '\n\t' '  ' | cut -c1-200)"
elif [ "$CODE" = 0 ]; then
  LINE="$STAMP $(cat "$WORK/result")"
else
  WHY="$(tail -n 3 "$WORK/errors" | tr -s '\n\t' '  ' | cut -c1-300)"
  LINE="$STAMP failed ${WHY:-stopped with code $CODE}"
fi
echo "$LINE" | tee -a "$OUT/history.log"
tail -n 60 "$OUT/history.log" > "$OPS/history.new"
chmod 644 "$OPS/history.new"
mv "$OPS/history.new" "$OPS/history.log"
exit "$CODE"
