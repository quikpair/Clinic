#!/usr/bin/env bash
# Add a super admin login to ClinicFlow 2 on the server, or reset its password (doc 18). Run it on your own computer:
#   bash deploy/add-super-admin.sh you@example.com
#   bash deploy/add-super-admin.sh --reset you@example.com    (also signs that login out everywhere)
# It asks for the password (hidden). The password goes to the server over SSH stdin, never on a command line,
# and only its Argon2id hash is stored. Without --reset an existing login is never changed.
set -euo pipefail

HOST="${CLINICFLOW_HOST:-clinicflow-vps}"
DRY="${DRY_RUN:-0}" # 1: do everything, then roll back
reset=0
[[ "${1:-}" == "--reset" ]] && { reset=1; shift; }
email="$(printf '%s' "${1:-}" | tr '[:upper:]' '[:lower:]')"
[[ "$email" =~ ^[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]+$ ]] || { echo "Usage: bash $0 [--reset] you@example.com" >&2; exit 1; }
[[ "$DRY" == 1 ]] && finish=ROLLBACK || finish=COMMIT

read -rsp "New password for $email (at least 10 characters): " pw; echo
[[ ${#pw} -ge 10 ]] || { echo "Too short: use at least 10 characters." >&2; exit 1; }
lower="$(printf '%s' "$pw" | tr '[:upper:]' '[:lower:]')"
[[ "$lower" != *"${email%%@*}"* ]] || { echo "Too easy to guess: leave your email name out of the password. Nothing was changed." >&2; exit 1; }
read -rsp "Type it again: " again; echo
[[ "$pw" == "$again" ]] || { echo "The two passwords are different. Nothing was changed." >&2; exit 1; }

# Runs on the server: hash stdin with the same settings as the app, then add the login or change its password.
hash_php='$p = stream_get_contents(STDIN); $h = password_hash($p, PASSWORD_ARGON2ID, ["memory_cost" => 19456, "time_cost" => 2, "threads" => 1]); if (!$h || !password_verify($p, $h)) { exit(1); } echo $h;'
if [[ "$reset" == 1 ]]; then
  change="UPDATE platform_admins SET password_hash = '\$hash' WHERE email = '$email';
DELETE FROM platform_sessions WHERE admin_id IN (SELECT id FROM platform_admins WHERE email = '$email');"
  want=1; problem="There is no super admin login for $email. Nothing was changed."; done_word="Password changed"
else
  change="INSERT INTO platform_admins (id, email, name, password_hash, status, created_at)
VALUES (uuidv7()::text, '$email', 'Super admin', '\$hash', 'active', (extract(epoch FROM clock_timestamp()) * 1000)::bigint);"
  want=0; problem="$email already has a login. To change its password, use --reset. Nothing was changed."; done_word="Ready"
fi
remote="set -euo pipefail
db() { sudo -u clinicflow2 psql -h /var/run/postgresql -d clinicflow2_control -qAt -v ON_ERROR_STOP=1 \"\$@\"; }
found=\$(db -c \"SELECT count(*) FROM platform_admins WHERE email = '$email'\" </dev/null)
[[ \$found == $want ]] || { echo '$problem' >&2; exit 1; }
hash=\$(php -r '$hash_php')
db <<SQL
BEGIN;
$change
SELECT '$done_word: ' || email || ' (' || status || ')' FROM platform_admins WHERE email = '$email';
$finish;
SQL"
printf '%s' "$pw" | ssh "$HOST" "bash -c $(printf '%q' "$remote")"
[[ "$DRY" == 1 ]] && echo "Dry run: rolled back." || echo "Sign in at https://clinic-dev.quikpair.com/platform"
