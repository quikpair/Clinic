#!/usr/bin/env bash
# Nightly ClinicFlow 2 backup on the VPS (root, from clinicflow2-backup.timer). Installed by install.sh.
#
# What: every Postgres database owned by the clinicflow2 role (control, shared, one per company) as pg_dump custom
# format, plus the data folder (uploaded documents, the sealing key, the device id).
# How: one tar, compressed, encrypted with a fresh random key; that key is encrypted to deploy/backup-public.pem.
# The server can make backups but cannot read them: the private key stays with the owner (restore.sh).
# Where: /var/backups/clinicflow2/<UTC time>/ — the 14 newest are kept.
set -euo pipefail
ROOT=/var/www/clinicflow2
OUT=/var/backups/clinicflow2
PUB="$ROOT/shared/backup-public.pem"
KEEP=14
STAMP="$(date -u +%Y-%m-%dT%H%MZ)"

umask 077
mkdir -p "$OUT"
WORK="$(mktemp -d /run/clinicflow2-backup.XXXXXX)"   # tmpfs: plain dumps never touch the disk
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$WORK/db"
DBS="$(runuser -u postgres -- psql -Atc "SELECT datname FROM pg_database WHERE NOT datistemplate AND pg_get_userbyid(datdba) = 'clinicflow2' ORDER BY 1")"
for db in $DBS; do
  runuser -u clinicflow2 -- pg_dump --format=custom --no-owner --dbname="$db" > "$WORK/db/$db.dump"
done
tar -C "$ROOT" -cf "$WORK/data.tar" data
printf 'ClinicFlow 2 backup %s\ndatabases: %s\n' "$STAMP" "$(echo $DBS)" > "$WORK/README.txt"

openssl rand -out "$WORK/key" 32
DEST="$OUT/$STAMP"
mkdir -p "$DEST.partial"
tar -C "$WORK" -cf - README.txt db data.tar | zstd -q -10 \
  | openssl enc -aes-256-cbc -pbkdf2 -iter 100000 -salt -pass "file:$WORK/key" -out "$DEST.partial/backup.tar.zst.enc"
openssl pkeyutl -encrypt -pubin -inkey "$PUB" -pkeyopt rsa_padding_mode:oaep -in "$WORK/key" -out "$DEST.partial/key.enc"
( cd "$DEST.partial" && sha256sum backup.tar.zst.enc key.enc > SHA256SUMS )
mv "$DEST.partial" "$DEST"

# Keep the newest $KEEP.
ls -1d "$OUT"/20*/ 2>/dev/null | sort | head -n -"$KEEP" | xargs -r rm -rf
rm -rf "$OUT"/*.partial
SIZE="$(du -sh "$DEST" | cut -f1)"
echo "$STAMP ok $SIZE $(echo $DBS | wc -w) databases" | tee -a "$OUT/history.log"
