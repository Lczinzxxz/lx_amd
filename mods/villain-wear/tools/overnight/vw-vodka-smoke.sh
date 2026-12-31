#!/usr/bin/env bash
# Villain Wear runtime smoke test of the Windows DLL in the VODKA 0.8.1 test tree (~/larp-test/stock-vodka-081/test),
# run under Proton through ~/larp-test/run.sh. One run: the in-mod test suite (villain-wear-tests.txt beside this
# script) on a testkit DLL, its report, the key log lines (face refresh, eye colour, cursor, overlay) and the
# script-thread holds.
#
# The test tree is put back as it was after every run: the files this script replaces (winmm.dll, the render config,
# the test script, the fur copies, and d3d12.dll/d3d12core.dll which run.sh replaces with the patched vkd3d) are saved to $ROOT/vodka-backup the first time and restored at the end, and the
# saves (data, a link into the 0.7.5 test tree) are restored from $ROOT/vodka-backup/saves before each run.
#
# usage: vw-vodka-smoke.sh DLL OUT_DIR
# exit:  0 suite passed, 1 failed or crashed or timed out, 2 GPU fault (writes $ROOT/runtime.disabled), 75 skipped
set -u
DLL=$1 OUT=$2
ROOT=${ROOT:-$HOME/vw-overnight}
TREE=$HOME/larp-test/stock-vodka-081/test
HERE=$(cd "$(dirname "$0")" && pwd)
REPO_MOD=$(cd "$HERE/../.." && pwd)
BK=$ROOT/vodka-backup
TIMEOUT=${TIMEOUT:-1200}
mkdir -p "$OUT"
note() { echo "$(date '+%T') $*" | tee -a "$OUT/smoke.txt"; }

[ -f "$ROOT/runtime.disabled" ] && { note "SKIP: $ROOT/runtime.disabled: $(head -1 "$ROOT/runtime.disabled")"; exit 75; }
if pgrep -x pengvin >/dev/null || pgrep -f 'game_scarlett_master|pengvin run|vodka.exe|larp-mods.exe' >/dev/null; then
  note "SKIP: the title, PengVIn or VODKA is already running"; exit 75
fi
[ -f "$DLL" ] || { note "FAIL: no DLL $DLL"; exit 1; }
[ -d "$TREE/bin" ] || { note "SKIP: no test tree $TREE"; exit 75; }
saves=$(readlink -f "$TREE/data")

# --- back up once, restore on exit --------------------------------------------------------------------------------
if [ ! -f "$BK/.done" ]; then
  mkdir -p "$BK/bin"
  for f in winmm.dll d3d12.dll d3d12core.dll villain-wear-render.txt villain-wear-settings.txt villain-wear-tests.txt villain-wear-tests-report.txt; do
    [ -e "$TREE/bin/$f" ] && cp -a "$TREE/bin/$f" "$BK/bin/$f"
  done
  [ -d "$TREE/bin/villain-wear-furcopies" ] && cp -a "$TREE/bin/villain-wear-furcopies" "$BK/bin/villain-wear-furcopies"
  cp -a "$saves" "$BK/saves"
  : >"$BK/.done"
  note "test tree backed up to $BK"
fi
restore() {
  for f in winmm.dll d3d12.dll d3d12core.dll villain-wear-render.txt villain-wear-settings.txt villain-wear-tests.txt villain-wear-tests-report.txt; do
    if [ -e "$BK/bin/$f" ]; then cp -a "$BK/bin/$f" "$TREE/bin/$f"; else rm -f "$TREE/bin/$f"; fi
  done
  if [ -d "$BK/bin/villain-wear-furcopies" ]; then
    rsync -a --delete "$BK/bin/villain-wear-furcopies/" "$TREE/bin/villain-wear-furcopies/"
  fi
  # the title autosaves into the test saves: put them back too, so the tree is as it was before the run
  rsync -a --delete "$BK/saves/" "$saves/"
}
trap restore EXIT
rsync -a --delete "$BK/saves/" "$saves/"

# --- install the test build -----------------------------------------------------------------------------------------
install -m 755 "$DLL" "$TREE/bin/winmm.dll"
# the fur copies: the full set (models + strands), which lives untracked in the main checkout, not in a commit
FUR=${FUR:-$HOME/PengVIn-vw-unify/mods/villain-wear/data/villain-wear-furcopies}
[ -f "$FUR/strands.tsv" ] || { note "FAIL: no fur copy set with strands.tsv in $FUR"; exit 1; }
rsync -a --delete "$FUR/" "$TREE/bin/villain-wear-furcopies/"
cfg=$TREE/bin/villain-wear-render.txt
cp -f "$BK/bin/villain-wear-render.txt" "$cfg" 2>/dev/null || : >"$cfg"
setkey() { if grep -qE "^\s*$1\s*=" "$cfg"; then sed -i -E "s|^\s*$1\s*=.*|$1 = $2|" "$cfg"; else echo "$1 = $2" >>"$cfg"; fi; }
setkey test_suite on; setkey test_suite_delay_s 45
# what the body split learnt in the last run goes, so every run learns again (test copy only)
rm -f "$TREE/bin/villain-wear-body-split.txt"
# menu settings override the render config: stock leads, NSFW off (restored from the backup after the run)
st=$TREE/bin/villain-wear-settings.txt
cp -f "$BK/bin/villain-wear-settings.txt" "$st" 2>/dev/null || : >"$st"
setset() { if grep -qE "^\s*$1\s*=" "$st"; then sed -i -E "s|^\s*$1\s*=.*|$1 = $2|" "$st"; else echo "$1 = $2" >>"$st"; fi; }
setset story_mod off; setset nsfw off
cp -f "$HERE/villain-wear-tests.txt" "$TREE/bin/villain-wear-tests.txt"
rm -f "$TREE/bin/villain-wear-tests-report.txt"
[ -f "$TREE/bin/villain-wear.log" ] && mv -f "$TREE/bin/villain-wear.log" "$TREE/bin/villain-wear.log.prev"

# --- run ------------------------------------------------------------------------------------------------------------
since=$(date '+%F %T')
mkdir -p "$TREE/logs"; play=$TREE/logs/play.log
# an older run's log must not be read as this run's (a GPU failure line in it would stop the night's runtime runs)
[ -f "$play" ] && mv -f "$play" "$TREE/logs/play-prev.log"
python3 "$HERE/vw-press-a.py" "$play" --timeout "$TIMEOUT" >"$OUT/press-a.log" 2>&1 &
pa=$!
NO_MOD_CHECK=1 PKG_DIR=$TREE EXE=vodka.exe setsid bash "$HOME/larp-test/run.sh" "$TIMEOUT" >"$OUT/run-sh.log" 2>&1 </dev/null &
pid=$!
note "launched VODKA 0.8.1 test tree pid=$pid dll=$(sha256sum "$DLL" | cut -c1-12)"

stop_title() {
  kill -TERM -- "-$pid" 2>/dev/null
  for _ in $(seq 1 20); do kill -0 "$pid" 2>/dev/null || break; sleep 1; done
  kill -KILL -- "-$pid" 2>/dev/null
  WINEPREFIX=$HOME/larp-test/prefix "$HOME/.steam/root/compatibilitytools.d/proton-cachyos-11.0-20261015-viewtree/files/bin/wineserver" -k 2>/dev/null
  wait "$pid" 2>/dev/null
  kill "$pa" 2>/dev/null
}
collect() {
  cp -f "$play" "$OUT/play.log" 2>/dev/null
  cp -f "$TREE/bin/villain-wear.log" "$OUT/" 2>/dev/null
  cp -f "$TREE/bin/villain-wear-tests-report.txt" "$OUT/" 2>/dev/null
  journalctl -k --since "$since" --no-pager 2>/dev/null | grep -iE 'amdgpu|drm' | tail -40 >"$OUT/kernel.txt"
  grep -ahE 'guard self-test|face_refresh|dxgi:|cursor decision|iris|tex_native|colourways:|test_suite|panicked|FAILED' \
    "$OUT/villain-wear.log" 2>/dev/null | head -80 >"$OUT/key-lines.txt"
  grep -ahoE 'held the script thread [0-9]+ ms|[a-z_]+ held [a-z ]*[0-9]+ ms' "$OUT/villain-wear.log" 2>/dev/null | sort | uniq -c | sort -rn | head -20 >"$OUT/holds.txt"
}
gpu_fault() {
  journalctl -k --since "$since" --no-pager 2>/dev/null \
    | grep -qiE 'amdgpu.*(page fault|ring .* timeout|GPU reset|device lost|flip_done timed out|hung)' && return 0
  sed 's/\x1b\[[0-9;]*m//g' "$play" 2>/dev/null | grep -qE 'host GPU failure|device removed|DEVICE_REMOVED|VK_ERROR_DEVICE_LOST'
}

t0=$SECONDS
while :; do
  sleep 3
  if gpu_fault; then
    note "GPU FAULT: stopping and disabling runtime runs"
    stop_title; collect
    echo "GPU fault $(date '+%F %T') in the VODKA 0.8.1 run of $DLL; see $OUT/kernel.txt and $OUT/play.log" >"$ROOT/runtime.disabled"
    exit 2
  fi
  if ! kill -0 "$pid" 2>/dev/null; then
    wait "$pid"; rc=$?; kill "$pa" 2>/dev/null; collect; note "FAIL: VODKA ended (run.sh code $rc) before the suite reported"; exit 1
  fi
  if [ -f "$TREE/bin/villain-wear-tests-report.txt" ]; then
    sleep 5; stop_title; collect
    head -1 "$OUT/villain-wear-tests-report.txt" | tee -a "$OUT/smoke.txt"
    if gpu_fault; then echo "GPU fault $(date '+%F %T') at the end of a VODKA run; see $OUT/kernel.txt" >"$ROOT/runtime.disabled"; exit 2; fi
    grep -q '^FAIL\|script not run' "$OUT/villain-wear-tests-report.txt" && exit 1
    grep -qi 'panicked' "$OUT/villain-wear.log" 2>/dev/null && { note "FAIL: a panic in villain-wear.log"; exit 1; }
    exit 0
  fi
  if [ $((SECONDS - t0)) -ge "$TIMEOUT" ]; then
    stop_title; collect; note "FAIL: no suite report after $TIMEOUT s"; exit 1
  fi
done
