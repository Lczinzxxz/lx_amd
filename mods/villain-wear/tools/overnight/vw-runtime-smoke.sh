#!/usr/bin/env bash
# Villain Wear unattended runtime smoke test on native PengVIn, in an isolated test home.
#
#   usage: vw-runtime-smoke.sh SO OUTDIR      SO = a testkit build of libvillain_wear.so (cargo --features testkit)
#
# The test home ($ROOT/pengvin-test) has its own config file, saves and mods folder:
#   config.toml   the owner's ~/.config/PengVIn/config.toml with [title] mods and [paths] saves pointed at the test home
#   saves/        a copy of the owner's title saves, restored from saves-pristine/ before every run
#   saves/mods/   villain-wear only (SO + mod.toml); its data folder is a copy of the owner's small data files, the
#                 owner's meshpatch folders, and the repo's fur copies
# The owner's PengVIn install, saves and mod data are only read. The render config gets test_suite = on and nsfw = off,
# the script tools/overnight/villain-wear-tests.txt runs in the world, and its report decides the result.
#
# Exit: 0 suite passed, 1 suite or load failure, 2 GPU fault (also writes $ROOT/runtime.disabled: no further runtime
# runs tonight), 75 skipped (the title or PengVIn already running, or runtime.disabled present).
set -u
SO=$1; OUT=$2
ROOT=${ROOT:-$HOME/vw-overnight}
TH=$ROOT/pengvin-test
PENGVIN=${PENGVIN:-$HOME/.local/share/PengVIn/current/pengvin}
LIVE_SAVES=$HOME/.local/share/PengVIn/saves
LIVE_DATA=$LIVE_SAVES/mods/.pengvin/data/villain-wear
HERE=$(cd "$(dirname "$0")" && pwd)
REPO_MOD=$(cd "$HERE/../.." && pwd)
WORLD_TIMEOUT=${WORLD_TIMEOUT:-420}
SUITE_TIMEOUT=${SUITE_TIMEOUT:-600}
AUTO_A=${AUTO_A:-1:Enter,3:Enter,5:Enter}
RUNS=$HOME/.local/state/PengVIn/runs
mkdir -p "$OUT"
note() { echo "$(date '+%T') $*" | tee -a "$OUT/smoke.txt"; }

[ -f "$ROOT/runtime.disabled" ] && { note "SKIP: $ROOT/runtime.disabled: $(head -1 "$ROOT/runtime.disabled")"; exit 75; }
if pgrep -x pengvin >/dev/null || pgrep -f 'game_scarlett_master|pengvin run|vodka.exe' >/dev/null; then
  note "SKIP: the title or PengVIn is already running"; pgrep -af 'pengvin|game_scarlett_master|vodka.exe' >>"$OUT/smoke.txt"; exit 75
fi
[ -f "$SO" ] || { note "FAIL: no library at $SO"; exit 1; }

export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
if [ -z "${WAYLAND_DISPLAY:-}" ]; then
  for s in "$XDG_RUNTIME_DIR"/wayland-[0-9]; do [ -S "$s" ] && export WAYLAND_DISPLAY=${s##*/} && break; done
fi
export DISPLAY=${DISPLAY:-:0}
[ -n "${XAUTHORITY:-}" ] || for x in "$XDG_RUNTIME_DIR"/xauth_*; do [ -f "$x" ] && export XAUTHORITY=$x && break; done

# --- test home ---------------------------------------------------------------------------------------------------
mkdir -p "$TH/saves/mods/villain-wear" "$TH/saves/mods/.pengvin/data"
if [ ! -d "$TH/saves-pristine" ]; then
  mkdir -p "$TH/saves-pristine"
  for d in "$LIVE_SAVES"/*/; do
    n=$(basename "$d"); [ "$n" = mods ] && continue
    cp -a "$d" "$TH/saves-pristine/$n"
  done
  note "test saves copied from $LIVE_SAVES"
fi
for d in "$TH/saves-pristine"/*/; do
  n=$(basename "$d"); rm -rf "${TH:?}/saves/$n"; cp -a "$d" "$TH/saves/$n"
done
D=$TH/saves/mods/.pengvin/data/villain-wear
if [ ! -d "$D" ]; then
  mkdir -p "$D"
  find "$LIVE_DATA" -maxdepth 1 \( -type f -o -type l \) -size -8M ! -name '*.log' ! -name '*.log.prev' \
    ! -name 'villain-wear-tests*' -exec cp -a {} "$D/" \;
  for big in villain-wear-meshpatch villain-wear-meshpatch-fur; do
    [ -d "$LIVE_DATA/$big" ] && cp -a "$LIVE_DATA/$big" "$D/$big"
  done
  cp -a "$D/villain-wear-render.txt" "$D/villain-wear-render.txt.owner-copy"
  note "test data folder made from $LIVE_DATA"
fi
# the fur copies: the full set (models + strands), which lives untracked in the main checkout, not in a commit
FUR=${FUR:-$HOME/PengVIn-vw-unify/mods/villain-wear/data/villain-wear-furcopies}
[ -f "$FUR/strands.tsv" ] || { note "FAIL: no fur copy set with strands.tsv in $FUR"; exit 1; }
rsync -a --delete "$FUR/" "$D/villain-wear-furcopies/"
# render config: the owner's copy plus the test switches (the last line of a key wins? no: replace in place)
cfg=$D/villain-wear-render.txt
cp -f "$D/villain-wear-render.txt.owner-copy" "$cfg"
setkey() { if grep -qE "^\s*$1\s*=" "$cfg"; then sed -i -E "s|^\s*$1\s*=.*|$1 = $2|" "$cfg"; else echo "$1 = $2" >>"$cfg"; fi; }
setkey test_suite on; setkey test_suite_delay_s 45
# what the body split learnt in the last run goes, so every run learns again (test copy only)
rm -f "$D/villain-wear-body-split.txt"
# menu settings (they override the render config): the owner's copy with the stock leads and NSFW off, every run
st=$D/villain-wear-settings.txt
[ -f "$st.owner-copy" ] || cp -a "$st" "$st.owner-copy" 2>/dev/null || : >"$st.owner-copy"
cp -f "$st.owner-copy" "$st"
setset() { if grep -qE "^\s*$1\s*=" "$st"; then sed -i -E "s|^\s*$1\s*=.*|$1 = $2|" "$st"; else echo "$1 = $2" >>"$st"; fi; }
setset story_mod off; setset nsfw off
cp -f "$HERE/villain-wear-tests.txt" "$D/villain-wear-tests.txt"
rm -f "$D/villain-wear-tests-report.txt"
install -m 755 "$SO" "$TH/saves/mods/villain-wear/libvillain_wear.so"
sed -E 's/^enabled\s*=.*/enabled = true/' "$REPO_MOD/mod.toml" >"$TH/saves/mods/villain-wear/mod.toml"
grep -q '^enabled' "$TH/saves/mods/villain-wear/mod.toml" || echo 'enabled = true' >>"$TH/saves/mods/villain-wear/mod.toml"
printf '[enabled]\nvillain-wear = true\n' >"$TH/saves/mods/.pengvin/state.toml"
# one run per host log, so its hold figures belong to this build only
mkdir -p "$TH/saves/mods/.pengvin/logs"
mv -f "$TH/saves/mods/.pengvin/logs/villain-wear.log" "$TH/saves/mods/.pengvin/logs/villain-wear.log.prev" 2>/dev/null
mv -f "$D/villain-wear.log" "$D/villain-wear.log.prev" 2>/dev/null
# config: the owner's, with mods and saves in the test home
awk -v mods="$TH/saves/mods" '
  /^\[/ { sect=$0 }
  sect=="[title]" && /^mods *=/ { print "mods = \"" mods "\""; next }
  /^\[paths\]/ { skip=1; next } skip && /^\[/ { skip=0 } skip { next }
  { print }' "$HOME/.config/PengVIn/config.toml" >"$TH/config.toml"
printf '\n[paths]\nsaves = "%s"\n' "$TH/saves" >>"$TH/config.toml"
grep -q "^mods = \"$TH/saves/mods\"" "$TH/config.toml" || { note "FAIL: config has no test mods path"; exit 1; }

# --- run -----------------------------------------------------------------------------------------------------------
since=$(date '+%F %T')
before=$(ls -t "$RUNS"/2*[0-9].log 2>/dev/null | head -1)
setsid "$PENGVIN" run --config "$TH/config.toml" --set "dev.keys.menu=$AUTO_A" >"$OUT/stdout.log" 2>&1 </dev/null &
pid=$!
note "launched pid=$pid so=$SO ($(sha256sum "$SO" | cut -c1-12))"

stop_title() {
  kill -TERM -- "-$pid" 2>/dev/null
  for _ in $(seq 1 30); do kill -0 "$pid" 2>/dev/null || break; sleep 1; done
  kill -KILL -- "-$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
}
collect() {
  [ -n "${log:-}" ] && cp -f "$log" "$OUT/run.log"
  cp -f "$D/villain-wear.log" "$OUT/" 2>/dev/null
  cp -f "$D/villain-wear-tests-report.txt" "$OUT/" 2>/dev/null
  cp -f "$TH/saves/mods/.pengvin/logs/villain-wear.log" "$OUT/host-villain-wear.log" 2>/dev/null
  journalctl -k --since "$since" --no-pager 2>/dev/null | grep -iE 'amdgpu|drm' | tail -40 >"$OUT/kernel.txt"
  grep -ahE 'guard self-test|face_refresh|dxgi:|cursor decision|iris|colourways:|test_suite|panicked|FAILED' \
    "$OUT/villain-wear.log" "$OUT/host-villain-wear.log" 2>/dev/null | head -80 >"$OUT/key-lines.txt"
  # script-thread holds over 20 ms per feature (the stutter the player feels): the per-commit performance figure
  grep -ahoE 'vise_link: [a-z_]+ held the script thread [0-9]+ ms|mesh_patch: slow pass .*' "$OUT/host-villain-wear.log" 2>/dev/null \
    | awk '/held the script thread/ {n[$2]++; s[$2]+=$7; if ($7 > m[$2]) m[$2] = $7} /slow pass/ {print}
        END {for (k in n) printf "hold %-16s n=%d mean=%.1f max=%d\n", k, n[k], s[k] / n[k], m[k]}' >"$OUT/holds.txt"
}
gpu_fault() {
  journalctl -k --since "$since" --no-pager 2>/dev/null \
    | grep -qiE 'amdgpu.*(page fault|ring .* timeout|GPU reset|device lost|flip_done timed out|hung)'
}

log=; world=; t0=$SECONDS
while :; do
  sleep 2
  if gpu_fault; then
    note "GPU FAULT in the kernel log: stopping and disabling runtime runs"
    stop_title; collect
    echo "GPU fault $(date '+%F %T') during $SO; see $OUT/kernel.txt" >"$ROOT/runtime.disabled"
    exit 2
  fi
  if ! kill -0 "$pid" 2>/dev/null; then
    wait "$pid"; rc=$?; collect; note "FAIL: PengVIn exited (code $rc) ${world:+after the world loaded}${world:-before the world loaded}"; exit 1
  fi
  if [ -z "$log" ]; then
    cand=$(ls -t "$RUNS"/2*[0-9].log 2>/dev/null | head -1)
    [ -n "$cand" ] && [ "$cand" != "$before" ] && log=$cand && note "run log: $log"
  fi
  if [ -z "$world" ] && [ -n "$log" ] && sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -E 'input context changed menu=' \
      | sed -n '/menu=true/,$p' | grep -q 'menu=false.*walking=true'; then
    world=$SECONDS; note "world loaded after $((SECONDS - t0)) s"
  fi
  if [ -z "$world" ] && [ $((SECONDS - t0)) -ge "$WORLD_TIMEOUT" ]; then
    stop_title; collect; note "FAIL: no world after $WORLD_TIMEOUT s"; exit 1
  fi
  if [ -f "$D/villain-wear-tests-report.txt" ]; then
    sleep 5; stop_title; collect
    head -1 "$OUT/villain-wear-tests-report.txt" | tee -a "$OUT/smoke.txt"
    if gpu_fault; then echo "GPU fault $(date '+%F %T') at the end of a run; see $OUT/kernel.txt" >"$ROOT/runtime.disabled"; exit 2; fi
    grep -q '^FAIL\|script not run' "$OUT/villain-wear-tests-report.txt" && exit 1
    grep -qi 'panicked' "$OUT/villain-wear.log" 2>/dev/null && { note "FAIL: a panic in villain-wear.log"; exit 1; }
    exit 0
  fi
  if [ -n "$world" ] && [ $((SECONDS - world)) -ge "$SUITE_TIMEOUT" ]; then
    stop_title; collect; note "FAIL: no suite report $SUITE_TIMEOUT s after the world loaded"; exit 1
  fi
done
