# shellcheck shell=bash
# A registry of a check's own, in a folder and with a key of its own (sourced, not run). What it
# has is published as a real release is (docs/updates.md), from a throwaway git repository whose
# Nth commit is build N.
#
#   test_registry_make FOLDER APP NAME   make it, and export KILN_TEST_REGISTRY, which debug builds
#                                        of the apps ask in place of Kiln's
#   test_registry_release APP-FOLDER     release that installed folder of the app as the next
#                                        build; the first call makes build 2

test_registry_make() {
    TEST_REGISTRY=$1 TEST_REGISTRY_APP=$2
    local kiln target_dir public_key
    kiln=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
    target_dir=${KILN_TARGET:-$HOME/Dev/.kiln-target}/crates
    (cd "$kiln" && CARGO_TARGET_DIR=$target_dir nice -n 5 cargo build -q --locked -p kiln-registry) || return 1
    KILN_REGISTRY_PROGRAM=$target_dir/debug/kiln-registry
    mkdir -p "$TEST_REGISTRY"/{repository,published}
    public_key=$("$KILN_REGISTRY_PROGRAM" make-key-pair --private-key-file "$TEST_REGISTRY/key" |
        python3 -I -c 'import json,sys; print(json.load(sys.stdin)["public_key"])')
    TEST_REGISTRY_OPTIONS=(--registry "$TEST_REGISTRY/published" --public-key "$public_key")
    export KILN_TEST_REGISTRY="$TEST_REGISTRY/published $public_key"
    test_registry_git init -q
    cat >"$TEST_REGISTRY/repository/released-apps.json" <<JSON
{ "apps": [{ "id": "$2", "name": "$3" }], "targets": { "linux-$(uname -m)": { "runner": "" } }, "shared_paths": [] }
JSON
    test_registry_commit
}

test_registry_git() {
    git -C "$TEST_REGISTRY/repository" -c user.name=check -c user.email=check@example.invalid -c commit.gpgsign=false "$@"
}

test_registry_commit() {
    mkdir -p "$TEST_REGISTRY/repository/apps/$TEST_REGISTRY_APP"
    echo change >>"$TEST_REGISTRY/repository/apps/$TEST_REGISTRY_APP/changes"
    test_registry_git add -A && test_registry_git commit -qm "A change"
}

test_registry_release() {
    rm -rf "$TEST_REGISTRY/packed"
    mkdir "$TEST_REGISTRY/packed"
    test_registry_commit
    "$KILN_REGISTRY_PROGRAM" pack --folder "$1" --program "$TEST_REGISTRY_APP" --into "$TEST_REGISTRY/packed" >/dev/null &&
        "$KILN_REGISTRY_PROGRAM" publish --packed "$TEST_REGISTRY/packed" --into "$TEST_REGISTRY/published" \
            --private-key-file "$TEST_REGISTRY/key" --repository "$TEST_REGISTRY/repository" "${TEST_REGISTRY_OPTIONS[@]}" >/dev/null
}
