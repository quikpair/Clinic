#!/usr/bin/env bash
# Tries backup-offsite.sh and email.sh against stand-ins on this computer. Needs bash, curl, openssl and python3:
#   bash deploy/test-setup.sh
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
T="$(mktemp -d)"; PID=""; trap '[ -z "$PID" ] || kill "$PID"; rm -rf "${T:?}"' EXIT
ok() { echo "ok  $1"; }
no() { echo "FAILED: $1"; exit 1; }

# ---- a bucket: keeps files, checks the checksum, and refuses the wrong key
cat > "$T/s3.py" <<'P'
import base64, hashlib, http.server, os, sys
root = sys.argv[1]
class H(http.server.BaseHTTPRequestHandler):
    def say(s, code, body=b""):
        s.send_response(code); s.send_header("Content-Length", str(len(body))); s.end_headers(); s.wfile.write(body)
    def go(s):
        body = s.rfile.read(int(s.headers.get("Content-Length") or 0))
        if "Credential=GOODKEY/" not in s.headers.get("Authorization", ""): return s.say(403)
        p = os.path.join(root, s.path.strip("/").replace("/", "__"))
        if s.command == "PUT":
            if base64.b64encode(hashlib.md5(body).digest()).decode() != s.headers.get("Content-MD5"): return s.say(400)
            open(p, "wb").write(body); return s.say(200)
        if not os.path.exists(p): return s.say(404)
        if s.command == "DELETE": os.remove(p); return s.say(204)
        s.say(200, open(p, "rb").read())
    do_PUT = do_GET = do_DELETE = go
    def log_message(s, *a): pass
h = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
open(sys.argv[2], "w").write(str(h.server_port)); h.serve_forever()
P
mkdir "$T/bucket" "$T/2026-01-01T0000Z"
python3 "$T/s3.py" "$T/bucket" "$T/port" & PID=$!; disown
for _ in $(seq 50); do [ -s "$T/port" ] && break; sleep 0.1; done
AT="127.0.0.1:$(cat "$T/port")"
export CF_OFFSITE="$T/offsite.env" CF_SCHEME=http CF_BACKUP=true QUIKPAIR_ENV="$T/quikpair.env" ENV_FILE="$T/app.env"
printf 'AWS_ENDPOINT=https://%s\nMAIL_HOST=smtp.example.test\nMAIL_PORT=587\nMAIL_USERNAME=quik\nMAIL_PASSWORD="quik-pass"\nMAIL_FROM_ADDRESS=hello@example.test\n' "$AT" > "$QUIKPAIR_ENV"
for f in backup.tar.zst.enc key.enc SHA256SUMS; do head -c 5000 /dev/urandom > "$T/2026-01-01T0000Z/$f"; done
offsite() { bash "$HERE/backup-offsite.sh" "$@"; }

offsite copy "$T/2026-01-01T0000Z" && [ -z "$(ls "$T/bucket")" ] && ok "nothing is copied while it is off" || no "copied while off"
if printf '\nclinic-backups\nBADKEY\nsecret\n' | offsite on > /dev/null 2>&1; then no "a wrong key was taken"; fi
[ ! -e "$CF_OFFSITE" ] && ok "a wrong key changes nothing" || no "a wrong key was saved"
printf '\nclinic-backups\nGOODKEY\nsecret/+=\n' | offsite on > "$T/said" 2>&1 || { cat "$T/said"; no "turning it on"; }
[ -z "$(ls "$T/bucket")" ] && ok "it turns on and removes its test file" || no "test file left"
! grep -q 'secret/' "$T/said" && ok "the secret is not shown" || no "secret shown"
offsite copy "$T/2026-01-01T0000Z"
for f in backup.tar.zst.enc key.enc SHA256SUMS; do cmp -s "$T/2026-01-01T0000Z/$f" "$T/bucket/clinic-backups__clinicflow2__2026-01-01T0000Z__$f" || no "$f differs"; done
ok "a backup is copied whole"
rm "$T/2026-01-01T0000Z/key.enc"
if offsite copy "$T/2026-01-01T0000Z" 2> /dev/null; then no "a missing file went unnoticed"; else ok "a copy that is not whole is an error"; fi
offsite off > /dev/null; offsite status | grep -q '^Off' && ok "it turns off" || no "still on"

# ---- email: curl and systemctl are stand-ins; the mail service takes one password
mkdir "$T/bin"
cat > "$T/bin/curl" <<'C'
#!/bin/sh
case "$*" in *api/health*) [ ! -e "$STAND/broken" ]; exit ;; esac
cat > "$STAND/sent"; case "$*" in *pass*) echo "password in the arguments" >&2; exit 9 ;; esac
grep -q ':quik-pass"' "$STAND/sent"
C
printf '#!/bin/sh\ntrue\n' > "$T/bin/systemctl"; cp "$T/bin/systemctl" "$T/bin/sleep"
chmod +x "$T/bin/"*; export STAND="$T"
email() { PATH="$T/bin:$PATH" bash "$HERE/email.sh" "$@"; }
printf 'PUBLIC_URL=x\nLAST=1\n' > "$ENV_FILE"; cp "$ENV_FILE" "$T/before"
if printf '\n\n\nwrong\n\nme@example.test\n' | email on > /dev/null 2>&1; then no "a wrong password was taken"; fi
cmp -s "$ENV_FILE" "$T/before" && ok "a wrong mail password changes nothing" || no "settings changed"
if printf '\n\nother\n\n\nme@example.test\n' | email on > /dev/null 2>&1; then no "Quikpair's password went to another login"; else ok "Quikpair's password is only for its own login"; fi
touch "$T/broken"
if printf '\n\n\n\n\nme@example.test\n' | email on > /dev/null 2>&1; then no "a server that does not start went unnoticed"; fi
cmp -s "$ENV_FILE" "$T/before" && ok "the old settings come back if the server does not start" || no "old settings lost"
rm "$T/broken"
printf '\n\n\n\n\nme@example.test\n' | email on > "$T/said" 2>&1 || { cat "$T/said"; no "turning email on"; }
grep -q '^MAIL_PASSWORD=quik-pass$' "$ENV_FILE" && grep -q '^LAST=1$' "$ENV_FILE" && ok "Quikpair's mail service is used on Enter" || no "settings not saved"
! grep -q quik-pass "$T/said" && ok "the password is not shown" || no "password shown"
email off > /dev/null; cmp -s "$ENV_FILE" "$T/before" && ok "email turns off" || no "settings left behind"
