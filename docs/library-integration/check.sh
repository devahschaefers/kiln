#!/bin/sh
# Compile and test live_source.rs and app_side.rs against the real
# markify-core and markify-library, without adding a dependency between
# them: a throwaway crate under target/ includes both files by path.
# Offline: the tests use fakes; nothing connects to Spotify.
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
dir="$root/target/adapter-check"
mkdir -p "$dir/src"
cat > "$dir/Cargo.toml" <<'TOML'
[package]
name = "adapter-check"
version = "0.0.0"
edition = "2021"
publish = false

[workspace]

[dependencies]
markify-core = { path = "../../crates/markify-core" }
markify-library = { path = "../../crates/markify-library" }
anyhow = "1"
log = "0.4"

[dev-dependencies]
markify-library = { path = "../../crates/markify-library", features = ["fake"] }
tempfile = "3"
TOML
cat > "$dir/src/lib.rs" <<'RS'
#[path = "../../../docs/library-integration/live_source.rs"]
pub mod live_source;
#[path = "../../../docs/library-integration/app_side.rs"]
pub mod app_side;
RS
cp "$root/Cargo.lock" "$dir/Cargo.lock"
cd "$dir"
CARGO_TARGET_DIR="$root/target" cargo clippy --all-targets -- -D warnings
CARGO_TARGET_DIR="$root/target" cargo test
