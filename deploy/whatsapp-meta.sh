#!/usr/bin/env bash
# Switch ClinicFlow 2 on the VPS between the stand-in for Meta and real Meta (docs/20-whatsapp-real-meta-test.md).
# Run on the server as root:  whatsapp-meta.sh on | off | status
#   on      asks for the Meta app secret (hidden), checks it with Meta, saves the settings, restarts, checks the
#           webhook address; puts the old settings back if anything fails
#   off     back to the stand-in; the other settings stay for next time
#   status  which settings are in place (never their values)
set -euo pipefail
ENV_FILE="${ENV_FILE:-/var/www/clinicflow2/shared/clinicflow2.env}"
# App id and signup configuration id are read from today's app the first time. Neither is a secret: the browser gets both.
TODAY_ENV="${TODAY_ENV:-/var/www/clinicflow/app/.env}"
PUBLIC="${PUBLIC:-https://clinic-dev.quikpair.com}"
LOCAL="${LOCAL:-http://127.0.0.1:7430}"
GRAPH="${GRAPH:-https://graph.facebook.com}"
VERSION=v23.0
umask 077

fail() { echo "Stopped: $*" >&2; exit 1; }
value() { [ -f "$1" ] || return 0; { grep -E "^$2=" "$1" || true; } | tail -n 1 | cut -d= -f2- | tr -d "\"'\r"; }

# put KEY=VALUE...: replace these settings, keep every other line.
put() {
  local new="$ENV_FILE.new" pair
  cp "$ENV_FILE" "$new"
  for pair in "$@"; do
    { grep -vE "^${pair%%=*}=" "$new" || true; } > "$new.2"
    printf '%s\n' "$pair" >> "$new.2"
    mv "$new.2" "$new"
  done
  chmod 600 "$new" && mv "$new" "$ENV_FILE"
}

restart() {
  systemctl restart clinicflow2 || return 1
  local i
  for i in $(seq 1 20); do
    curl -fsS --max-time 3 "$LOCAL/api/health" >/dev/null 2>&1 && return 0
    sleep 1
  done
  return 1
}

[ -f "$ENV_FILE" ] || fail "$ENV_FILE is missing"

case "${1:-}" in
on)
  app_id="$(value "$ENV_FILE" WHATSAPP_APP_ID)"; [ -n "$app_id" ] || app_id="$(value "$TODAY_ENV" WHATSAPP_APP_ID)"
  config_id="$(value "$ENV_FILE" WHATSAPP_EMBEDDED_SIGNUP_CONFIG_ID)"
  [ -n "$config_id" ] || config_id="$(value "$TODAY_ENV" WHATSAPP_EMBEDDED_SIGNUP_CONFIG_ID)"
  [[ "$app_id" =~ ^[0-9]+$ ]] || fail "no app id found"
  [[ "$config_id" =~ ^[0-9]+$ ]] || fail "no Embedded Signup configuration id found"
  # Only this server and Meta use it (sent with the webhook address when a number connects), so it is made here.
  verify="$(value "$ENV_FILE" WHATSAPP_VERIFY_TOKEN)"; [ -n "$verify" ] || verify="$(openssl rand -hex 32)"

  echo "Meta app $app_id, signup configuration $config_id"
  read -rsp "App secret (Meta dashboard > App settings > Basic; not shown while you type): " secret; echo
  [[ "$secret" =~ ^[0-9a-fA-F]{32}$ ]] || fail "an app secret is 32 letters a-f and digits. Nothing was changed"
  # Given to curl on its standard input, so it never shows in the list of running programs.
  printf 'header = "Authorization: Bearer %s|%s"\nurl = "%s/%s/%s?fields=id"\n' "$app_id" "$secret" "$GRAPH" "$VERSION" "$app_id" \
    | curl -fsS --max-time 20 -K - >/dev/null || fail "Meta did not accept this app secret, or could not be reached. Nothing was changed"
  echo "Meta accepted the app secret."

  old="$ENV_FILE.before-meta"
  cp -p "$ENV_FILE" "$old"
  back() {
    trap - ERR INT TERM
    echo "Putting the old settings back: $1" >&2
    mv "$old" "$ENV_FILE"
    restart || echo "The server did not answer after going back. See: journalctl -u clinicflow2 -n 40" >&2
    exit 1
  }
  trap 'back "something failed"' ERR
  trap 'back "interrupted"' INT TERM
  put "WHATSAPP_DRIVER=meta" "WHATSAPP_GRAPH_VERSION=$VERSION" "WHATSAPP_APP_ID=$app_id" "WHATSAPP_APP_SECRET=$secret" \
    "WHATSAPP_VERIFY_TOKEN=$verify" "WHATSAPP_EMBEDDED_SIGNUP_CONFIG_ID=$config_id" \
    "WHATSAPP_WEBHOOK_OVERRIDE_URL=$PUBLIC/webhooks/whatsapp"
  restart || back "the server did not start"
  # The same question Meta asks of the webhook address when a number connects.
  answer="$(printf 'url = "%s/webhooks/whatsapp?hub.mode=subscribe&hub.verify_token=%s&hub.challenge=4242"\n' "$PUBLIC" "$verify" \
    | curl -fsS --max-time 20 -K - || true)"
  [ "$answer" = 4242 ] || back "the public webhook address did not answer as Meta expects"
  trap - ERR INT TERM
  rm -f "$old"
  echo "On. ClinicFlow 2 now talks to real Meta; webhooks come to $PUBLIC/webhooks/whatsapp"
  ;;
off)
  put "WHATSAPP_DRIVER=fake"
  restart || fail "the server did not answer. See: journalctl -u clinicflow2 -n 40"
  echo "Off. Nothing reaches Meta."
  ;;
status)
  echo "Driver: $(value "$ENV_FILE" WHATSAPP_DRIVER)"
  for k in APP_ID APP_SECRET VERIFY_TOKEN EMBEDDED_SIGNUP_CONFIG_ID WEBHOOK_OVERRIDE_URL; do
    [ -n "$(value "$ENV_FILE" "WHATSAPP_$k")" ] && echo "WHATSAPP_$k: set" || echo "WHATSAPP_$k: not set"
  done
  ;;
*) echo "Usage: $0 on | off | status" >&2; exit 2 ;;
esac
