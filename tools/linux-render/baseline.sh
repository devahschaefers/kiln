#!/usr/bin/env bash
# Re-render the baseline screens for a Kiln worktree and compare them with the
# stored baseline. Exit 0 only when every screen is pixel-identical.
#
#   baseline.sh <worktree> [--app flint|markify] [--only <name>]
#   baseline.sh <worktree> --record [--app …]     render and store as the new baseline,
#                                                 and rewrite the sha256 column of the manifest
#
# Screens come from docs/baseline/screens.tsv in the Kiln checkout this script lives in
# (BASELINE_MANIFEST overrides): tab-separated app, name, steps, env ("-" for none),
# sha256 of the stored PNG. Stored PNGs: ~/.local/share/kiln-render/baseline/<app>/<name>.png.
# A run's PNGs and diff images go to ~/.local/share/kiln-render/runs/<stamp>/<app>/.
#
# Each app is built once (render.sh --build), its binary copied into the run dir, and
# every screen rendered from that copy, so a concurrent build can't swap it mid-run.
# Exit codes: 0 all identical, 1 some screen differs (or failed to render), 2 usage,
# 3 the stored baseline is missing or doesn't match the manifest's sha256, 4 build failed.
set -uo pipefail

SELF_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
HOME_DIR=${KILN_RENDER_HOME:-$HOME/.local/share/kiln-render}
TARGET_ROOT=${KILN_TARGET:-$HOME/Dev/.kiln-target}
# A path that isn't absolute (a bare or leading ~ that didn't expand, as from
# `env VAR=~/…` in zsh, or a relative one) is taken from $HOME (from Markify's 39c4b89)
from_home() { case $1 in /*) printf %s "$1" ;; '~') printf %s "$HOME" ;; *) printf %s "$HOME/${1#\~/}" ;; esac; }
HOME_DIR=$(from_home "$HOME_DIR") TARGET_ROOT=$(from_home "$TARGET_ROOT")
MANIFEST=${BASELINE_MANIFEST:-$SELF_DIR/../../docs/baseline/screens.tsv}
STORE="$HOME_DIR/baseline"
RENDER="$SELF_DIR/render.sh"
COMPARE="$SELF_DIR/compare.py"

usage() { sed -n '2,8p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2; exit 2; }
[[ $# -ge 1 ]] || usage
WT=$(cd "$1" 2>/dev/null && pwd) || { echo "baseline: no such worktree $1" >&2; exit 2; }
shift
RECORD=0 ONLY_APP="" ONLY=""
while [[ $# -gt 0 ]]; do
    case $1 in
        --record) RECORD=1 ;;
        --app) ONLY_APP=$2; shift ;;
        --only) ONLY=$2; shift ;;
        *) usage ;;
    esac
    shift
done
[[ -f $MANIFEST ]] || { echo "baseline: no manifest at $MANIFEST" >&2; exit 2; }

STAMP=$(date +%Y%m%d-%H%M%S)
RUN="$HOME_DIR/runs/$STAMP"
mkdir -p "$RUN"
echo "baseline: worktree $WT ($(git -C "$WT" rev-parse --short HEAD 2>/dev/null || echo '?')), run dir $RUN" >&2

# Read the manifest (skip the header and comments)
mapfile -t ROWS < <(grep -v '^#' "$MANIFEST" | tail -n +2 | grep -v '^\s*$')

declare -A NEWSUM
fail=0 total=0 apps_done=""
for app in flint markify; do
    [[ -n $ONLY_APP && $app != "$ONLY_APP" ]] && continue
    want=0
    for row in "${ROWS[@]}"; do
        IFS=$'\t' read -r a name _ _ _ <<<"$row"
        [[ $a == "$app" && ( -z $ONLY || $name == "$ONLY" ) ]] && want=1
    done
    ((want)) || continue

    t0=$SECONDS
    "$RENDER" --build "$app" "$WT" || { echo "baseline: $app build failed" >&2; exit 4; }
    mkdir -p "$RUN/$app"
    cp "$TARGET_ROOT/$app/debug/$app" "$RUN/$app/$app.bin"
    echo "baseline: $app built in $((SECONDS - t0))s" >&2
    apps_done+=" $app"

    for row in "${ROWS[@]}"; do
        IFS=$'\t' read -r a name steps envs sum <<<"$row"
        [[ $a == "$app" ]] || continue
        [[ -n $ONLY && $name != "$ONLY" ]] && continue
        total=$((total + 1))
        extra=()
        [[ $envs != - && -n $envs ]] && read -r -a extra <<<"$envs"
        out="$RUN/$app/$name.png"
        if ! RENDER_BIN="$RUN/$app/$app.bin" "$RENDER" "$app" "$WT" "$steps" "$out" "${extra[@]}" >/dev/null; then
            echo "FAILED   $app/$name (render.sh failed; see $HOME_DIR/logs/last-run.log)"
            fail=$((fail + 1))
            continue
        fi
        if ((RECORD)); then
            mkdir -p "$STORE/$app"
            cp "$out" "$STORE/$app/$name.png"
            NEWSUM["$app/$name"]=$(sha256sum "$out" | cut -d' ' -f1)
            echo "recorded $app/$name"
            continue
        fi
        base="$STORE/$app/$name.png"
        if [[ ! -f $base ]]; then
            echo "baseline: no stored baseline $base (record one from main: baseline.sh <main worktree> --record)" >&2
            exit 3
        fi
        if [[ $sum != - && $(sha256sum "$base" | cut -d' ' -f1) != "$sum" ]]; then
            echo "baseline: $base doesn't match the manifest's sha256; the stored baseline changed (re-record from main)" >&2
            exit 3
        fi
        mkdir -p "$RUN/$app/diff"
        res=$(python3 -I "$COMPARE" "$base" "$out" --diff "$RUN/$app/diff/$name.png"); rc=$?
        head -1 <<<"$res" | awk -v n="$app/$name" '{ $2 = n (substr($2, length($2)) == ":" ? ":" : ""); print }'
        ((rc == 0)) || fail=$((fail + 1))
    done
    rm -f "$RUN/$app/$app.bin"
done

if ((RECORD)); then
    tmp=$(mktemp "$HOME_DIR/tmp/manifest.XXXXXX")
    while IFS= read -r line; do
        if [[ $line == \#* || -z $line ]]; then echo "$line"; continue; fi
        IFS=$'\t' read -r a name steps envs sum <<<"$line"
        if [[ -n ${NEWSUM["$a/$name"]:-} ]]; then sum=${NEWSUM["$a/$name"]}; fi
        printf '%s\t%s\t%s\t%s\t%s\n' "$a" "$name" "$steps" "$envs" "$sum"
    done <"$MANIFEST" >"$tmp"
    mv "$tmp" "$MANIFEST"
    echo "baseline: recorded $((total - fail))/$total screens into $STORE and updated $MANIFEST"
    exit $((fail > 0))
fi
echo "baseline: $((total - fail))/$total identical ($RUN)"
exit $((fail > 0))
