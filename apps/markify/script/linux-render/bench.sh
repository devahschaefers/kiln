#!/usr/bin/env bash
# Time Markify's frames on lemonstuff (runs there; script/frame-bench-remote
# sends it over ssh). Builds <git-ref> in release, runs the fixture app on a
# private headless X server with MARKIFY_FRAME_STATS=1 and
# MARKIFY_OPEN=<steps>,quit, and prints the frame-stats and scrollbench lines.
#
#   bench.sh <git-ref> <steps> [VAR=value…]
#
# Knobs: RENDER_VK=lavapipe (default, CPU rasterizer) or nvidia.
# Everything stays on the NVMe drive. See docs/performance.md.
set -euo pipefail

HOME_DIR=${MARKIFY_RENDER_HOME:-$HOME/.local/share/markify-render}
WT=${MARKIFY_BENCH_WORKTREE:-$HOME/Dev/.worktrees/Markify/frame-bench}
REPO=${MARKIFY_REPO:-$HOME/Dev/markify}
export TMPDIR="$HOME_DIR/tmp" CARGO_TARGET_DIR="$HOME_DIR/target-bench"
mkdir -p "$TMPDIR" "$HOME_DIR/logs" "$CARGO_TARGET_DIR"

if [[ $# -lt 2 ]]; then
    sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 2
fi
ref=$1 steps=$2
shift 2
for kv in "$@"; do
    [[ $kv =~ ^[A-Za-z_][A-Za-z0-9_]*= ]] || { echo "bench: extra arguments must be VAR=value, got '$kv'" >&2; exit 2; }
    [[ $kv == MARKIFY_AUDIO=* ]] && { echo "bench: MARKIFY_AUDIO is never set by agents" >&2; exit 2; }
done

git -C "$REPO" fetch -q origin
[[ -d $WT ]] || git -C "$REPO" worktree add -q --detach "$WT" origin/main
sha=$(git -C "$REPO" rev-parse --verify -q "origin/$ref^{commit}" || git -C "$REPO" rev-parse --verify "$ref^{commit}")
git -C "$WT" checkout -q --detach "$sha"
echo "bench: building $ref@${sha:0:9} (release)…" >&2
if ! (cd "$WT" && nice -n 5 cargo build --release -p markify) >"$HOME_DIR/logs/bench-build.log" 2>&1; then
    grep -E '^error' -A8 "$HOME_DIR/logs/bench-build.log" | head -40 >&2
    exit 4
fi

case ${RENDER_VK:-lavapipe} in
    lavapipe) icd=/usr/share/vulkan/icd.d/lvp_icd.json ;;
    nvidia) icd=/usr/share/vulkan/icd.d/nvidia_icd.json ;;
    *) echo "bench: RENDER_VK must be lavapipe or nvidia" >&2; exit 2 ;;
esac
echo "bench: running $steps (${RENDER_VK:-lavapipe})" >&2
log="$HOME_DIR/logs/bench-run.log"
status=0
xvfb-run -a -s "-screen 0 3200x2000x24 -nolisten tcp" \
    env -u WAYLAND_DISPLAY -u MARKIFY_AUDIO -u MARKIFY_SHOT \
    VK_ICD_FILENAMES="$icd" VK_DRIVER_FILES="$icd" XDG_SESSION_TYPE=x11 GPUI_X11_SCALE_FACTOR=2 \
    FONTCONFIG_FILE="$HOME_DIR/fonts.conf" RUST_LOG=info MARKIFY_FRAME_STATS=1 \
    MARKIFY_FIXTURE=1 MARKIFY_NO_SYNC=1 MARKIFY_HOUR=21 MARKIFY_OPEN="$steps,quit" "$@" \
    timeout --kill-after=5 300 "$CARGO_TARGET_DIR/release/markify" >"$log" 2>&1 </dev/null || status=$?
grep -E 'scrollbench:|frame stats:|panicked' "$log" | sed -E 's/^\[[^]]*\] //' || true
((status == 0)) || { echo "bench: the app exited with $status (see $log on $(hostname))" >&2; exit 6; }
