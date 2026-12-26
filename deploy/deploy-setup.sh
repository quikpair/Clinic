#!/usr/bin/env bash
# Run once on the VPS (root), after a release with Super admin › Deployment is live:
#   bash deploy-setup.sh git@github.com:quikpair/Clinic.git main
# Makes the build user, its Rust tools and a read-only key for GitHub. Safe to run again.
set -euo pipefail
REPO="${1:?the repository, e.g. git@github.com:quikpair/Clinic.git}"; BRANCH="${2:-main}"
TRUNK=0.22.3
WASM_OPT=version_131 # the one this trunk asks for
H=/var/lib/clinicflow2-build
OUT=/var/www/clinicflow2/shared/deploy
id clinicflow2-build >/dev/null 2>&1 || useradd --system --create-home --home-dir "$H" --shell /usr/sbin/nologin clinicflow2-build
install -d -m 750 -o clinicflow2-build -g clinicflow2-build "$H" "$H/.ssh" "$H/.cargo" "$H/.cargo/bin"
as() { ( cd "$H" && runuser -u clinicflow2-build -- env -i HOME="$H" PATH="$H/.cargo/bin:/usr/bin:/bin" "$@" ); }

[ -f "$H/.ssh/id_ed25519" ] || as ssh-keygen -q -t ed25519 -N "" -C "clinicflow2-deploy" -f "$H/.ssh/id_ed25519"
# GitHub's own key, from its API over HTTPS, so the first connection is not taken on trust.
curl -fsS https://api.github.com/meta | grep -oE 'ssh-ed25519 [A-Za-z0-9+/=]+' | sed 's/^/github.com /' > "$H/.ssh/known_hosts.new"
test -s "$H/.ssh/known_hosts.new"
install -m 644 -o clinicflow2-build -g clinicflow2-build "$H/.ssh/known_hosts.new" "$H/.ssh/known_hosts"; rm -f "$H/.ssh/known_hosts.new"

if [ ! -x "$H/.cargo/bin/cargo" ]; then
  curl -fsS https://sh.rustup.rs -o "$H/rustup.sh" && chmod 644 "$H/rustup.sh"
  as sh "$H/rustup.sh" -y --profile minimal --target wasm32-unknown-unknown --no-modify-path
  rm -f "$H/rustup.sh"
fi
as "$H/.cargo/bin/rustup" update stable
if ! as "$H/.cargo/bin/trunk" --version 2>/dev/null | grep -q "$TRUNK"; then
  curl -fsSL "https://github.com/trunk-rs/trunk/releases/download/v$TRUNK/trunk-x86_64-unknown-linux-gnu.tar.gz" | as tar -xz -C "$H/.cargo/bin" trunk
fi

# trunk's own download of this large file times out on the server, so it is put where trunk looks for it.
W="$H/.cache/trunk/wasm-opt-$WASM_OPT"
if [ ! -x "$W/bin/wasm-opt" ]; then
  T="$(mktemp -d)"; F="binaryen-$WASM_OPT-x86_64-linux.tar.gz"
  for f in "$F" "$F.sha256"; do curl -fsSL "https://github.com/WebAssembly/binaryen/releases/download/$WASM_OPT/$f" -o "$T/$f"; done
  ( cd "$T" && sha256sum -c --quiet "$F.sha256" && tar -xzf "$F" --no-same-owner )
  as mkdir -p "$W/bin"
  install -m 755 -o clinicflow2-build -g clinicflow2-build "$T/binaryen-$WASM_OPT/bin/wasm-opt" "$W/bin/wasm-opt"
  rm -rf "${T:?}"
fi

install -d -m 755 "$OUT" "$OUT/logs"
printf 'REPO=%q\nBRANCH=%q\n' "$REPO" "$BRANCH" > "$OUT/settings"
systemctl enable --quiet --now clinicflow2-deploy.path
echo
echo "Ready. On GitHub: the repository, Settings, Deploy keys, Add deploy key. Leave \"Allow write access\" off. The key:"
cat "$H/.ssh/id_ed25519.pub"
echo "Then open Super admin, Deployment, and press Check GitHub."
