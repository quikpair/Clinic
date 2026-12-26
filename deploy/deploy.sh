#!/usr/bin/env bash
# Super admin › Deployment on the VPS (root), like the Billing app's Updates: this server gets the code from GitHub,
# builds it and puts it live, without GitHub Actions. Started by clinicflow2-deploy.path when the app leaves
# data/deploy-request; does that one request. Installed by install.sh, made ready once by deploy-setup.sh.
#
#   check               what is new on GitHub since the live release
#   update  <ref>       get the code, build, back up, restart (install.sh: goes back by itself if unhealthy)
#   back    <release>   put a release that is still on the server live again
#
# The request is three lines: what, ref or release, who asked. The app never runs a command; it reads what is
# written to shared/deploy/ (only root writes there):
#   status        the latest run, key=value lines          github       what is new, the same way
#   history.log   one tab-separated line for each run      logs/<id>.log
# Everything from the repository is built as clinicflow2-build, which cannot read the settings or the data.
set -euo pipefail
ROOT="${CF_ROOT:-/var/www/clinicflow2}"
HOME_DIR="${CF_BUILD_HOME:-/var/lib/clinicflow2-build}"
OUT="$ROOT/shared/deploy"
REQUEST="$ROOT/data/deploy-request"
SRC="$HOME_DIR/src"
HEALTH="${CF_HEALTH:-http://127.0.0.1:7430/api/health}"
KEEP_LOGS=30
MAX_TARGET_MB=8000

REPO="" BRANCH=main
# shellcheck disable=SC1091
[ -f "$OUT/settings" ] && . "$OUT/settings"

# The usual release settings (one unit, thin LTO) need over 5 GB for the web app, more than this server can spare.
# As the build user, with a clean environment. CF_AS is only for the test (deploy/test-deploy.sh).
as_build() {
  if [ -n "${CF_AS:-}" ]; then ( cd "$HOME_DIR" && "$@" ); return; fi
  ( cd "$HOME_DIR" && runuser -u clinicflow2-build -- env -i HOME="$HOME_DIR" LANG=C.UTF-8 \
      PATH="$HOME_DIR/.cargo/bin:/usr/local/bin:/usr/bin:/bin" CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never NO_COLOR=true \
      CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_LTO=off \
      GIT_TERMINAL_PROMPT=0 GIT_SSH_COMMAND="ssh -i $HOME_DIR/.ssh/id_ed25519 -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=$HOME_DIR/.ssh/known_hosts" "$@" )
}
as_app() { if [ -n "${CF_AS:-}" ]; then "$@"; else runuser -u clinicflow2 -- "$@"; fi; }
git_src() { as_build git -C "$SRC" "$@"; }
now() { date +%s; }
plain() { printf '%s' "$1" | tr '\t\r\n' '   ' | cut -c1-300; }
live_release() { basename "$(readlink "$ROOT/current" 2>/dev/null || true)"; }
# Releases end in the commit they were built from: manual-2026-12-25-70b46d0
sha_of() { printf '%s' "$1" | grep -oE '[0-9a-f]{7}$' || true; }

# ---- what the page shows
STEPS=()
save() {
  {
    printf 'id=%s\naction=%s\nstate=%s\nby=%s\nref=%s\nfrom=%s\nto=%s\nsubject=%s\nstarted=%s\nended=%s\nerror=%s\n' \
      "$ID" "$ACTION" "$STATE" "$BY" "$REF" "$FROM" "$TO" "$SUBJECT" "$STARTED" "$ENDED" "$ERROR"
    for s in "${STEPS[@]}"; do printf 'step=%s\n' "$s"; done
  } > "$OUT/status.new"
  chmod 644 "$OUT/status.new"; mv "$OUT/status.new" "$OUT/status"
}
finish() {
  STATE="$1"; ERROR="$(plain "${2:-}")"; ENDED="$(now)"; save
  if [ "$ACTION" != check ]; then
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$ID" "$ACTION" "$STATE" "$FROM" "$TO" "$BY" "$STARTED" "$ENDED" "$ERROR" >> "$OUT/history.log"
    tail -n 200 "$OUT/history.log" > "$OUT/history.new"; chmod 644 "$OUT/history.new"; mv "$OUT/history.new" "$OUT/history.log"
  fi
  # shellcheck disable=SC2012
  ls -1t "$OUT"/logs/*.log 2>/dev/null | tail -n +$((KEEP_LOGS + 1)) | while read -r f; do rm -f "$f"; done
}
# Why it stopped, in plain words; the log has the rest.
explain() {
  local t; t="$(tail -n 40 "$LOG")"
  case "$t" in
    *"Permission denied (publickey)"*|*"Repository not found"*|*"could not read Username"*) echo "GitHub refused this server. Add its deploy key to the repository (deploy/README.md)." ;;
    *"Could not resolve host"*|*"Network is unreachable"*|*"Connection timed out"*) echo "The server could not reach GitHub. Check its internet connection and try again." ;;
    *"No space left on device"*) echo "The server's disk is full." ;;
    *"signal: 9"*|*"SIGKILL"*|*"out of memory"*) echo "The build ran out of memory." ;;
    *) printf '%s\n' "$t" | grep -E '^(error|fatal|!!)' | tail -n 1 | sed 's/^!! //' ;;
  esac
}
# step <number> <function>: runs it on its own so that a failure stops there.
step() {
  local n="$1" fn="$2" key code
  key="${STEPS[$n]%% *}"
  local from; from="$(now)"
  STEPS[$n]="$key running $from 0"; save
  if [ "$TAKEN" = 0 ]; then rm -f "$REQUEST"; TAKEN=1; fi
  echo "==> $key" >> "$LOG"
  set +e
  ( set -e; "$fn" ) >> "$LOG" 2>&1
  code=$?
  set -e
  if [ "$code" = 0 ]; then STEPS[$n]="$key done $from $(now)"; save; return 0; fi
  STEPS[$n]="$key failed $from $(now)"
  finish failed "$(explain || true)"
  exit 1
}

# ---- the work
fetch() {
  [ -n "$REPO" ] || { echo "!! No repository is set (deploy/README.md)."; return 1; }
  [ -d "$SRC/.git" ] || as_build git clone --quiet --no-checkout "$REPO" "$SRC"
  git_src fetch --quiet --prune --prune-tags --tags --force origin
}
# A branch, tag or commit, only if GitHub has it.
resolve() {
  local r="$1" c sha
  for c in "refs/remotes/origin/$r" "refs/tags/$r"; do
    sha="$(git_src rev-parse --verify --quiet "$c^{commit}" || true)"
    if [ -n "$sha" ]; then echo "$sha"; return 0; fi
  done
  if printf '%s' "$r" | grep -qE '^[0-9a-f]{7,40}$'; then
    sha="$(git_src rev-parse --verify --quiet "$r^{commit}" || true)"
    if [ -n "$sha" ] && [ -n "$(git_src branch -r --contains "$sha" 2>/dev/null || true)" ]; then echo "$sha"; return 0; fi
  fi
  echo "!! \"$r\" is not a branch, tag or commit on GitHub." >&2
  return 1
}
write_github() {
  local head live known=0 range
  head="$(resolve "$BRANCH")"
  live="$(sha_of "$(live_release)")"
  if [ -n "$live" ] && git_src rev-parse --verify --quiet "$live^{commit}" > /dev/null; then known=1; fi
  {
    printf 'checked=%s\nbranch=%s\nhead=%s\nknown=%s\n' "$(now)" "$BRANCH" "$head" "$known"
    if [ "$known" = 1 ]; then
      printf 'new=%s\n' "$(git_src rev-list --count "$live..$head")"
      range="$live..$head"
      git_src diff --name-only "$live" "$head" -- crates/store/migrations | sed -n 's#.*/\(.*\)\.sql$#migration=\1#p'
    else
      range="$head"
    fi
    git_src log --no-merges -n 30 --format='commit=%h %ct %s' "$range"
    git_src tag --sort=-creatordate | head -n 10 | sed 's/^/tag=/'
  } > "$OUT/github.new"
  chmod 644 "$OUT/github.new"; mv "$OUT/github.new" "$OUT/github"
}
do_check() { fetch; write_github; }
do_code() {
  fetch
  local sha; sha="$(resolve "${REF:-$BRANCH}")"
  git_src checkout --quiet --force --detach "$sha"
  git_src clean -ffdxq -e target
  # Handed back to the main script, because this runs in a shell of its own.
  printf '%s\n' "$sha" > "$WORK/sha"
  git_src log -1 --format=%s "$sha" > "$WORK/subject"
  # The files root will run are put aside before the build runs anybody else's code.
  cp -RP "$SRC/deploy" "$WORK/deploy"
}
do_build() {
  local mb
  mb="$(du -sm "$SRC/target" 2>/dev/null | cut -f1 || true)"
  if [ "${mb:-0}" -gt "$MAX_TARGET_MB" ]; then echo "The build folder is $mb MB, so it is cleared"; rm -rf "${SRC:?}/target"; fi
  # shellcheck disable=SC2016
  as_build bash -ec 'cd "$1/apps/clinic-ui" && CARGO_PROFILE_RELEASE_OPT_LEVEL=s trunk build --release
    cd "$1" && cargo build --release --locked -p clinicflow-server
    rm -rf target/pkg && mkdir -p target/pkg
    cp target/release/clinicflow-server target/pkg/ && cp -r apps/clinic-ui/dist target/pkg/dist
    tar -czf target/clinicflow2.tar.gz -C target/pkg .' build "$SRC"
}
do_backup() { ${CF_BACKUP:-systemctl start clinicflow2-backup.service}; }
do_restart() {
  mkdir -p "$ROOT/incoming"
  cp "$SRC/target/clinicflow2.tar.gz" "$ROOT/incoming/clinicflow2.tar.gz"
  bash "$WORK/deploy/install.sh" "$TO" "$ROOT/incoming/clinicflow2.tar.gz" || { echo "!! The new version did not start, so the one before is back."; return 1; }
}
healthy() {
  local i
  for i in $(seq 1 20); do curl -fsS --max-time 3 "$HEALTH" && return 0; sleep 1; done
  return 1
}
do_back() {
  local restart="${CF_RESTART:-systemctl restart clinicflow2}"
  [ -x "$ROOT/releases/$REF/clinicflow-server" ] || { echo "!! That release is not on the server any more."; return 1; }
  switch() { ln -sfn "$ROOT/releases/$1" "$ROOT/current.new" && ${CF_MV:-mv -T} "$ROOT/current.new" "$ROOT/current" && $restart; }
  switch "$REF"
  healthy && return 0
  switch "$FROM"
  echo "!! That release did not start, so the one before is back."
  return 1
}

# ---- one request
install -d -m 755 "$OUT" "$OUT/logs"
WORK="$(mktemp -d)"
# The request goes away once the page can see that it has been taken up, and always when this ends before that.
TAKEN=0
trap 'rm -rf "${WORK:?}"; [ "$TAKEN" = 1 ] || rm -f "$REQUEST"' EXIT

# A run cut off by a restart of the server: say so, or the page would wait for it for ever.
if [ -f "$OUT/status" ] && grep -q '^state=running$' "$OUT/status"; then
  sed -e 's/^state=running$/state=failed/' -e "s/^ended=.*/ended=$(now)/" -e 's/^\(step=[a-z]*\) running/\1 failed/' \
    -e 's/^error=.*/error=It was stopped part-way. Check which version is live, then try again./' "$OUT/status" > "$OUT/status.new"
  chmod 644 "$OUT/status.new"; mv "$OUT/status.new" "$OUT/status"
fi

# Read as the app's own user, so a link left there opens nothing the app could not read itself.
TEXT="$(as_app head -c 600 "$REQUEST" 2>/dev/null || true)"
[ -n "$TEXT" ] || exit 0
line() { printf '%s\n' "$TEXT" | sed -n "$1p"; }
ACTION="$(line 1)"; REF="$(line 2)"; ID="$(date -u +%Y%m%d-%H%M%S)"
BY="$(line 3 | tr -cd "[:alnum:] .@'_-" | cut -c1-80)"
FROM="$(live_release)"; TO=""; SUBJECT=""; STATE=running; STARTED="$(now)"; ENDED=0; ERROR=""
if [ -n "$REF" ] && ! printf '%s' "$REF" | grep -qE '^[A-Za-z0-9][A-Za-z0-9._/-]{0,99}$'; then exit 1; fi
case "$REF" in *..*) exit 1 ;; esac
LOG="$OUT/logs/$ID.log"
: > "$LOG"; chmod 644 "$LOG"

case "$ACTION" in
  check)
    STEPS=("check waiting 0 0")
    step 0 do_check
    ;;
  update)
    STEPS=("code waiting 0 0" "build waiting 0 0" "backup waiting 0 0" "restart waiting 0 0")
    step 0 do_code
    SHA="$(cat "$WORK/sha")"; SUBJECT="$(plain "$(cat "$WORK/subject")")"
    TO="$(date -u +%Y%m%d-%H%M%S)-$(printf '%s' "$SHA" | cut -c1-7)"
    save
    step 1 do_build
    step 2 do_backup
    step 3 do_restart
    write_github >> "$LOG" 2>&1 || true
    ;;
  back)
    case "$REF" in ""|*/*) exit 1 ;; esac
    TO="$REF"
    STEPS=("restart waiting 0 0")
    step 0 do_back
    ;;
  *) exit 1 ;;
esac
finish ok
