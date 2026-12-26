#!/usr/bin/env bash
# Tries deploy.sh in a scratch folder with a stand-in GitHub, build and restart. Needs bash and git; run anywhere:
#   bash deploy/test-deploy.sh
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
T="$(mktemp -d)"; trap 'rm -rf "${T:?}"' EXIT
export CF_ROOT="$T/app" CF_BUILD_HOME="$T/build" CF_AS=me CF_BACKUP=true CF_RESTART=true CF_HEALTH="file://$T/health"
CF_MV="mv -Tf"; [ "$(uname)" != Darwin ] || CF_MV="mv -hf"; export CF_MV
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
OUT="$CF_ROOT/shared/deploy"
mkdir -p "$CF_ROOT/releases" "$CF_ROOT/data" "$OUT" "$CF_BUILD_HOME" "$T/bin" "$T/hub/deploy" "$T/hub/crates/store/migrations" "$T/hub/apps/clinic-ui"
echo ok > "$T/health"

# Stand-ins: a repository whose install.sh only moves the link, and tools that make small files.
cat > "$T/hub/deploy/install.sh" <<'I'
set -e
D="$CF_ROOT/releases/$1"; mkdir -p "$D"; tar -xzf "$2" -C "$D"; rm -f "$2"
[ ! -f "$CF_ROOT/broken" ] || exit 1
rm -f "$CF_ROOT/current"; ln -s "$D" "$CF_ROOT/current"
I
echo x > "$T/hub/apps/clinic-ui/a"
printf '#!/bin/sh\nmkdir -p dist && echo web > dist/index.html\n' > "$T/bin/trunk"
printf '#!/bin/sh\n[ ! -f "$CF_ROOT/nobuild" ] || { echo "error: it does not compile"; exit 1; }\nmkdir -p target/release && printf "#!/bin/sh\\n" > target/release/clinicflow-server && chmod +x target/release/clinicflow-server\n' > "$T/bin/cargo"
chmod +x "$T/bin/"*; export PATH="$T/bin:$PATH"
hub() { git -C "$T/hub" "$@"; }
hub init -q -b main; hub add -A; hub commit -qm "First"
A="$(hub rev-parse --short=7 HEAD)"
mkdir -p "$CF_ROOT/releases/manual-$A"; printf '#!/bin/sh\n' > "$CF_ROOT/releases/manual-$A/clinicflow-server"; chmod +x "$CF_ROOT/releases/manual-$A/clinicflow-server"
ln -s "$CF_ROOT/releases/manual-$A" "$CF_ROOT/current"
echo "select 1" > "$T/hub/crates/store/migrations/tenant_0099_x.sql"; hub add -A; hub commit -qm "Second = better"; hub tag v9
B="$(hub rev-parse --short=7 HEAD)"
printf 'REPO=%q\nBRANCH=main\n' "$T/hub" > "$OUT/settings"

ask() { printf '%s\n%s\nAsha\n' "$1" "$2" > "$CF_ROOT/data/deploy-request"; bash "$HERE/deploy.sh" || true; [ ! -e "$CF_ROOT/data/deploy-request" ] || { echo "request left behind"; exit 1; }; }
has() { grep -qE "$2" "$OUT/$1" || { echo "FAILED: $3"; cat "$OUT/$1"; exit 1; }; echo "ok  $3"; }
live() { case "$(readlink "$CF_ROOT/current")" in *"$1") echo "ok  $2" ;; *) echo "FAILED: $2"; readlink "$CF_ROOT/current"; exit 1 ;; esac; }

ask check ""
has status '^state=ok' "a check works"; has github '^new=1$' "it counts what is new"; has github '^migration=tenant_0099_x$' "it lists database changes"
has github '^commit=.* Second = better$' "it lists the changes"; has github '^tag=v9$' "it lists tags"
touch "$CF_ROOT/nobuild"; ask update ""
has status '^state=failed' "a failed build stops"; has status '^error=error: it does not compile' "and says why"; live "$A" "and leaves the live version alone"
rm "$CF_ROOT/nobuild"; touch "$CF_ROOT/broken"; ask update ""
has status '^error=The new version did not start' "a version that does not start is reported"; live "$A" "and the one before stays"
rm "$CF_ROOT/broken"; ask update v9
has status '^state=ok' "a deployment works"; has status '^subject=Second = better$' "with its subject"; live "$B" "and is live"; has github '^new=0$' "nothing is new afterwards"
ask back "manual-$A"
has status '^state=ok' "going back works"; live "$A" "and is live"
ask back "nothing-here"; has status '^error=That release is not on the server' "an unknown release is refused"
ask update "no-such-branch"; has status 'is not a branch, tag or commit' "an unknown version is refused"
LINES="$(wc -l < "$OUT/history.log")"
ask update '../../x'; ask 'rm -rf' x
[ "$LINES" = "$(wc -l < "$OUT/history.log")" ] && echo "ok  odd requests are ignored"
sed -i.bak 's/^state=.*/state=running/' "$OUT/status"; bash "$HERE/deploy.sh"; has status '^state=failed' "a run that was cut off is closed"
echo "All good"
