#!/usr/bin/env bash
# Build, test and clippy both app workspaces of a Kiln worktree, one cargo at a time,
# the way docs/baseline/README.md was measured. Prints one summary line per step.
#
#   tools/cargo-checks.sh <worktree> [flint|markify ...]
#
# Uses CARGO_BUILD_JOBS=3 and nice -n 5 (lemonstuff is shared), target dirs
# ~/Dev/.kiln-target/<app> (KILN_TARGET overrides), logs in
# ~/.local/share/kiln-render/logs/cargo-<stamp>/. Exit 1 if any step failed.
set -u
[[ $# -ge 1 ]] || { sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2; }
WT=$(cd "$1" && pwd) || exit 2
shift
APPS=("$@")
[[ ${#APPS[@]} -gt 0 ]] || APPS=(flint markify)
LOG=$HOME/.local/share/kiln-render/logs/cargo-$(date +%Y%m%d-%H%M%S)
mkdir -p "$LOG"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-3} CARGO_INCREMENTAL=${CARGO_INCREMENTAL:-0} CARGO_PROFILE_DEV_DEBUG=${CARGO_PROFILE_DEV_DEBUG:-line-tables-only} TMPDIR=$HOME/.local/share/kiln-render/tmp
mkdir -p "$TMPDIR"
fail=0
step() { # app name cmd...
    local app=$1 name=$2 t0=$SECONDS rc extra=""
    shift 2
    (cd "$WT/apps/$app" && CARGO_TARGET_DIR=${KILN_TARGET:-$HOME/Dev/.kiln-target}/$app nice -n 5 "$@") >"$LOG/$app-$name.log" 2>&1
    rc=$?
    case $name in
        test) extra=$(grep -E '^test result' "$LOG/$app-$name.log" | awk '{p+=$4; f+=$6; i+=$8} END {printf "passed=%d failed=%d ignored=%d", p, f, i}') ;;
        *) extra="warnings=$(grep -E '^warning: ' "$LOG/$app-$name.log" | grep -vcE 'generated [0-9]+ warnings?')" ;;
    esac
    printf '%-8s %-7s rc=%d %4ds %s\n' "$app" "$name" "$rc" $((SECONDS - t0)) "$extra"
    ((rc == 0)) || fail=1
}
for app in "${APPS[@]}"; do
    step "$app" build cargo build -p "$app" --features screenshots
    step "$app" test cargo test --workspace
    step "$app" clippy cargo clippy --workspace --all-targets
done
echo "logs: $LOG"
exit $fail
