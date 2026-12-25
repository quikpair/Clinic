#!/usr/bin/env bash
# Put ClinicFlow 2 on https://clinic.quikpair.com (docs/21-move-to-clinic-domain.md). Run on the server as root:
#   move-domain.sh prepare   the nginx site, tried on this server only; visitors see no change
#   move-domain.sh finish    after Cloudflare points the address here: certificate, public address, checks
#   move-domain.sh back      links use clinic-dev again (then point Cloudflare back to the old app)
# clinic-dev.quikpair.com keeps working all the time: installed apps and WhatsApp use it.
set -euo pipefail
HOST=clinic.quikpair.com
DEV=clinic-dev.quikpair.com
ENV_FILE="${ENV_FILE:-/var/www/clinicflow2/shared/clinicflow2.env}"
NGINX="${NGINX:-/etc/nginx}"
HERE="$(cd "$(dirname "$0")" && pwd)"
umask 077

fail() { echo "Stopped: $*" >&2; exit 1; }

# Is it ClinicFlow 2 that answers, with its own legal pages? (Extra options go to curl.)
answers() {
  curl -fsS --max-time 15 "$@" "https://$HOST/api/health" 2>/dev/null | grep -q '"ok":true' || return 1
  local p
  for p in privacy terms data-deletion; do
    curl -fsS --max-time 15 "$@" "https://$HOST/$p" 2>/dev/null | grep -q 'ATSCOM Technology Experts LLP' || return 1
  done
}

public_url() {
  cp -p "$ENV_FILE" "$ENV_FILE.before-move"
  { grep -v '^PUBLIC_URL=' "$ENV_FILE" || true; } > "$ENV_FILE.new"
  echo "PUBLIC_URL=$1" >> "$ENV_FILE.new"
  chmod 600 "$ENV_FILE.new" && mv "$ENV_FILE.new" "$ENV_FILE"
  local i
  if systemctl restart clinicflow2; then
    for i in $(seq 1 20); do
      if curl -fsS --max-time 3 http://127.0.0.1:7430/api/health >/dev/null 2>&1; then rm -f "$ENV_FILE.before-move"; return 0; fi
      sleep 1
    done
  fi
  mv "$ENV_FILE.before-move" "$ENV_FILE"
  systemctl restart clinicflow2 || true
  fail "ClinicFlow 2 did not start; its settings were put back"
}

case "${1:-}" in
prepare)
  site="$NGINX/sites-available/clinic"
  [ ! -e "$site" ] || fail "$site is already there"
  install -m 644 "$HERE/nginx-clinic.conf" "$site"
  ln -s "$site" "$NGINX/sites-enabled/clinic"
  undo() { rm -f "$NGINX/sites-enabled/clinic" "$site"; systemctl reload nginx || true; fail "$1. The new site was taken out again"; }
  nginx -t || undo "nginx refused the new site"
  systemctl reload nginx || undo "nginx did not reload"
  sleep 1
  # Asked on this server directly (-k: the certificate is still clinic-dev's).
  answers -k --resolve "$HOST:443:127.0.0.1" || undo "ClinicFlow 2 does not serve $HOST with its legal pages yet (is the newest version deployed?)"
  echo "Ready. Next: point $HOST to this server in Cloudflare, then run: $0 finish"
  ;;
finish)
  answers || fail "https://$HOST does not reach ClinicFlow 2 yet. Change Cloudflare first, wait a minute and try again"
  certbot --nginx -n --redirect --cert-name "$HOST" -d "$HOST"
  answers || fail "the address stopped answering after the certificate; see: nginx -t, certbot certificates"
  public_url "https://$HOST"
  echo "Done. ClinicFlow 2 is at https://$HOST"
  ;;
back)
  public_url "https://$DEV"
  echo "Links use https://$DEV again. Now point $HOST back to the old app in Cloudflare."
  ;;
*) echo "Usage: $0 prepare | finish | back" >&2; exit 2 ;;
esac
