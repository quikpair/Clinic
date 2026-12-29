#!/usr/bin/env bash
# Runs on the VPS (as root), called by deploy.sh or .github/workflows/deploy.yml:  install.sh <release-name> <tarball>
# Layout, next to today's app in /var/www/clinicflow:
#   /var/www/clinicflow2/releases/<release>/   clinicflow-server + dist/ (web app)
#   /var/www/clinicflow2/current               -> the live release
#   /var/www/clinicflow2/data/                 SQLite databases and the sealing key (kept between releases)
#   /var/www/clinicflow2/shared/clinicflow2.env  settings, not in git
set -euo pipefail
RELEASE="$1"; TARBALL="$2"
ROOT=/var/www/clinicflow2
HERE="$(cd "$(dirname "$0")" && pwd)"

id clinicflow2 >/dev/null 2>&1 || useradd --system --home "$ROOT" --shell /usr/sbin/nologin clinicflow2
mkdir -p "$ROOT/releases" "$ROOT/data" "$ROOT/shared"
chown clinicflow2:clinicflow2 "$ROOT/data" && chmod 700 "$ROOT/data"
if [ ! -f "$ROOT/shared/clinicflow2.env" ]; then
  printf '%s\n' '# ClinicFlow 2 settings (see deploy/README.md). Restart after changes: systemctl restart clinicflow2' \
    'CLINICFLOW_ARGS=--demo' 'WHATSAPP_DRIVER=fake' 'RUST_LOG=info,sqlx=warn' > "$ROOT/shared/clinicflow2.env"
  chmod 600 "$ROOT/shared/clinicflow2.env"
fi

DEST="$ROOT/releases/$RELEASE"
rm -rf "$DEST" && mkdir -p "$DEST"
tar -xzf "$TARBALL" -C "$DEST"
test -x "$DEST/clinicflow-server" && test -f "$DEST/dist/index.html"
rm -f "$TARBALL"
# Smaller copies of the app's files; the server sends them to browsers (crates/api/src/routes/mod.rs).
find "$DEST/dist" -type f \( -name '*.js' -o -name '*.wasm' \) -exec gzip -9 -k -f {} +

install -m 644 "$HERE/clinicflow2.service" /etc/systemd/system/clinicflow2.service
# Nightly encrypted backups (backup.sh); the private key to open them is not on this server.
install -m 700 "$HERE/backup.sh" "$ROOT/shared/backup.sh"
install -m 700 "$HERE/backup-offsite.sh" "$ROOT/shared/backup-offsite.sh"
install -m 700 "$HERE/email.sh" "$ROOT/shared/email.sh"
install -m 644 "$HERE/backup-public.pem" "$ROOT/shared/backup-public.pem"
install -m 644 "$HERE/clinicflow2-backup.service" /etc/systemd/system/clinicflow2-backup.service
install -m 644 "$HERE/clinicflow2-backup.timer" /etc/systemd/system/clinicflow2-backup.timer
install -m 644 "$HERE/clinicflow2-backup.path" /etc/systemd/system/clinicflow2-backup.path
# Super admin › Deployment (deploy.sh). It does nothing until deploy-setup.sh has been run once.
install -m 700 "$HERE/deploy.sh" "$ROOT/shared/deploy.sh.new" && mv "$ROOT/shared/deploy.sh.new" "$ROOT/shared/deploy.sh"
install -m 644 "$HERE/clinicflow2-deploy.service" /etc/systemd/system/clinicflow2-deploy.service
install -m 644 "$HERE/clinicflow2-deploy.path" /etc/systemd/system/clinicflow2-deploy.path
systemctl daemon-reload
systemctl enable --quiet --now clinicflow2-backup.timer
systemctl enable --quiet --now clinicflow2-backup.path
systemctl enable --quiet --now clinicflow2-deploy.path
# What super admin sees of the backups made so far (backup.sh keeps it up to date).
install -d -m 755 "$ROOT/shared/ops"
if [ ! -f "$ROOT/shared/ops/history.log" ] && [ -f /var/backups/clinicflow2/history.log ]; then
  tail -n 60 /var/backups/clinicflow2/history.log > "$ROOT/shared/ops/history.log"
  chmod 644 "$ROOT/shared/ops/history.log"
fi
if [ ! -f /etc/nginx/sites-available/clinic-dev ]; then
  install -m 644 "$HERE/nginx-clinic-dev.conf" /etc/nginx/sites-available/clinic-dev
  ln -sf /etc/nginx/sites-available/clinic-dev /etc/nginx/sites-enabled/clinic-dev
  nginx -t && systemctl reload nginx
fi

PREV="$(readlink -f "$ROOT/current" || true)"
ln -sfn "$DEST" "$ROOT/current.new" && mv -T "$ROOT/current.new" "$ROOT/current"
systemctl enable --quiet clinicflow2
systemctl restart clinicflow2

for i in $(seq 1 20); do
  if curl -fsS --max-time 3 http://127.0.0.1:7430/api/health; then
    echo; echo "ClinicFlow 2 $RELEASE is live"
    # Keep the five newest releases.
    ls -1dt "$ROOT"/releases/*/ | tail -n +6 | xargs -r rm -rf
    exit 0
  fi
  sleep 1
done
echo "Health check failed; going back to $PREV" >&2
journalctl -u clinicflow2 -n 40 --no-pager >&2 || true
if [ -n "$PREV" ] && [ -d "$PREV" ] && [ "$PREV" != "$DEST" ]; then
  ln -sfn "$PREV" "$ROOT/current.new" && mv -T "$ROOT/current.new" "$ROOT/current" && systemctl restart clinicflow2
  # Not kept, or super admin would offer to go back to it.
  rm -rf "$DEST"
fi
exit 1
