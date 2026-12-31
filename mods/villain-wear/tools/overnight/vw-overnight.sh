#!/usr/bin/env bash
# Villain Wear unattended test + build runner.
#
# Watches a branch (default vw-unify in ~/PengVIn-vw-unify). For every new commit it checks the commit out in its own
# detached worktree, then runs, each step bounded by a timeout and a stall watchdog:
#   1. tests, one cargo test step per crate (crates touched since the last tested commit first)
#   2. the Windows DLL cross-build + check.py binary checks, and host_check.py against each host in HOSTS
#   3. the portable Linux .so (podman, x86-64-v2) + a %ymm instruction count (must be 0)
#   4. artifacts copied to $ROOT/artifacts/<sha>/ with sha256 sums
#   5. optionally the runtime smoke test (only when $ROOT/runtime.enabled exists and $ROOT/runtime.disabled does not)
# Nothing is installed anywhere except by the runtime smoke test, which only touches its own test tree.
#
# Results: $ROOT/runs/<stamp>-<sha>/ (one log per step, summary.md, steps.tsv), $ROOT/history.tsv (one line per step),
# $ROOT/LATEST (symlink to the newest run). A step that fails with an infrastructure signature (file lock timeout,
# OOM kill, podman storage error, ...) is retried once and marked "retried"; test failures are never retried.
#
#   usage: vw-overnight.sh [--once] [--hours H] [--poll SECONDS] [--ref REF] [--force]
#   env:   ROOT (default ~/vw-overnight), REPO, BRANCH, CPUS (taskset list for builds and tests)
set -u
ROOT=${ROOT:-$HOME/vw-overnight}
REPO=${REPO:-$HOME/PengVIn-vw-unify}
BRANCH=${BRANCH:-vw-unify}
WT=${WT:-$HOME/vw-wt/runner}
CPUS=${CPUS:-6-11,18-23}
MSVC_SYSROOT=${MSVC_SYSROOT:-$HOME/larp-test/deps/msvc}
PORTABLE_TARGET=${PORTABLE_TARGET:-$HOME/vw-wt/target-portable}
TEST_TARGET=${TEST_TARGET:-$HOME/vw-wt/target-runner}
WIN_TESTKIT_TARGET=${WIN_TESTKIT_TARGET:-$HOME/vw-wt/target-runner-win-testkit}
RUNTIME_EVERY=${RUNTIME_EVERY:-2400}
HOSTS=${HOSTS:-$HOME/larp-test/stock-vodka-081/pkg}
FUR=${FUR:-$REPO/mods/villain-wear/data/villain-wear-furcopies}
# every workspace package under mods/villain-wear (new crates join without editing this list)
mapfile -t CRATES < <(cd "$REPO" && cargo metadata --offline --no-deps --format-version 1 2>/dev/null \
  | python3 -c 'import json,sys; [print(p["name"]) for p in json.load(sys.stdin)["packages"] if "/mods/villain-wear/" in p["manifest_path"]]' | sort)
[ "${#CRATES[@]}" -gt 0 ] || CRATES=(villain-wear cac-core cac-ui cac-body-pure cac-input-pure cac-dxgi-pure cac-render)
STALL=${STALL:-900}      # seconds without new step output before the step counts as hung
ONCE=0; HOURS=12; POLL=300; REF=; FORCE=0
while [ $# -gt 0 ]; do
  case $1 in
    --once) ONCE=1 ;; --force) FORCE=1 ;;
    --hours) HOURS=$2; shift ;; --poll) POLL=$2; shift ;; --ref) REF=$2; shift ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac; shift
done
mkdir -p "$ROOT/runs" "$ROOT/artifacts"
exec 9>"$ROOT/.lock"
flock -n 9 || { echo "another runner holds $ROOT/.lock" >&2; exit 1; }
PIN=(taskset -c "$CPUS" nice -n 10)
DEADLINE=$((SECONDS + HOURS * 3600))
INFRA='Blocking waiting for file lock|could not compile .*signal: 9|SIGKILL|Killed signal|No space left on device|Resource temporarily unavailable|Text file busy|error: failed to (download|get|load)|Error: .*(storage|lock|overlay)|database is locked|cannot allocate memory'

log() { printf '%s %s\n' "$(date '+%F %T')" "$*" | tee -a "$ROOT/runner.log"; }

# run_step NAME TIMEOUT_S CMD... : runs in the worktree, output to $RUN/NAME.log, stall watchdog, one infra retry.
run_step() {
  local name=$1 limit=$2; shift 2
  local out=$RUN/$name.log attempt=1 rc t0 dur note=
  while :; do
    t0=$SECONDS
    : >"$out"
    ( cd "$WT" && exec setsid timeout -k 30 "$limit" "$@" ) >>"$out" 2>&1 &
    local pid=$! last=0 idle=0 size
    while kill -0 "$pid" 2>/dev/null; do
      sleep 15
      size=$(stat -c %s "$out" 2>/dev/null || echo 0)
      if [ "$size" != "$last" ]; then last=$size; idle=0; else idle=$((idle + 15)); fi
      if [ "$idle" -ge "$STALL" ]; then
        echo "WATCHDOG: no output for $STALL s, killing the step" >>"$out"; note="stalled"
        pkill -TERM -s "$(ps -o sid= -p "$pid" | tr -d ' ')" 2>/dev/null; sleep 5; kill -KILL "$pid" 2>/dev/null
      fi
    done
    wait "$pid"; rc=$?
    dur=$((SECONDS - t0))
    [ "$rc" = 124 ] || [ "$rc" = 137 ] && [ -z "$note" ] && note="timeout"
    if [ "$rc" != 0 ] && [ "$attempt" = 1 ] && ! grep -qE 'test result: FAILED|panicked at' "$out" && grep -qE "$INFRA" "$out"; then
      log "  $name: infrastructure failure (rc=$rc), retrying once"; cp "$out" "$out.attempt1"
      attempt=2; note="retried"; sleep 60; continue
    fi
    break
  done
  local counts
  counts=$(grep -E '^test result:' "$out" | awk '{p+=$4; f+=$6; i+=$8} END {if (NR) printf "pass=%d fail=%d ignored=%d", p, f, i}')
  printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$name" "$rc" "$dur" "${note:-}" "${counts:-}" "$out" >>"$RUN/steps.tsv"
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$(date '+%F %T')" "$SHA" "$name" "$rc" "$dur" "${note:-}" "${counts:-}" >>"$ROOT/history.tsv"
  log "  $name rc=$rc ${dur}s ${note:-} ${counts:-}"
  return "$rc"
}

crates_touched() { # crates whose files changed between $1 and $2 (all when $1 is empty)
  local from=$1 to=$2 files c
  [ -z "$from" ] && { printf '%s\n' "${CRATES[@]}"; return; }
  files=$(git -C "$REPO" diff --name-only "$from" "$to" 2>/dev/null)
  for c in "${CRATES[@]}"; do
    case $c in
      villain-wear) grep -qE '^mods/villain-wear/(src|Cargo.toml|testkit)/' <<<"$files" && echo "$c" ;;
      cac-core) grep -q '^mods/villain-wear/cac-menu/core/' <<<"$files" && echo "$c" ;;
      cac-ui) grep -q '^mods/villain-wear/cac-menu/ui/' <<<"$files" && echo "$c" ;;
      cac-body-pure) grep -q '^mods/villain-wear/cac-menu/body-pure/' <<<"$files" && echo "$c" ;;
      cac-input-pure) grep -q '^mods/villain-wear/cac-menu/input-pure/' <<<"$files" && echo "$c" ;;
      cac-dxgi-pure) grep -q '^mods/villain-wear/cac-menu/dxgi-pure/' <<<"$files" && echo "$c" ;;
      cac-render) grep -q '^mods/villain-wear/cac-menu/render/' <<<"$files" && echo "$c" ;;
    esac
  done
}

cycle() {
  SHA=$1
  local short=${SHA:0:9} stamp; stamp=$(date +%Y%m%d-%H%M%S)
  RUN=$ROOT/runs/$stamp-$short; mkdir -p "$RUN"; : >"$RUN/steps.tsv"
  ln -sfn "$RUN" "$ROOT/LATEST"
  log "cycle $short ($(git -C "$REPO" log -1 --format=%s "$SHA" | cut -c1-90))"
  if [ ! -d "$WT/.git" ] && [ ! -f "$WT/.git" ]; then git -C "$REPO" worktree add -q --detach "$WT" "$SHA" || return 1; fi
  git -C "$WT" checkout -q --detach --force "$SHA" || { log "checkout failed"; return 1; }
  # fur copies: the commit tracks only part of the set (the strand files are untracked data built by tools/strandcopy),
  # so the integration tree's whole set is copied over the checkout's (the fur set test then checks the shipped set)
  local fd=$WT/mods/villain-wear/data/villain-wear-furcopies
  [ -L "$fd" ] && rm -f "$fd"
  [ -f "$FUR/strands.tsv" ] && mkdir -p "$fd" && rsync -a "$FUR/" "$fd/"
  local prev; prev=$(cat "$ROOT/last-tested" 2>/dev/null || true)
  local first rest c; first=$(crates_touched "$prev" "$SHA")
  rest=$(printf '%s\n' "${CRATES[@]}" | grep -vxF -f <(printf '%s\n' $first) || true)
  echo "targeted first: ${first:-none}" >"$RUN/order.txt"
  local fails=0
  # the menu's software rasterizer and catalog code are this workspace's own crates, built at opt-level 0 in tests by
  # default: cac-ui's suite took 1005 s that way, 181 s (with its build) at opt-level 2; same tests, same results
  local opt=(--config 'profile.dev.package.cac-ui.opt-level=2' --config 'profile.dev.package.cac-render.opt-level=2'
             --config 'profile.dev.package.cac-core.opt-level=2' --config 'profile.dev.package.cac-body-pure.opt-level=2')
  for c in $first $rest; do
    CARGO_TARGET_DIR=$TEST_TARGET run_step "test-$c" 2400 "${PIN[@]}" cargo test --offline -q --no-fail-fast "${opt[@]}" -p "$c" || fails=$((fails + 1))
  done
  # the in-mod test suite, capture and probe tooling only build with the testkit feature
  CARGO_TARGET_DIR=$TEST_TARGET run_step test-villain-wear-testkit 2400 "${PIN[@]}" cargo test --offline -q --no-fail-fast "${opt[@]}" -p villain-wear --features testkit --lib || fails=$((fails + 1))
  run_step win-build 3600 env MSVC_SYSROOT="$MSVC_SYSROOT" "${PIN[@]}" sh mods/villain-wear/windows/build.sh || fails=$((fails + 1))
  local dll=$WT/mods/villain-wear/windows/target/x86_64-pc-windows-msvc/release/cac_menu.dll
  grep -q 'all binary checks passed' "$RUN/win-build.log" || { echo "binary checks line missing" >>"$RUN/win-build.log"; }
  local h
  for h in $HOSTS; do
    [ -d "$h" ] && run_step "host-check-$(basename "$(dirname "$h")")" 300 python3 mods/villain-wear/windows/host_check.py "$h" || true
  done
  run_step linux-build 3600 "${PIN[@]}" podman run --rm --userns=keep-id --security-opt label=disable \
    -e HOME="$HOME" -e PATH="$HOME/.cargo/bin:/usr/bin:/bin" -e RUSTFLAGS="-C target-cpu=x86-64-v2" \
    -e CARGO_TARGET_DIR="$PORTABLE_TARGET" -v "$HOME:$HOME" -v "$PORTABLE_TARGET:$PORTABLE_TARGET" -w "$WT" \
    vw-build:24.04 cargo build -q --release --offline -p villain-wear || fails=$((fails + 1))
  local so=$PORTABLE_TARGET/release/libvillain_wear.so ymm=n/a
  if [ -f "$so" ]; then ymm=$(objdump -d "$so" | grep -c '%ymm'); fi
  echo "ymm_instructions=$ymm" >>"$RUN/linux-build.log"
  if [ "$ymm" != 0 ]; then
    fails=$((fails + 1))
    # which functions: a target-cpu leak shows everywhere, one dependency's runtime-dispatched path in one place
    objdump -d --no-show-raw-insn "$so" | awk '/^[0-9a-f]+ <.*>:$/ {fn=$2} /%ymm/ {print fn}' | sort | uniq -c | sort -rn | head -20 \
      | sed 's/^/ymm_in /' | tee -a "$RUN/linux-build.log" >>"$RUN/failures.txt"
  fi
  local art=$ROOT/artifacts/$short; mkdir -p "$art"
  [ -f "$dll" ] && cp -f "$dll" "$art/villain-wear.dll"
  [ -f "$so" ] && cp -f "$so" "$art/libvillain_wear.so"
  (cd "$art" && sha256sum ./* >SHA256SUMS 2>/dev/null)
  # runtime runs: at most one pair per RUNTIME_EVERY seconds (the title takes the GPU for minutes), never after a
  # failed step, never once a GPU fault wrote runtime.disabled
  last_rt=$(cat "$ROOT/.last-runtime" 2>/dev/null || echo 0)
  if [ -f "$ROOT/runtime.enabled" ] && [ ! -f "$ROOT/runtime.disabled" ] && [ "$fails" = 0 ] \
      && [ $(($(date +%s) - last_rt)) -ge "$RUNTIME_EVERY" ]; then
    date +%s >"$ROOT/.last-runtime"
    if CARGO_TARGET_DIR=$TEST_TARGET run_step linux-testkit-build 2400 "${PIN[@]}" cargo build -q --release --offline -p villain-wear --features testkit; then
      cp -f "$TEST_TARGET/release/libvillain_wear.so" "$art/libvillain_wear-testkit.so"
      run_step runtime-pengvin 1500 env FUR="$FUR" bash "$WT/mods/villain-wear/tools/overnight/vw-runtime-smoke.sh" "$art/libvillain_wear-testkit.so" "$RUN/runtime-pengvin"
      case $? in 0|75) ;; *) fails=$((fails + 1)) ;; esac
    else fails=$((fails + 1)); fi
    if [ ! -f "$ROOT/runtime.disabled" ] && [ -f "$WT/mods/villain-wear/tools/overnight/vw-vodka-smoke.sh" ] \
        && CARGO_TARGET_DIR=$WIN_TESTKIT_TARGET run_step win-testkit-build 3600 env MSVC_SYSROOT="$MSVC_SYSROOT" "${PIN[@]}" sh mods/villain-wear/windows/build.sh --features testkit; then
      cp -f "$WIN_TESTKIT_TARGET/x86_64-pc-windows-msvc/release/cac_menu.dll" "$art/villain-wear-testkit.dll"
      run_step runtime-vodka081 1500 env FUR="$FUR" bash "$WT/mods/villain-wear/tools/overnight/vw-vodka-smoke.sh" "$art/villain-wear-testkit.dll" "$RUN/runtime-vodka081"
      case $? in 0|75) ;; *) fails=$((fails + 1)) ;; esac
    fi
  fi
  {
    echo "# Villain Wear runner: $short"
    echo; echo "commit: $SHA  ($(git -C "$REPO" log -1 --format='%s' "$SHA"))"
    echo "finished: $(date '+%F %T')  failed steps: $fails  ymm: $ymm"
    echo; echo "| step | rc | seconds | note | counts |"; echo "|---|---|---|---|---|"
    awk -F'\t' '{printf "| %s | %s | %s | %s | %s |\n", $1, $2, $3, $4, $5}' "$RUN/steps.tsv"
    echo; echo "artifacts: $art"; cat "$art/SHA256SUMS" 2>/dev/null
    echo; echo "## failures"; grep -hE '^test .* FAILED|panicked at|^error(\[|:)' "$RUN"/*.log 2>/dev/null | head -40
  } >"$RUN/summary.md"
  echo "$SHA" >"$ROOT/last-tested"
  log "cycle $short done: failed steps $fails -> $RUN/summary.md"
}

log "runner start: branch $BRANCH, ${HOURS}h, poll ${POLL}s, cpus $CPUS"
while [ "$SECONDS" -lt "$DEADLINE" ]; do
  sha=$(git -C "$REPO" rev-parse "${REF:-$BRANCH}" 2>/dev/null) || { log "cannot resolve ${REF:-$BRANCH}"; exit 1; }
  if [ "$FORCE" = 1 ] || [ "$sha" != "$(cat "$ROOT/last-tested" 2>/dev/null)" ]; then
    FORCE=0; cycle "$sha"
  fi
  [ "$ONCE" = 1 ] && break
  sleep "$POLL"
done
log "runner end"
