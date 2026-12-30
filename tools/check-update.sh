#!/usr/bin/env bash
# Flint's and Markify's updates end to end (docs/updates.md), as apps/folio/script/check-update
# does it for Folio: real builds, installed in a sandbox home and published to a registry folder,
# restarted with a real click on "Update ready".
#   1. a newer build is downloaded, the pill shows, and a click on it moves to that build, with
#      all that was being written or set still there;
#   2. a build that spoils the data and then can't open it: the old one is back with the data as
#      it was, and says so.
#
#   tools/check-update.sh <flint|markify> <folder for the pictures>
#
# Neither has a Linux installer, so its program alone is what is installed. They run without a
# network (bwrap): Flint on a made-up mailbox, Markify on its made-up library (MARKIFY_FIXTURE)
# beside a library file as a real run leaves it.
#
# Knobs: CHECK_DISPLAY (:101), CHECK_KEEP=1 (leave the sandbox, with its logs)
set -euo pipefail
[[ $# == 2 && $1 =~ ^(flint|markify)$ ]] || { sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2; }
APP=$1 PICTURES=$2
KILN=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
source "$KILN/tools/test-registry.sh"
TARGETS=${KILN_TARGET:-$HOME/Dev/.kiln-target}
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-3}
export DISPLAY=${CHECK_DISPLAY:-:101}
mkdir -p "$PICTURES"
# (By its real path, as the updater and pgrep have it)
WORK=$(realpath "$(mktemp -d "${TMPDIR:-/tmp}/$APP-update.XXXXXX")")
XVFB=""
say() { printf 'check: %s\n' "$*" >&2; }
finish() {
    pkill -KILL -f "^$WORK/" 2>/dev/null || true
    [[ -z $XVFB ]] || kill "$XVFB" 2>/dev/null || true
    if [[ -n ${CHECK_KEEP:-} ]]; then say "kept $WORK"; else rm -rf "$WORK"; fi
}
trap finish EXIT

SECONDS=0
say "building $APP as build 1 and as build 2, and kiln-registry (debug)"
for n in 1 2; do
    (cd "$KILN/apps/$APP" && KILN_BUILD_NUMBER=$n CARGO_TARGET_DIR=$TARGETS/$APP nice -n 5 cargo build -q --locked -p "$APP") || exit 4
    mkdir -p "$WORK/folder-$n"
    strip -o "$WORK/folder-$n/$APP" "$TARGETS/$APP/debug/$APP"
done
if [[ $APP == markify ]]; then
    (cd "$KILN/apps/markify" && CARGO_TARGET_DIR=$TARGETS/markify nice -n 5 cargo build -q --locked -p markify-library --example made_up_library) || exit 4
fi
test_registry_make "$WORK/registry" "$APP" "${APP^}" || exit 4
say "built (${SECONDS} s)"

if ! xdpyinfo >/dev/null 2>&1; then
    Xvfb "$DISPLAY" -screen 0 2560x1600x24 -nolisten tcp -noreset >"$WORK/xvfb.log" 2>&1 </dev/null &
    XVFB=$!
    for _ in $(seq 50); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.1; done
fi

SANDBOX=$WORK/home
INSTALLED=$SANDBOX/.local/lib/$APP
UPDATES=$SANDBOX/.local/lib/.$APP-updates
DATA=$SANDBOX/.config/$APP
mkdir -p "$SANDBOX/.local/lib" "$DATA"
cp -R "$WORK/folder-1" "$INSTALLED"
ENVIRONMENT=(HOME="$SANDBOX" XDG_CONFIG_HOME="$SANDBOX/.config" XDG_DATA_HOME="$SANDBOX/.local/share" XDG_CACHE_HOME="$SANDBOX/.cache"
    XDG_SESSION_TYPE=x11 WAYLAND_DISPLAY= DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent GPUI_X11_SCALE_FACTOR=1
    VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json RUST_LOG=info)

case $APP in
    flint)
        STORE=$DATA/mail.db
        python3 -I "$KILN/apps/flint/crates/flint/dev/seed_demo.py" "$STORE" >/dev/null
        ENVIRONMENT+=(FLINT_DB="$STORE") ;;
    markify)
        STORE=$DATA/library.sqlite3
        "$TARGETS/markify/debug/examples/made_up_library" "$STORE"
        echo 0.42 >"$DATA/volume"
        echo '{"made up":true}' >"$DATA/credentials.json"
        ENVIRONMENT+=(MARKIFY_FIXTURE=1 MARKIFY_NO_SYNC=1 MARKIFY_HOUR=21) ;;
esac
DATA_VERSION=$("$INSTALLED/$APP" --build-info | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["data_version"])')

# Build 3 is the app itself, once a script has spoiled the data as a bad migration might. The
# sign-in it renews is to stay renewed.
cp -R "$WORK/folder-2" "$WORK/folder-3"
mv "$WORK/folder-3/$APP" "$WORK/folder-3/$APP-itself"
cat >"$WORK/folder-3/$APP" <<SCRIPT
#!/bin/sh
[ "\$1" = --build-info ] && exec echo '{"app":"$APP","build":3,"version":"0.1.0","data_version":$((DATA_VERSION + 1)),"oldest_data_version":0}'
head -c 8192 /dev/zero | tr '\0' Z >"$STORE"
rm -f "$STORE-wal" "$STORE-shm"
[ ! -e "$DATA/volume" ] || echo 1.0 >"$DATA/volume"
[ ! -e "$DATA/credentials.json" ] || echo renewed >"$DATA/credentials.json"
touch "$WORK/spoiled"
sleep 1
"\$(dirname "\$0")/$APP-itself"
echo "\$?" >"$WORK/exit-code-3"
ls -A "$DATA" >"$WORK/left-by-3"
head -c 4 "$STORE" >>"$WORK/left-by-3"
SCRIPT
chmod +x "$WORK/folder-3/$APP"

ok=1
check() { # check <what> <command…>
    local what=$1; shift
    if "$@"; then echo "ok   $what"; else echo "FAIL $what"; ok=0; fi
}
until_true() { # until_true <seconds> <command…>
    local tries=$(($1 * 10)); shift
    for _ in $(seq "$tries"); do "$@" 2>/dev/null && return; sleep 0.1; done
    say "gave up waiting: $*"
    return 1
}
running() { pgrep -f "^$INSTALLED/" >/dev/null; }
gone() { ! pgrep -f "^$WORK/home/.local/lib/" >/dev/null; }
is_ready() { python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1]))["ready"]; sys.exit(not r or r["build"]!=int(sys.argv[2]))' "$UPDATES/record.json" "$1"; }
# The app's window, once it is there and drawn
find_window() {
    WINDOW=$(xdotool search --onlyvisible --name "^${APP^}\$" 2>/dev/null | head -1)
    [[ -n $WINDOW ]]
}
picture() { sleep 0.7; import -silent -window "$WINDOW" "$PICTURES/$APP-$1.png"; }
click() { xdotool mousemove --window "$WINDOW" "$1" "$2"; sleep 0.2; xdotool click 1; sleep 0.3; }
click_pill() {
    local WIDTH
    eval "$(xdotool getwindowgeometry --shell "$WINDOW" | grep '^WIDTH=')"
    click $((WIDTH - 16 - 45)) 24
}
keys() { xdotool key --clearmodifiers "$@"; sleep 0.3; }
write() { xdotool type --delay 15 "$1"; sleep 0.3; }
is_build() { cmp -s "$INSTALLED/$APP" "$WORK/folder-$1/$APP"; }
log_says() { grep -q "$1" "$UPDATES/log"; }
# What is in the store, row by row
contents() { # contents [table…]: of all of them, or those
    python3 -I - "$STORE" "$@" <<'PY'
import sqlite3, sys
db = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
assert db.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
print(db.execute("PRAGMA user_version").fetchone()[0])
tables = sys.argv[2:] or [t for (t,) in db.execute("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE '%fts%' ORDER BY name")]
for table in tables:
    for row in db.execute(f"SELECT * FROM {table} ORDER BY 1"):
        print(table, row)
PY
}

say "build 1"
test_registry_release "$WORK/folder-2"
(cd "$SANDBOX" && exec env "${ENVIRONMENT[@]}" bwrap --dev-bind / / --unshare-net --die-with-parent "$INSTALLED/$APP" >"$WORK/app.log" 2>&1 </dev/null) &
until_true 20 find_window || exit 6
xdotool windowfocus "$WINDOW"
sleep 2
if [[ $APP == flint ]]; then
    # A reply in the open conversation, and a new message over it
    click 400 298; sleep 1
    keys r; write "This reply was never sent"; picture reply
    keys super+n; write "maria@example.com"; keys Tab
    write "Half a message"; keys Tab; write "It was being written"
fi
check "nothing shows before a build is ready" test ! -e "$UPDATES/standby"
picture before
until_true 40 is_ready 2 || exit 6
picture ready
contents >"$WORK/contents-1"
if [[ $APP == flint ]]; then
    keys Escape # The composer is over the pill
    picture put-away
fi
click_pill
until_true 30 is_build 2 || true
sleep 1
until_true 30 log_says "build 2 is installed" || true
find_window; xdotool windowfocus "$WINDOW"
check "a click moves to the newer build" is_build 2
check "which says that it is up" log_says "build 2 is installed"
picture after
contents >"$WORK/contents-2"
if [[ $APP == flint ]]; then
    drafts() { contents messages bodies | grep -c "$1" >/dev/null; }
    check "the message being written is a draft" drafts "It was being written"
    check "and the reply is" drafts "This reply was never sent"
    sends() { contents ops | grep "'send'"; }
    check "nothing waits to be sent" test -z "$(sends)"
else
    check "the library is as it was" cmp "$WORK/contents-1" "$WORK/contents-2"
fi

say "build 3, which spoils the data (${SECONDS} s)"
test_registry_release "$WORK/folder-3"
until_true 40 is_ready 3 || exit 6
contents >"$WORK/contents-before-3"
cp "$DATA/volume" "$WORK/volume" 2>/dev/null || true
click_pill
until_true 30 test -e "$WORK/spoiled" || true
until_true 30 log_says "ended before it was up" || true
until_true 30 running || true
sleep 0.5; until_true 20 find_window || true
picture failed
check "a build that can't open the data is tried" test -e "$WORK/spoiled"
check "it ends by itself" grep -qx 1 "$WORK/exit-code-3"
check "and leaves the data for the build before it" grep -q ZZZZ "$WORK/left-by-3"
check "which is back" is_build 2
sleep 2
contents >"$WORK/contents-after-3"
check "with the data as it was" cmp "$WORK/contents-before-3" "$WORK/contents-after-3"
if [[ $APP == markify ]]; then
    check "the volume too" cmp "$WORK/volume" "$DATA/volume"
    check "but the sign-in as it is now" grep -qx renewed "$DATA/credentials.json"
fi
check "nothing is left beside the data" test -z "$(find "$DATA" -maxdepth 1 | grep -iE '/[^/]*(unreadable|corrupt|broken)[^/]*$' || true)"
sleep 21
check "that build isn't offered again" bash -c '! python3 -I -c "import json,sys; sys.exit(not json.load(open(sys.argv[1]))[\"ready\"])" "$1"' - "$UPDATES/record.json"
picture later
pkill -TERM -f "^$INSTALLED/" || true
until_true 10 gone || true
cp "$UPDATES/log" "$PICTURES/$APP-updates.log"
cp "$WORK/app.log" "$PICTURES/$APP-app.log"
say "took ${SECONDS} s; pictures in $PICTURES"
[[ $ok == 1 ]]
