//! Project commands behind cargo aliases (see .cargo/config.toml):
//!
//!   cargo app [options]   pull, build Flint.app (release), install, relaunch
//!                         (script/app --pull; script/app --help for options)

use std::path::Path;
use std::process::{exit, Command};

fn main() {
    let mut args = std::env::args().skip(1);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("workspace root");
    match args.next().as_deref() {
        Some("app") => {
            let status = Command::new(root.join("script/app"))
                .arg("--pull")
                .args(args)
                .current_dir(root)
                .status()
                .unwrap_or_else(|e| {
                    eprintln!("could not run script/app: {e}");
                    exit(1)
                });
            exit(status.code().unwrap_or(1));
        }
        other => {
            eprintln!("unknown task {other:?}; try: cargo app");
            exit(1);
        }
    }
}
