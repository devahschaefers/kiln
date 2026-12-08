# Shared by Folio's benchmark scripts (sourced, not run).
#
# Knobs: FOLIO_CORPUS (default the pdf-spike corpus), BENCH_DISPLAY (:96), BENCH_SCALE (2),
#   BENCH_VK=nvidia|lavapipe|system (nvidia: frame times on software Vulkan mean nothing),
#   FOLIO_BIN (a prebuilt binary; else a release build), BENCH_SIZE (960x1040)
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
APP_DIR=$(cd "$HERE/.." && pwd)
CORPUS=${FOLIO_CORPUS:-$HOME/Dev/.worktrees/pdf-spike/corpus}
DISPLAY_NUM=${BENCH_DISPLAY:-:96}
SCALE=${BENCH_SCALE:-2}
VK=${BENCH_VK:-nvidia}
SIZE=${BENCH_SIZE:-960x1040}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$HOME/Dev/.kiln-target/folio}
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-3}
WORK=$(mktemp -d "${TMPDIR:-/tmp}/folio-bench.XXXXXX")
STARTED_XVFB=""
PIDS=()

say() { printf 'bench: %s\n' "$*" >&2; }

cleanup() {
    for p in "${PIDS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
    sleep 0.3
    for p in "${PIDS[@]}"; do kill -KILL "$p" 2>/dev/null || true; done
    if [[ -n $STARTED_XVFB ]]; then kill "$STARTED_XVFB" 2>/dev/null || true; fi
    rm -rf "$WORK"
}
trap cleanup EXIT

build() {
    if [[ -n ${FOLIO_BIN:-} ]]; then BIN=$FOLIO_BIN; return; fi
    say "building folio (release)"
    (cd "$APP_DIR" && nice -n 5 cargo build --release -p folio -p folio-engine --bins) >"$WORK/build.log" 2>&1 \
        || { tail -30 "$WORK/build.log" >&2; exit 4; }
    BIN=$CARGO_TARGET_DIR/release/folio
}

display() {
    if DISPLAY=$DISPLAY_NUM xdpyinfo >/dev/null 2>&1; then return; fi
    say "starting Xvfb $DISPLAY_NUM"
    Xvfb "$DISPLAY_NUM" -screen 0 3840x2400x24 -nolisten tcp -noreset >"$WORK/xvfb.log" 2>&1 </dev/null &
    STARTED_XVFB=$!
    for _ in $(seq 50); do DISPLAY=$DISPLAY_NUM xdpyinfo >/dev/null 2>&1 && return; sleep 0.1; done
    say "Xvfb didn't come up"; exit 5
}

vk_env() {
    case $VK in
        lavapipe) echo "VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json" ;;
        nvidia) echo "VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/nvidia_icd.json VK_DRIVER_FILES=/usr/share/vulkan/icd.d/nvidia_icd.json" ;;
        *) echo "" ;;
    esac
}

# run_folio <log> [VAR=value…] -- [args…]: start Folio in the background (pid in APP_PID)
run_folio() {
    local log=$1; shift
    local -a envs=() vk
    while [[ $# -gt 0 && $1 != -- ]]; do envs+=("$1"); shift; done
    [[ ${1:-} == -- ]] && shift
    read -r -a vk <<<"$(vk_env)"
    env DISPLAY="$DISPLAY_NUM" GPUI_X11_SCALE_FACTOR="$SCALE" FOLIO_SIZE="$SIZE" \
        FOLIO_INSTANCE_DIR="$WORK/instance" XDG_SESSION_TYPE=x11 WAYLAND_DISPLAY= \
        "${vk[@]}" "${envs[@]}" "$BIN" "$@" >>"$log" 2>&1 </dev/null &
    APP_PID=$!
    PIDS+=("$APP_PID")
}

now_ns() { date +%s%N; }

# median of numbers on stdin
median() { sort -n | awk '{a[NR]=$1} END{if(NR==0){print "nan"} else if(NR%2){print a[(NR+1)/2]} else {print (a[NR/2]+a[NR/2+1])/2}}'; }

# json_field <field> : from one JSON line on stdin
json_field() { python3 -I -c 'import json,sys; print(json.loads(sys.stdin.readline())[sys.argv[1]])' "$1"; }
