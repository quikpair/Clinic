#!/usr/bin/env bash
# Opens a ClinicFlow 2 backup made by backup.sh. Run it where the private key is (the owner's Mac):
#   deploy/restore.sh <backup folder> <out folder> [private key, default ~/.clinicflow/backup-private.pem]
# The out folder gets README.txt, companies.tsv, db/<database>.dump and data.tar. It then prints the command that brings
# back each company, to run on the server. For everything: restore every database, and unpack data.tar into
# /var/www/clinicflow2 (stop clinicflow2 first, start it after).
set -euo pipefail
SRC="$1"; OUT="$2"; KEY="${3:-$HOME/.clinicflow/backup-private.pem}"
( cd "$SRC" && (sha256sum -c SHA256SUMS 2>/dev/null || shasum -a 256 -c SHA256SUMS) ) >/dev/null
mkdir -p "$OUT"
umask 077
openssl pkeyutl -decrypt -inkey "$KEY" -pkeyopt rsa_padding_mode:oaep -in "$SRC/key.enc" -out "$OUT/.key"
openssl enc -d -aes-256-cbc -pbkdf2 -iter 100000 -pass "file:$OUT/.key" -in "$SRC/backup.tar.zst.enc" | zstd -dq | tar -C "$OUT" -xf -
rm -f "$OUT/.key"
cat "$OUT/README.txt"

# Older backups have no list of companies.
[ -f "$OUT/companies.tsv" ] || exit 0
echo
echo "To bring back one company, pause it in super admin, copy its dump to the server, and run there as postgres:"
while IFS=$'\t' read -r slug name schema label; do
  echo
  echo "$name ($slug)"
  own="clinicflow_t_${slug//-/_}"
  if [ "$schema" != "-" ]; then
    echo "  pg_restore --no-owner --role=clinicflow2 --clean --if-exists --schema=$schema -d clinicflow2_shared clinicflow2_shared.dump"
  elif [ -f "$OUT/db/$own.dump" ]; then
    echo "  pg_restore --no-owner --role=clinicflow2 --clean --if-exists -d $own $own.dump"
  else
    echo "  Not in this backup: its data is in its own database ($label)."
  fi
done < "$OUT/companies.tsv"
