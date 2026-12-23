#!/usr/bin/env bash
# Opens a ClinicFlow 2 backup made by backup.sh. Run it where the private key is (the owner's Mac):
#   deploy/restore.sh <backup folder> <out folder> [private key, default ~/.clinicflow/backup-private.pem]
# The out folder gets README.txt, db/<database>.dump and data.tar. Then, on the server, for each database:
#   pg_restore --no-owner --role=clinicflow2 --clean --if-exists -d <database> db/<database>.dump
# and unpack data.tar into /var/www/clinicflow2 (stop clinicflow2 first, start it after).
set -euo pipefail
SRC="$1"; OUT="$2"; KEY="${3:-$HOME/.clinicflow/backup-private.pem}"
( cd "$SRC" && (sha256sum -c SHA256SUMS 2>/dev/null || shasum -a 256 -c SHA256SUMS) ) >/dev/null
mkdir -p "$OUT"
umask 077
openssl pkeyutl -decrypt -inkey "$KEY" -pkeyopt rsa_padding_mode:oaep -in "$SRC/key.enc" -out "$OUT/.key"
openssl enc -d -aes-256-cbc -pbkdf2 -iter 100000 -pass "file:$OUT/.key" -in "$SRC/backup.tar.zst.enc" | zstd -dq | tar -C "$OUT" -xf -
rm -f "$OUT/.key"
cat "$OUT/README.txt"
