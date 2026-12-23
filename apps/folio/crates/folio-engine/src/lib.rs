//! Folio's PDF engine. pdfium is not thread-safe, so it runs in worker processes (copies of the
//! app's own binary started with [`worker::WORKER_FLAG`]); the app talks to them through
//! [`pool::Pool`]. Small messages go over a Unix socket ([`protocol`]); bitmaps come back through
//! shared memory ([`shm`]) in BGRA, which is what GPUI draws.

pub mod backend;
mod finish;
pub mod look;
pub mod markup;
pub mod pdfium;
mod pdfium_edit;
pub mod pool;
pub mod protocol;
pub mod secret;
mod seen;
pub mod shm;
pub mod text;
pub mod worker;

pub use pool::{Bitmap, Event, Pool, PoolConfig, Sink};
pub use protocol::{Dest, DocId, Link, LinkTarget, OpenError, OutlineItem, Region, ReqId, RenderSpec, ToWorker};
pub use secret::Password;

use std::path::{Path, PathBuf};

fn lib_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "libpdfium.dylib"
    } else {
        "libpdfium.so"
    }
}

/// Where libpdfium is: `FOLIO_PDFIUM`, then next to the binary (and in a macOS bundle's
/// Frameworks, or `../lib`), then the copy `script/fetch-pdfium` installs in the source tree
pub fn find_pdfium() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("FOLIO_PDFIUM").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let name = lib_name();
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        candidates.push(dir.join(name));
        candidates.push(dir.join("../Frameworks").join(name));
        candidates.push(dir.join("../lib").join(name));
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/pdfium/lib").join(name));
    candidates.into_iter().find(|p| p.is_file())
}
