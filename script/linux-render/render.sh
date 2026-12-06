#!/usr/bin/env bash
# Headless Markify screenshots on lemonstuff (Linux, Xvfb, software Vulkan).
#
#   render.sh <git-ref> <screen> <out.png> [VAR=value…]
#   render.sh --selftest <out.png>      render the bundled probe window (no Markify build)
#   render.sh --install                 copy these scripts to $MARKIFY_RENDER_HOME/bin
#   render.sh --stop                    stop the private Xvfb
#
# Checks out <git-ref> (origin/<ref> when that branch exists, else any commit/tag
# origin has) in a dedicated worktree, builds `markify --features screenshots`
# incrementally into a cached target dir, runs it on a private Xvfb with
# MARKIFY_FIXTURE=1 MARKIFY_OPEN=<screen> [VAR=value…], and writes <out.png>.
# Callers are serialized with flock; every step has a timeout.
#
# GPUI's X11 window doesn't implement render_to_image (gpui-pre 0.3.11 bails
# "not implemented for this platform"), so by default the frame is grabbed from
# the X server once it stops changing. RENDER_MODE=app uses MARKIFY_SHOT instead;
# auto (the default) tries it once per gpui-pre version and remembers the result.
#
# Knobs (environment): RENDER_VK=lavapipe|nvidia|system  RENDER_MODE=auto|xgrab|app
#   RENDER_SCALE=2  RENDER_DISPLAY=:99  RENDER_SCREEN=5120x3200x24  RENDER_PROFILE=dev
#   RENDER_LOCK_TIMEOUT=1800  RENDER_BUILD_TIMEOUT=2400  RENDER_RUN_TIMEOUT=90
#   RENDER_SETTLE_MS=1500  RENDER_STABLE_TIMEOUT=10  MARKIFY_RENDER_HOME  MARKIFY_RENDER_WORKTREE
#   MARKIFY_REPO
#
# Exit codes: 2 usage, 3 git, 4 build, 5 display/Vulkan, 6 app run/grab, 7 lock timeout.
set -euo pipefail

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin:${PATH:-}"
HOME_DIR=${MARKIFY_RENDER_HOME:-$HOME/.local/share/markify-render}
WORKTREE=${MARKIFY_RENDER_WORKTREE:-$HOME/Dev/.worktrees/Markify/render}
REPO=${MARKIFY_REPO:-$HOME/Dev/markify}
# A path that isn't absolute (a bare or leading ~ that didn't expand, or a
# relative one) is taken from $HOME
from_home() { case $1 in /*) printf %s "$1" ;; '~') printf %s "$HOME" ;; *) printf %s "$HOME/${1#\~/}" ;; esac; }
HOME_DIR=$(from_home "$HOME_DIR") WORKTREE=$(from_home "$WORKTREE") REPO=$(from_home "$REPO")
DISPLAY_NUM=${RENDER_DISPLAY:-:99}
SCREEN=${RENDER_SCREEN:-5120x3200x24}
SCALE=${RENDER_SCALE:-2}
VK=${RENDER_VK:-lavapipe}
MODE=${RENDER_MODE:-auto}
PROFILE=${RENDER_PROFILE:-dev}
LOCK_TIMEOUT=${RENDER_LOCK_TIMEOUT:-1800}
BUILD_TIMEOUT=${RENDER_BUILD_TIMEOUT:-2400}
RUN_TIMEOUT=${RENDER_RUN_TIMEOUT:-90}
SETTLE_MS=${RENDER_SETTLE_MS:-1500}
STABLE_TIMEOUT=${RENDER_STABLE_TIMEOUT:-10}
TARGET="$HOME_DIR/target"
SELF_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

# Keep builds and temp files on the NVMe drive (~/.cache is on the HDD here)
export TMPDIR="$HOME_DIR/tmp" CARGO_TARGET_DIR="$TARGET" UV_CACHE_DIR="$HOME_DIR/uv-cache"
mkdir -p "$HOME_DIR"/{tmp,logs,state,fonts,out} "$TARGET"

say() { printf 'render: %s\n' "$*" >&2; }
die() { local code=$1; shift; say "error: $*"; exit "$code"; }

usage() { sed -n '2,8p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2; exit 2; }

# --- one-time setup ---------------------------------------------------------

install_self() {
    local dest="$HOME_DIR/bin"
    mkdir -p "$dest"
    rsync -a --delete --exclude target "$SELF_DIR/" "$dest/"
    chmod +x "$dest/render.sh"
    say "installed to $dest/render.sh"
}

setup_fonts() {
    # GPUI on Linux matches fonts by exact family name (fontdb ignores fontconfig
    # aliases), so hearth's "Helvetica Neue" needs a face with that name: we
    # rename Nimbus Sans (metric-compatible Helvetica) and point fontdb at it.
    if [[ ! -f "$HOME_DIR/fonts/HelveticaNeue.otf" ]]; then
        say "generating Helvetica Neue stand-in fonts from Nimbus Sans"
        uv run --quiet --no-project --with fonttools python3 -I "$SELF_DIR/make-fonts.py" "$HOME_DIR/fonts" >/dev/null
    fi
    cat >"$HOME_DIR/fonts.conf" <<EOF
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<!-- Private to markify-render (FONTCONFIG_FILE), not installed for the desktop -->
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
        >"$HOME_DIR/logs/xvfb.log" 2>&1 </dev/null 9>&- &
    echo $! >"$HOME_DIR/state/xvfb.pid"
    for _ in $(seq 50); do
        DISPLAY=$DISPLAY_NUM xdpyinfo >/dev/null 2>&1 && return
        sleep 0.1
    done
    die 5 "Xvfb didn't come up; see $HOME_DIR/logs/xvfb.log"
}

stop_xvfb() {
    local pid; pid=$(cat "$HOME_DIR/state/xvfb.pid" 2>/dev/null || true)
    if [[ -n $pid ]] && kill "$pid" 2>/dev/null; then say "stopped Xvfb ($pid)"; else say "no Xvfb of ours running"; fi
    rm -f "$HOME_DIR/state/xvfb.pid"
}

vulkan_env() {
    case $VK in
        lavapipe) echo "VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json" ;;
        nvidia) echo "VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/nvidia_icd.json VK_DRIVER_FILES=/usr/share/vulkan/icd.d/nvidia_icd.json" ;;
        system) echo "" ;;
        *) die 2 "RENDER_VK must be lavapipe, nvidia or system" ;;
    esac
}

# --- git and build ----------------------------------------------------------

checkout() {
    local ref=$1 sha
    if [[ ! -d $WORKTREE ]]; then
        say "creating render worktree at $WORKTREE"
        git -C "$REPO" worktree add --detach "$WORKTREE" >/dev/null 2>&1 || die 3 "can't create worktree $WORKTREE from $REPO"
    fi
    timeout 120 git -C "$WORKTREE" fetch --quiet --prune origin || die 3 "git fetch failed"
    if sha=$(git -C "$WORKTREE" rev-parse --verify --quiet "refs/remotes/origin/$ref^{commit}"); then :
    elif sha=$(git -C "$WORKTREE" rev-parse --verify --quiet "refs/tags/$ref^{commit}"); then :
    elif [[ $ref =~ ^[0-9a-fA-F]{7,40}$ ]] && sha=$(git -C "$WORKTREE" rev-parse --verify --quiet "$ref^{commit}") \
        && [[ -n $(git -C "$WORKTREE" branch -r --contains "$sha" 2>/dev/null) ]]; then :
    else
        die 3 "ref '$ref' isn't on origin (push it first)"
    fi
    git -C "$WORKTREE" checkout --quiet --detach --force "$sha" || die 3 "checkout of $sha failed"
    git -C "$WORKTREE" clean -fdq -e target
    RESOLVED_SHA=$sha
    say "checked out $ref @ ${sha:0:9}"
}

profile_dir() { [[ $PROFILE == dev ]] && echo debug || echo "$PROFILE"; }

build_markify() {
    local log="$HOME_DIR/logs/build.log"
    say "building markify ($PROFILE, --features screenshots)"
    if ! (cd "$WORKTREE" && timeout --kill-after=10 "$BUILD_TIMEOUT" nice -n 5 \
        cargo build --profile "$PROFILE" -p markify --features screenshots) >"$log" 2>&1; then
        grep -E '^(error|warning: unused)|^\s+-->|could not find system library|pkg-config' "$log" | head -40 >&2 || true
        tail -25 "$log" >&2
        die 4 "build failed (full log: $log)"
    fi
    BIN="$TARGET/$(profile_dir)/markify"
    [[ -x $BIN ]] || die 4 "build produced no binary at $BIN"
}

build_probe() {
    local src="$SELF_DIR/probe" log="$HOME_DIR/logs/probe-build.log" dir="$HOME_DIR/probe"
    rsync -a --delete --exclude target "$src/" "$dir/"
    # Markify's lockfile keeps GPUI at the same versions, so the cached build is reused
    [[ -f $WORKTREE/Cargo.lock && ! -f $dir/Cargo.lock ]] && cp "$WORKTREE/Cargo.lock" "$dir/Cargo.lock"
    say "building the probe"
    (cd "$dir" && timeout --kill-after=10 "$BUILD_TIMEOUT" nice -n 5 cargo build --profile "$PROFILE") >"$log" 2>&1 \
        || { tail -30 "$log" >&2; die 4 "probe build failed (full log: $log)"; }
    BIN="$TARGET/$(profile_dir)/markify-render-probe"
}

gpui_version() {
    grep -A1 '^name = "gpui-pre"$' "${1:-$WORKTREE}/Cargo.lock" 2>/dev/null | sed -n 's/^version = "\(.*\)"/\1/p' | head -1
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
    [[ -n ${BIN:-} ]] && pkill -KILL -f "^$BIN( |\$)" 2>/dev/null || true
    [[ -n ${WORK:-} ]] && rm -rf "$WORK" || true
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

start_app() { # $1 = extra env assignments for this mode
    local -a envs
    # Xvfb's pointer starts mid-screen, inside the window, and would hover a row
    DISPLAY=$DISPLAY_NUM xdotool mousemove 0 0 2>/dev/null || true
    read -r -a envs <<<"$(vulkan_env) $1"
    : >"$WORK/app.log"
    env -u WAYLAND_DISPLAY -u MARKIFY_SHOT -u MARKIFY_AUDIO \
        DISPLAY="$DISPLAY_NUM" XDG_SESSION_TYPE=x11 GPUI_X11_SCALE_FACTOR="$SCALE" \
        FONTCONFIG_FILE="$HOME_DIR/fonts.conf" RUST_LOG="${RUST_LOG:-info}" RUST_BACKTRACE=1 \
        MARKIFY_FIXTURE=1 MARKIFY_HOUR=21 MARKIFY_OPEN="$SCREEN_NAME" "${envs[@]}" "${EXTRA_ENV[@]}" \
        timeout --kill-after=5 "$RUN_TIMEOUT" "$BIN" >>"$WORK/app.log" 2>&1 </dev/null 9>&- &
    APP_PID=$!
}

app_gone() { # the app (timeout's child) is no longer running: say why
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

grab_stable() { # grab until a frame repeats one of the last two (a blinking caret alternates)
    local prev="" prev2="" sum i=0 deadline
    sleep "$(awk "BEGIN{print $SETTLE_MS/1000}")"
    deadline=$((SECONDS + STABLE_TIMEOUT))
    while :; do
        kill -0 "$APP_PID" 2>/dev/null || app_gone "while its window was being grabbed"
        DISPLAY=$DISPLAY_NUM xwd -silent -id "$WIN" >"$WORK/frame.xwd" 2>>"$WORK/app.log" \
            || { kill -0 "$APP_PID" 2>/dev/null || app_gone "while its window was being grabbed"
                 app_failed "xwd failed on window $WIN"; }
        sum=$(md5sum <"$WORK/frame.xwd")
        i=$((i + 1))
        [[ $sum == "$prev" || $sum == "$prev2" ]] && break
        if ((SECONDS >= deadline)); then say "warning: frame still changing after ${STABLE_TIMEOUT}s; using the last one"; break; fi
        prev2=$prev prev=$sum
        sleep 0.5
    done
    convert "xwd:$WORK/frame.xwd" -alpha off "png:$WORK/frame.png" || app_failed "converting the grab failed"
    say "grabbed window $WIN after $i frame(s)"
}

run_xgrab() {
    start_app ""
    find_window
    grab_stable
    PNG="$WORK/frame.png"
}

run_app_mode() { # MARKIFY_SHOT path; returns 1 when render_to_image isn't available
    start_app "MARKIFY_SHOT=$WORK/shot.png"
    local code=0
    wait "$APP_PID" || code=$?
    APP_PID=""
    if [[ -s $WORK/shot.png ]]; then PNG="$WORK/shot.png"; return 0; fi
    if grep -q 'not implemented for this platform' "$WORK/app.log"; then return 1; fi
    ((code == 124)) && app_failed "timed out after ${RUN_TIMEOUT}s waiting for MARKIFY_SHOT"
    app_failed "MARKIFY_SHOT produced no image (exit $code)"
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
    local label=$1
    WORK=$(mktemp -d "$HOME_DIR/tmp/run.XXXXXX")
    ensure_xvfb
    local stamp mode=$MODE
    stamp="$HOME_DIR/state/render_to_image-unsupported-$(gpui_version "${LOCK_DIR:-$WORKTREE}")"
    if [[ $mode == auto ]]; then [[ -f $stamp ]] && mode=xgrab || mode=app; fi
    if [[ $mode == app ]]; then
        if run_app_mode; then :
        elif [[ $MODE == auto ]]; then
            say "render_to_image isn't implemented on Linux; grabbing from the X server instead"
            touch "$stamp"
            mode=xgrab
        else app_failed "render_to_image isn't implemented on this platform (try RENDER_MODE=xgrab)"; fi
    fi
    [[ $mode == xgrab ]] && run_xgrab
    check_png "$PNG"
    mkdir -p "$(dirname "$OUT")"
    cp "$PNG" "$OUT.tmp.$$" && mv -f "$OUT.tmp.$$" "$OUT"
    cp "$WORK/app.log" "$HOME_DIR/logs/last-run.log"
    say "wrote $OUT ($SIZE, $mode, vk=$VK, $label)"
    echo "$OUT"
}

# --- main ---------------------------------------------------------------------

[[ $# -ge 1 ]] || usage
case $1 in
    --install) install_self; exit 0 ;;
    --stop) stop_xvfb; exit 0 ;;
    -h|--help) usage ;;
esac

if [[ $1 == --selftest ]]; then
    [[ $# -eq 2 ]] || usage
    SELFTEST=1; SCREEN_NAME=home; OUT=$2; EXTRA_ENV=()
else
    [[ $# -ge 3 ]] || usage
    SELFTEST=0; REF=$1; SCREEN_NAME=$2; OUT=$3; shift 3; EXTRA_ENV=("$@")
    for kv in "${EXTRA_ENV[@]}"; do
        [[ $kv =~ ^[A-Za-z_][A-Za-z0-9_]*= ]] || die 2 "extra arguments must be VAR=value, got '$kv'"
        [[ $kv == MARKIFY_AUDIO=* ]] && die 2 "MARKIFY_AUDIO is never set by agents"
    done
fi
[[ $OUT == /* ]] || OUT="$PWD/$OUT"
vulkan_env >/dev/null
[[ $MODE =~ ^(auto|xgrab|app)$ ]] || die 2 "RENDER_MODE must be auto, xgrab or app"

# One render at a time: other callers queue on the lock
exec 9>"$HOME_DIR/state/lock"
if ! flock -n 9; then
    say "another render is running; waiting (up to ${LOCK_TIMEOUT}s)"
    flock -w "$LOCK_TIMEOUT" 9 || die 7 "timed out waiting for the render lock"
fi

setup_fonts
if ((SELFTEST)); then
    [[ -d $WORKTREE ]] || die 3 "no render worktree at $WORKTREE yet; run a normal render first"
    build_probe
    LOCK_DIR="$HOME_DIR/probe"
    render "selftest probe"
else
    checkout "$REF"
    build_markify
    render "$REF@${RESOLVED_SHA:0:9} $SCREEN_NAME"
fi
