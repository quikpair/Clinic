#!/usr/bin/env bash
# Keeps a second copy of every backup in a storage bucket (Cloudflare R2, Backblaze B2, S3), away from this server.
# Run on the server as root:  backup-offsite.sh on | off | status
#   on             asks for the bucket and its key (the secret is hidden), tries them, saves them, and makes a backup
#   off            stops copying; what is in the bucket stays
#   status         whether it is on (never the key)
#   copy <folder>  used by backup.sh after each backup
# The copies are encrypted like the ones here: whoever has the bucket cannot open them. Nothing here deletes old copies;
# a lifecycle rule in the bucket does that (deploy/README.md).
set -euo pipefail
# Not in clinicflow2.env: the app has no business with this key.
SETTINGS="${CF_OFFSITE:-/var/www/clinicflow2/shared/backup-offsite.env}"
QUIKPAIR_ENV="${QUIKPAIR_ENV:-/var/www/Quickpair/.env}"
BACKUP="${CF_BACKUP:-systemctl start clinicflow2-backup.service}"
SCHEME="${CF_SCHEME:-https}"
umask 077

fail() { echo "Stopped: $*" >&2; exit 1; }
value() { [ -r "$1" ] || return 0; { grep -E "^$2=" "$1" || true; } | tail -n 1 | cut -d= -f2- | tr -d "\"'\r"; }
load() { ENDPOINT="$(value "$SETTINGS" ENDPOINT)"; BUCKET="$(value "$SETTINGS" BUCKET)"; KEY_ID="$(value "$SETTINGS" KEY_ID)"; SECRET="$(value "$SETTINGS" SECRET)"; }

# s3 <name in the bucket> <curl options...>. The key goes to curl on its standard input, so it never shows in the list
# of running programs.
s3() {
  local name="$1"; shift
  printf 'user = "%s:%s"\naws-sigv4 = "aws:amz:auto:s3"\nurl = "%s://%s/%s/%s"\n' "$KEY_ID" "$SECRET" "$SCHEME" "$ENDPOINT" "$BUCKET" "$name" \
    | curl -fsS --connect-timeout 20 --retry 3 -K - "$@"
}
# The storage compares the checksum and refuses a file that was damaged on the way.
put() { s3 "$2" -o /dev/null -T "$1" -H "Content-MD5: $(openssl dgst -md5 -binary "$1" | openssl base64)"; }

case "${1:-}" in
copy)
  [ -f "$SETTINGS" ] || exit 0
  load
  # SHA256SUMS last: a folder that has it is complete.
  for f in backup.tar.zst.enc key.enc SHA256SUMS; do put "$2/$f" "clinicflow2/$(basename "$2")/$f"; done
  ;;
on)
  known="$(value "$QUIKPAIR_ENV" AWS_ENDPOINT)"; known="${known#*://}"; known="${known%%/*}"
  echo "Use a bucket and a key of their own for the backups, not Quikpair's (deploy/README.md)."
  read -rp "Storage address${known:+ [$known]}: " ENDPOINT; ENDPOINT="${ENDPOINT:-$known}"; ENDPOINT="${ENDPOINT#*://}"; ENDPOINT="${ENDPOINT%/}"
  read -rp "Bucket name: " BUCKET
  read -rp "Access key ID: " KEY_ID
  read -rsp "Secret access key (not shown while you type): " SECRET; echo
  [[ "$ENDPOINT" =~ ^[A-Za-z0-9.:-]+$ ]] || fail "the storage address looks like abc123.r2.cloudflarestorage.com. Nothing was changed"
  [[ "$BUCKET" =~ ^[a-z0-9][a-z0-9.-]+$ ]] || fail "that is not a bucket name. Nothing was changed"
  [[ "$KEY_ID" =~ ^[A-Za-z0-9]+$ && "$SECRET" =~ ^[A-Za-z0-9/+=]+$ ]] || fail "the key or the secret has letters it cannot have. Nothing was changed"

  T="$(mktemp -d)"; trap 'rm -rf "${T:?}"' EXIT
  openssl rand -hex 16 > "$T/out"
  put "$T/out" clinicflow2/test || fail "the storage did not take a test file. Nothing was changed"
  s3 clinicflow2/test -o "$T/in" && cmp -s "$T/out" "$T/in" || fail "the test file did not come back the same. Nothing was changed"
  s3 clinicflow2/test -o /dev/null -X DELETE || echo "The small file clinicflow2/test could not be removed; it can stay."
  printf 'ENDPOINT=%s\nBUCKET=%s\nKEY_ID=%s\nSECRET=%s\n' "$ENDPOINT" "$BUCKET" "$KEY_ID" "$SECRET" > "$SETTINGS.new"
  mv "$SETTINGS.new" "$SETTINGS"
  echo "The storage works. Making a backup and copying it…"
  $BACKUP || fail "saved, but the backup or its copy failed. See: journalctl -u clinicflow2-backup -n 20"
  echo "On. Every backup is now also copied to $BUCKET."
  ;;
off)
  rm -f "$SETTINGS"
  echo "Off. Backups stay on this server only."
  ;;
status)
  if [ -f "$SETTINGS" ]; then load; echo "On: copies go to $BUCKET"; else echo "Off: backups stay on this server only"; fi
  ;;
*) echo "Usage: $0 on | off | status" >&2; exit 2 ;;
esac
