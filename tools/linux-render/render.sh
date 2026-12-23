#!/usr/bin/env bash
# Headless Flint / Markify / Folio screenshots on lemonstuff (Linux, Xvfb, software Vulkan),
# rendered from a local Kiln worktree. Adapted from apps/markify/script/linux-render.
#
#   render.sh <flint|markify|folio> <worktree> <steps> <out.png> [VAR=value…]
#   render.sh --build <flint|markify|folio> <worktree>   build only (debug, --features screenshots)
#   render.sh --selftest <out.png>                 render Markify's probe window (Xvfb + Vulkan + fonts)
#   render.sh --stop                               stop our Xvfb on RENDER_DISPLAY (default :97)
#
# <worktree> is a Kiln checkout (it holds apps/flint and apps/markify). Nothing is
# fetched: what's on disk there is built and run. <steps> is the app's dev hook:
#   markify  MARKIFY_OPEN=<steps> (comma-separated, crates/markify/src/dev.rs),
#            with MARKIFY_FIXTURE=1 MARKIFY_HOUR=21 MARKIFY_NO_SYNC=1 always set
#   flint    FLINT_OPEN=<step> (one step, crates/flint/src/dev.rs; debug builds only);
#            `list` or `-` opens nothing. A fresh demo mailbox is seeded for every run
#            (crates/flint/dev/seed_demo.py) and passed as FLINT_DB.
#   folio    FOLIO_OPEN=<steps> (comma-separated, apps/folio/crates/folio/src/dev.rs), with a
#            private single-instance folder; `-` opens nothing (the start screen).
# Both apps run with a private, empty HOME, no session D-Bus (so the desktop's light/dark
# setting and a11y bus can't leak in), TZ=UTC and the wall clock pinned to
# KILN_FAKE_EPOCH (default 2026-11-04 10:30 UTC, a Wednesday) through an LD_PRELOAD shim
# (fakeclock.c), so dates in the demo mailbox render the same on every run.
#
# GPUI's X11 window has no render_to_image, so the frame is grabbed from the X server
# (xwd) once it has stopped changing: after RENDER_SETTLE_MS, grabs every 250 ms until one
# frame has held for RENDER_HOLD_MS. (Two grabs 0.5 s apart weren't enough on a loaded box:
# a search still running or covers still decoding can leave the window still that long.)
#
# Knobs (environment): RENDER_VK=lavapipe|nvidia|system  RENDER_SCALE=2  RENDER_DISPLAY=:97
#   RENDER_SCREEN=5120x3200x24  RENDER_NO_BUILD=1 (use the last build)  RENDER_BIN=<prebuilt binary>
#   RENDER_LP_THREADS=0 (llvmpipe threads; 0 = one, deterministic)  RENDER_CLOCK=fixed|real  RENDER_KEEP_WORK=1 (keep the run's temp dir and app log)
#   KILN_FAKE_EPOCH=1793788200  RENDER_LOCK_TIMEOUT=1800  RENDER_BUILD_TIMEOUT=2400
#   RENDER_RUN_TIMEOUT=90  RENDER_SETTLE_MS=2000  RENDER_HOLD_MS=1500  RENDER_STABLE_TIMEOUT=30
#   KILN_RENDER_HOME=~/.local/share/kiln-render  KILN_TARGET=~/Dev/.kiln-target
#
# Exit codes: 2 usage, 3 worktree, 4 build, 5 display/Vulkan, 6 app run/grab, 7 lock timeout,
# 8 the frame never settled (the PNG is still written: the last grab).
set -euo pipefail

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin:${PATH:-}"
HOME_DIR=${KILN_RENDER_HOME:-$HOME/.local/share/kiln-render}
TARGET_ROOT=${KILN_TARGET:-$HOME/Dev/.kiln-target}
# A path that isn't absolute (a bare or leading ~ that didn't expand, as from
# `env VAR=~/…` in zsh, or a relative one) is taken from $HOME (from Markify's 39c4b89)
from_home() { case $1 in /*) printf %s "$1" ;; '~') printf %s "$HOME" ;; *) printf %s "$HOME/${1#\~/}" ;; esac; }
HOME_DIR=$(from_home "$HOME_DIR") TARGET_ROOT=$(from_home "$TARGET_ROOT")
DISPLAY_NUM=${RENDER_DISPLAY:-:97}
SCREEN=${RENDER_SCREEN:-5120x3200x24}
SCALE=${RENDER_SCALE:-2}
VK=${RENDER_VK:-lavapipe}
CLOCK=${RENDER_CLOCK:-fixed}
FAKE_EPOCH=${KILN_FAKE_EPOCH:-1793788200}
LOCK_TIMEOUT=${RENDER_LOCK_TIMEOUT:-1800}
BUILD_TIMEOUT=${RENDER_BUILD_TIMEOUT:-2400}
RUN_TIMEOUT=${RENDER_RUN_TIMEOUT:-90}
SETTLE_MS=${RENDER_SETTLE_MS:-2000}
HOLD_MS=${RENDER_HOLD_MS:-1500}
STABLE_TIMEOUT=${RENDER_STABLE_TIMEOUT:-30}
SELF_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
KILN_DIR=$(cd "$SELF_DIR/../.." && pwd)

# Builds and temp files stay on the NVMe drive (~/.cache and ~/.worktrees are on the HDD here)
export TMPDIR="$HOME_DIR/tmp" UV_CACHE_DIR="$HOME_DIR/uv-cache" CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-3} CARGO_INCREMENTAL=${CARGO_INCREMENTAL:-0} CARGO_PROFILE_DEV_DEBUG=${CARGO_PROFILE_DEV_DEBUG:-line-tables-only}
mkdir -p "$HOME_DIR"/{tmp,logs,state,fonts,lib,mesa-cache}

say() { printf 'render: %s\n' "$*" >&2; }
die() { local code=$1; shift; say "error: $*"; exit "$code"; }
usage() { sed -n '2,10p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2; exit 2; }

# --- one-time setup ---------------------------------------------------------

setup_fonts() {
    # GPUI on Linux matches fonts by exact family name (fontdb ignores fontconfig
    # aliases), so "Helvetica Neue" needs a face with that name: Nimbus Sans renamed.
    if [[ ! -f "$HOME_DIR/fonts/HelveticaNeue.otf" ]]; then
        local theirs="$HOME/.local/share/markify-render/fonts"
        if [[ -f $theirs/HelveticaNeue.otf ]]; then
            say "copying Helvetica Neue stand-in fonts from $theirs"
            cp "$theirs"/HelveticaNeue*.otf "$HOME_DIR/fonts/"
        else
            say "generating Helvetica Neue stand-in fonts from Nimbus Sans"
            uv run --quiet --no-project --with fonttools python3 -I "$SELF_DIR/make-fonts.py" "$HOME_DIR/fonts" >/dev/null
        fi
    fi
    cat >"$HOME_DIR/fonts.conf" <<EOF
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<!-- Private to kiln-render (FONTCONFIG_FILE), not installed for the desktop -->
<fontconfig>
  <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
  <dir>$HOME_DIR/fonts</dir>
  <cachedir>$HOME_DIR/fontconfig-cache</cachedir>
  <alias binding="same"><family>Helvetica Neue</family><prefer><family>Nimbus Sans</family></prefer></alias>
  <alias binding="same"><family>Helvetica</family><prefer><family>Nimbus Sans</family></prefer></alias>
  <alias binding="same"><family>SF Pro Text</family><prefer><family>Nimbus Sans</family></prefer></alias>
  <alias binding="same"><family>-apple-system</family><prefer><family>Nimbus Sans</family></prefer></alias>
</fontconfig>
EOF
}

setup_clock() {
    local so="$HOME_DIR/lib/fakeclock.so"
    if [[ ! -f $so || $SELF_DIR/fakeclock.c -nt $so ]]; then
        cc -O2 -shared -fPIC -o "$so" "$SELF_DIR/fakeclock.c" -ldl || die 5 "can't build fakeclock.so"
    fi
    [[ $CLOCK =~ ^(fixed|real)$ ]] || die 2 "RENDER_CLOCK must be fixed or real"
    CLOCK_ENV=(TZ=UTC)
    if [[ $CLOCK == fixed ]]; then CLOCK_ENV+=(LD_PRELOAD="$so" KILN_FAKE_EPOCH="$FAKE_EPOCH"); fi
}

# --- display and Vulkan -----------------------------------------------------

ensure_xvfb() {
    if DISPLAY=$DISPLAY_NUM xdpyinfo >/dev/null 2>&1; then return; fi
    local n=${DISPLAY_NUM#:}
    if [[ -e /tmp/.X$n-lock ]]; then
        local owner; owner=$(tr -dc 0-9 </tmp/.X$n-lock)
        if [[ -n $owner ]] && kill -0 "$owner" 2>/dev/null; then
            die 5 "display $DISPLAY_NUM is locked by pid $owner but doesn't answer; set RENDER_DISPLAY"
        fi
        rm -f "/tmp/.X$n-lock" "/tmp/.X11-unix/X$n" 2>/dev/null || true
    fi
    say "starting Xvfb $DISPLAY_NUM ($SCREEN)"
    setsid nohup Xvfb "$DISPLAY_NUM" -screen 0 "$SCREEN" -nolisten tcp -noreset \
        >"$(xvfb_log)" 2>&1 </dev/null 9>&- &
    echo $! >"$(xvfb_pidfile)"
    for _ in $(seq 50); do
        DISPLAY=$DISPLAY_NUM xdpyinfo >/dev/null 2>&1 && return
        sleep 0.1
    done
    die 5 "Xvfb didn't come up; see $(xvfb_log)"
}

# One pid file and log per display, so agents on different displays don't stop each
# other's Xvfb. (Before, every display shared state/xvfb.pid; see stop_xvfb.)
xvfb_pidfile() { echo "$HOME_DIR/state/xvfb-${DISPLAY_NUM#:}.pid"; }
xvfb_log() { echo "$HOME_DIR/logs/xvfb-${DISPLAY_NUM#:}.log"; }

is_our_xvfb() { # $1 pid: alive, and an Xvfb serving $DISPLAY_NUM
    [[ $1 =~ ^[0-9]+$ ]] || return 1
    local cmd; cmd=$(tr '\0' ' ' <"/proc/$1/cmdline" 2>/dev/null) || return 1
    [[ $cmd == *Xvfb\ "$DISPLAY_NUM"\ * ]]
}

stop_xvfb() { # only RENDER_DISPLAY's Xvfb, and only one render.sh started
    local own legacy="$HOME_DIR/state/xvfb.pid" pid=""
    own=$(xvfb_pidfile)
    if is_our_xvfb "$(cat "$own" 2>/dev/null)"; then
        pid=$(cat "$own")
    elif is_our_xvfb "$(cat "$legacy" 2>/dev/null)"; then
        # A pid file from before per-display files, holding this display's Xvfb
        pid=$(cat "$legacy")
        rm -f "$legacy"
    fi
    rm -f "$own" # ours is stopping, or the file is stale (its Xvfb gone, or the pid reused)
    if [[ -n $pid ]] && kill "$pid" 2>/dev/null; then
        say "stopped Xvfb $DISPLAY_NUM ($pid)"
    else
        say "no Xvfb of ours running on $DISPLAY_NUM"
    fi
}

vulkan_env() {
    case $VK in
        # LP_NUM_THREADS=0: llvmpipe rasterizes on one thread. With its worker threads the
        # same frame comes out with ±1 differences in blended regions from run to run.
        lavapipe) echo "VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json LP_NUM_THREADS=${RENDER_LP_THREADS:-0}" ;;
        nvidia) echo "VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/nvidia_icd.json VK_DRIVER_FILES=/usr/share/vulkan/icd.d/nvidia_icd.json" ;;
        system) echo "" ;;
        *) die 2 "RENDER_VK must be lavapipe, nvidia or system" ;;
    esac
}

# --- build --------------------------------------------------------------------

build_app() { # $1 app, $2 worktree
    local app=$1 wt=$2 log="$HOME_DIR/logs/build-$1.log"
    export CARGO_TARGET_DIR="$TARGET_ROOT/$app"
    BIN="$CARGO_TARGET_DIR/debug/$app"
    if [[ -n ${RENDER_BIN:-} ]]; then
        [[ -x $RENDER_BIN ]] || die 4 "RENDER_BIN=$RENDER_BIN isn't an executable"
        BIN=$RENDER_BIN
        return
    fi
    if [[ ${RENDER_NO_BUILD:-0} == 1 ]]; then
        [[ -x $BIN ]] || die 4 "RENDER_NO_BUILD=1 but there's no build at $BIN"
        return
    fi
    say "building $app (debug, --features screenshots) from $wt"
    local t0=$SECONDS
    if ! (cd "$wt/apps/$app" && timeout --kill-after=10 "$BUILD_TIMEOUT" nice -n 5 \
        cargo build -p "$app" --features screenshots) >"$log" 2>&1; then
        grep -E '^error|^\s+-->|could not find system library|pkg-config' "$log" | head -40 >&2 || true
        tail -25 "$log" >&2
        die 4 "build failed (full log: $log)"
    fi
    [[ -x $BIN ]] || die 4 "build produced no binary at $BIN"
    say "built in $((SECONDS - t0))s"
}

build_probe() {
    local src="$KILN_DIR/apps/markify/script/linux-render/probe" log="$HOME_DIR/logs/probe-build.log" dir="$HOME_DIR/probe"
    [[ -d $src ]] || die 3 "no probe at $src"
    rsync -a --delete --exclude target "$src/" "$dir/"
    # Markify's lockfile pins the same GPUI, so the cached Markify build is reused
    cp "$KILN_DIR/apps/markify/Cargo.lock" "$dir/Cargo.lock"
    export CARGO_TARGET_DIR="$TARGET_ROOT/markify"
    say "building the probe"
    (cd "$dir" && timeout --kill-after=10 "$BUILD_TIMEOUT" nice -n 5 cargo build) >"$log" 2>&1 \
        || { tail -30 "$log" >&2; die 4 "probe build failed (full log: $log)"; }
    BIN="$CARGO_TARGET_DIR/debug/markify-render-probe"
}

# --- running and grabbing ---------------------------------------------------

APP_PID=""
cleanup() {
    if [[ -n $APP_PID ]] && kill -0 "$APP_PID" 2>/dev/null; then
        kill -TERM "$APP_PID" 2>/dev/null || true
        for _ in $(seq 20); do kill -0 "$APP_PID" 2>/dev/null || break; sleep 0.1; done
        kill -KILL "$APP_PID" 2>/dev/null || true
    fi
    # timeout(1) forwards TERM but not KILL; make sure the app itself is gone
    if [[ -n ${BIN:-} ]]; then pkill -KILL -f "^$BIN( |\$)" 2>/dev/null || true; fi
    if [[ -n ${WORK:-} && ${RENDER_KEEP_WORK:-0} != 1 ]]; then rm -rf "$WORK"; fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

app_env() { # fills APP_ENV for $APP
    APP_ENV=()
    case $APP in
        markify)
            APP_ENV=(MARKIFY_FIXTURE=1 MARKIFY_NO_SYNC=1 MARKIFY_HOUR=21 MARKIFY_OPEN="$STEPS") ;;
        flint)
            local db="$WORK/demo.db"
            env -i PATH="$PATH" HOME="$WORK/home" "${CLOCK_ENV[@]}" \
                python3 -I "$WT/apps/flint/crates/flint/dev/seed_demo.py" "$db" >"$WORK/seed.log" 2>&1 \
                || { cat "$WORK/seed.log" >&2; die 6 "seeding the demo mailbox failed"; }
            APP_ENV=(FLINT_DB="$db")
            if [[ $STEPS != list && $STEPS != - && -n $STEPS ]]; then APP_ENV+=(FLINT_OPEN="$STEPS"); fi ;;
        folio)
            APP_ENV=(FOLIO_INSTANCE_DIR="$WORK/instance")
            if [[ $STEPS != - && -n $STEPS ]]; then APP_ENV+=(FOLIO_OPEN="$STEPS"); fi ;;
        probe) APP_ENV=() ;;
    esac
}

start_app() {
    local -a vk
    read -r -a vk <<<"$(vulkan_env)"
    # Xvfb's pointer starts mid-screen, inside the window, and would hover a row
    DISPLAY=$DISPLAY_NUM xdotool mousemove 0 0 2>/dev/null || true
    mkdir -p "$WORK/home"
    : >"$WORK/app.log"
    app_env
    env -i PATH="$PATH" HOME="$WORK/home" USER="${USER:-render}" LANG=C.UTF-8 \
        DISPLAY="$DISPLAY_NUM" XDG_SESSION_TYPE=x11 GPUI_X11_SCALE_FACTOR="$SCALE" \
        FONTCONFIG_FILE="$HOME_DIR/fonts.conf" MESA_SHADER_CACHE_DIR="$HOME_DIR/mesa-cache" \
        DBUS_SESSION_BUS_ADDRESS="unix:path=$HOME_DIR/no-dbus" \
        RUST_LOG="${RUST_LOG:-info}" RUST_BACKTRACE=1 \
        "${CLOCK_ENV[@]}" "${vk[@]}" "${APP_ENV[@]}" "${EXTRA_ENV[@]}" \
        timeout --kill-after=5 "$RUN_TIMEOUT" "$BIN" >>"$WORK/app.log" 2>&1 </dev/null 9>&- &
    APP_PID=$!
}

app_gone() {
    local code=0
    wait "$APP_PID" 2>/dev/null || code=$?
    APP_PID=""
    if ((code == 124 || code == 137)); then app_failed "timed out after ${RUN_TIMEOUT}s ($1)"; fi
    app_failed "the app exited with code $code $1"
}

app_failed() {
    tail -30 "$WORK/app.log" >&2
    cp "$WORK/app.log" "$HOME_DIR/logs/last-run.log"
    die 6 "$* (log: $HOME_DIR/logs/last-run.log)"
}

find_window() { # largest viewable top-level window on our private display
    local deadline=$((SECONDS + RUN_TIMEOUT)) best="" bestarea=0 id geo w h
    while ((SECONDS < deadline)); do
        kill -0 "$APP_PID" 2>/dev/null || app_gone "before showing a window"
        while read -r id; do
            geo=$(DISPLAY=$DISPLAY_NUM xwininfo -id "$id" 2>/dev/null) || continue
            grep -q 'Map State: IsViewable' <<<"$geo" || continue
            w=$(awk '/Width:/{print $2}' <<<"$geo"); h=$(awk '/Height:/{print $2}' <<<"$geo")
            ((w * h > bestarea)) && { bestarea=$((w * h)); best=$id; }
        done < <(DISPLAY=$DISPLAY_NUM xwininfo -root -children 2>/dev/null | awk '/^ +0x[0-9a-f]+ /{print $1}')
        if [[ -n $best && $bestarea -gt 10000 ]]; then WIN=$best; return; fi
        sleep 0.2
    done
    app_failed "no window appeared within ${RUN_TIMEOUT}s"
}

# An xwd file without its header and colour table: xwd leaves unset bytes in the table's
# padding, so on some machines no two files of the same frame are equal
frame_pixels() {
    local header colours
    read -r header colours < <(od -An -v -tu4 --endian=big -w80 -N80 "$1" | awk '{print $1, $20}')
    tail -c "+$((header + colours * 12 + 1))" "$1"
}

grab_stable() { # grab every 250 ms until the frame has held still for RENDER_HOLD_MS
    local prev="" sum i=0 deadline since=0 now
    sleep "$(awk "BEGIN{print $SETTLE_MS/1000}")"
    deadline=$((SECONDS + STABLE_TIMEOUT))
    while :; do
        kill -0 "$APP_PID" 2>/dev/null || app_gone "while its window was being grabbed"
        DISPLAY=$DISPLAY_NUM xwd -silent -id "$WIN" >"$WORK/frame.xwd" 2>>"$WORK/app.log" \
            || { kill -0 "$APP_PID" 2>/dev/null || app_gone "while its window was being grabbed"
                 app_failed "xwd failed on window $WIN"; }
        sum=$(frame_pixels "$WORK/frame.xwd" | md5sum)
        now=$(date +%s%3N)
        i=$((i + 1))
        if [[ $sum != "$prev" ]]; then
            prev=$sum since=$now
        elif ((now - since >= HOLD_MS)); then
            break
        fi
        if ((SECONDS >= deadline)); then say "warning: frame still changing after ${STABLE_TIMEOUT}s; using the last one"; UNSTABLE=1; break; fi
        sleep 0.25
    done
    # -strip and no date chunks: the same pixels always give the same file (and sha256)
    convert "xwd:$WORK/frame.xwd" -alpha off -strip -define png:exclude-chunks=date,time "png:$WORK/frame.png" \
        || app_failed "converting the grab failed"
    say "grabbed window $WIN after $i frame(s)"
}

check_png() {
    local info w h sd
    info=$(identify -format '%w %h %[fx:standard_deviation]' "$1") || die 6 "output isn't a readable PNG"
    read -r w h sd <<<"$info"
    if awk "BEGIN{exit !($sd < 0.002)}"; then
        cp "$1" "$HOME_DIR/logs/last-blank.png"
        die 6 "the frame is a single flat colour (${w}x${h}); see $HOME_DIR/logs/last-blank.png"
    fi
    SIZE="${w}x${h}"
}

render() {
    WORK=$(mktemp -d "$HOME_DIR/tmp/run.XXXXXX")
    UNSTABLE=0
    ensure_xvfb
    start_app
    find_window
    grab_stable
    check_png "$WORK/frame.png"
    mkdir -p "$(dirname "$OUT")"
    cp "$WORK/frame.png" "$OUT.tmp.$$" && mv -f "$OUT.tmp.$$" "$OUT"
    cp "$WORK/app.log" "$HOME_DIR/logs/last-run.log"
    say "wrote $OUT ($SIZE, vk=$VK, clock=$CLOCK, $APP '$STEPS')"
    echo "$OUT"
    ((UNSTABLE == 0)) || exit 8
}

# --- main ---------------------------------------------------------------------

[[ $# -ge 1 ]] || usage
case $1 in
    --stop) stop_xvfb; exit 0 ;;
    -h|--help) usage ;;
esac

take_lock() { # one render or build at a time: other callers queue on the lock
    exec 9>"$HOME_DIR/state/lock"
    if ! flock -n 9; then
        say "another render is running; waiting (up to ${LOCK_TIMEOUT}s)"
        flock -w "$LOCK_TIMEOUT" 9 || die 7 "timed out waiting for the render lock"
    fi
}

check_wt() {
    if [[ $APP == folio ]]; then
        [[ -d $1/apps/folio ]] || die 3 "$1 isn't a Kiln checkout with Folio (no apps/folio)"
        return
    fi
    [[ -d $1/apps/flint && -d $1/apps/markify ]] || die 3 "$1 isn't a Kiln checkout (no apps/flint, apps/markify)"
}

EXTRA_ENV=()
case $1 in
    --build)
        [[ $# -eq 3 ]] || usage
        APP=$2; WT=$(cd "$3" 2>/dev/null && pwd) || die 3 "no such worktree $3"
        [[ $APP =~ ^(flint|markify|folio)$ ]] || die 2 "app must be flint, markify or folio"
        check_wt "$WT"; take_lock; build_app "$APP" "$WT"; exit 0 ;;
    --selftest)
        [[ $# -eq 2 ]] || usage
        APP=probe; STEPS=probe; OUT=$2
        [[ $OUT == /* ]] || OUT="$PWD/$OUT"
        vulkan_env >/dev/null; take_lock; setup_fonts; setup_clock
        build_probe
        render
        exit 0 ;;
esac

[[ $# -ge 4 ]] || usage
APP=$1; WT=$(cd "$2" 2>/dev/null && pwd) || die 3 "no such worktree $2"; STEPS=$3; OUT=$4; shift 4
EXTRA_ENV=("$@")
[[ $APP =~ ^(flint|markify|folio)$ ]] || die 2 "app must be flint, markify or folio"
check_wt "$WT"
for kv in "${EXTRA_ENV[@]}"; do
    [[ $kv =~ ^[A-Za-z_][A-Za-z0-9_]*= ]] || die 2 "extra arguments must be VAR=value, got '$kv'"
    case $kv in
        MARKIFY_AUDIO=*) die 2 "MARKIFY_AUDIO is never set by agents" ;;
        MARKIFY_FIXTURE=*|MARKIFY_NO_SYNC=*) die 2 "${kv%%=*} is always 1 here" ;;
        FLINT_DB=*) die 2 "FLINT_DB is always a fresh demo mailbox here" ;;
        HOME=*|LD_PRELOAD=*) die 2 "${kv%%=*} is set by render.sh" ;;
    esac
done
[[ $OUT == /* ]] || OUT="$PWD/$OUT"
vulkan_env >/dev/null
take_lock
setup_fonts
setup_clock
build_app "$APP" "$WT"
render
