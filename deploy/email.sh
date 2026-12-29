#!/usr/bin/env bash
# Email from ClinicFlow 2: forgotten passwords, reports by email, and messages WhatsApp could not deliver.
# Run on the server as root:  email.sh on | off | status
#   on      asks for the mail service (Quikpair's is offered; the password is hidden), sends a test email, saves, restarts;
#           puts the old settings back if the server does not start
#   off     no more email
#   status  which settings are in place (never the password)
set -euo pipefail
ENV_FILE="${ENV_FILE:-/var/www/clinicflow2/shared/clinicflow2.env}"
QUIKPAIR_ENV="${QUIKPAIR_ENV:-/var/www/Quickpair/.env}"
LOCAL="${LOCAL:-http://127.0.0.1:7430}"
umask 077

fail() { echo "Stopped: $*" >&2; exit 1; }
value() { [ -r "$1" ] || return 0; { grep -E "^$2=" "$1" || true; } | tail -n 1 | cut -d= -f2- | tr -d "\"'\r"; }
restart() {
  systemctl restart clinicflow2 || return 1
  local i
  for i in $(seq 1 20); do
    curl -fsS --max-time 3 "$LOCAL/api/health" >/dev/null 2>&1 && return 0
    sleep 1
  done
  return 1
}
# save KEY=VALUE...: these mail settings and no others, every other line kept.
save() {
  { grep -vE '^MAIL_' "$ENV_FILE" || true; } > "$ENV_FILE.new"
  [ $# = 0 ] || printf '%s\n' "$@" >> "$ENV_FILE.new"
  cp -p "$ENV_FILE" "$ENV_FILE.before-email"
  mv "$ENV_FILE.new" "$ENV_FILE"
  if ! restart; then
    mv "$ENV_FILE.before-email" "$ENV_FILE"
    restart || true
    fail "the server did not start, so the old settings are back. See: journalctl -u clinicflow2 -n 40"
  fi
  rm -f "$ENV_FILE.before-email"
}
# ask <question> <setting>: this app's own setting is offered first, then Quikpair's.
ask() {
  local known; known="$(value "$ENV_FILE" "$2")"; [ -n "$known" ] || known="$(value "$QUIKPAIR_ENV" "$2")"
  read -rp "$1${known:+ [$known]}: " REPLY; REPLY="${REPLY:-$known}"
  [[ "$REPLY" =~ ^[^[:space:]\"\'\\]+$ ]] || fail "$1 is missing, or has a space, a quote or a backslash. Nothing was changed"
}

[ -f "$ENV_FILE" ] || fail "$ENV_FILE is missing"
case "${1:-}" in
on)
  echo "Press Enter to take what is in [brackets]."
  ask "Mail server" MAIL_HOST; host="$REPLY"
  ask "Port (587 or 465)" MAIL_PORT; port="$REPLY"
  ask "Username" MAIL_USERNAME; user="$REPLY"
  known="$(value "$ENV_FILE" MAIL_PASSWORD)"
  # Quikpair's password only for Quikpair's own login.
  [ -n "$known" ] || [ "$user" != "$(value "$QUIKPAIR_ENV" MAIL_USERNAME)" ] || known="$(value "$QUIKPAIR_ENV" MAIL_PASSWORD)"
  read -rsp "Password or SMTP key (not shown${known:+; Enter uses the one saved on this server}): " pass; echo; pass="${pass:-$known}"
  [[ "$pass" =~ ^[^[:space:]\"\'\\]+$ ]] || fail "the password is missing, or has a space, a quote or a backslash. Nothing was changed"
  ask "Send from (address)" MAIL_FROM_ADDRESS; from="$REPLY"
  read -rp "Send a test email to: " to
  [[ "$from" == ?*@?*.?* && "$to" == ?*@?*.?* && "$to" != *[[:space:]\"\\]* ]] || fail "that is not an email address. Nothing was changed"

  [ "$port" = 465 ] && scheme=smtps || scheme=smtp
  T="$(mktemp -d)"; trap 'rm -rf "${T:?}"' EXIT
  printf 'From: ClinicFlow <%s>\r\nTo: <%s>\r\nSubject: ClinicFlow test email\r\nDate: %s\r\nMessage-ID: <%s@%s>\r\n\r\nEmail from ClinicFlow works.\r\n' \
    "$from" "$to" "$(LC_ALL=C date -u '+%a, %d %b %Y %H:%M:%S +0000')" "$(openssl rand -hex 12)" "${from#*@}" > "$T/mail"
  # The password goes to curl on its standard input, so it never shows in the list of running programs.
  printf 'url = "%s://%s:%s"\nuser = "%s:%s"\n' "$scheme" "$host" "$port" "$user" "$pass" \
    | curl -fsS --max-time 40 --ssl-reqd -K - --mail-from "$from" --mail-rcpt "$to" -T "$T/mail" \
    || fail "the mail server did not take the test email. Nothing was changed"
  echo "The mail server took the test email."
  save "MAIL_HOST=$host" "MAIL_PORT=$port" "MAIL_USERNAME=$user" "MAIL_PASSWORD=$pass" "MAIL_FROM_ADDRESS=$from"
  echo "On. Look for the test email at $to (also in spam)."
  ;;
off) save; echo "Off. ClinicFlow sends no email." ;;
status)
  for k in HOST PORT USERNAME PASSWORD FROM_ADDRESS; do
    [ -n "$(value "$ENV_FILE" "MAIL_$k")" ] && echo "MAIL_$k: set" || echo "MAIL_$k: not set"
  done
  ;;
*) echo "Usage: $0 on | off | status" >&2; exit 2 ;;
esac
