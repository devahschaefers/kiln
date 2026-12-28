//! A registry for tests (feature `testing`).

use crate::{publish, App, NewRelease, PackedBuild, PrivateKey, Registry, RegistryClient, Release, APPS_FILE};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A registry in a folder, with a key of its own
pub struct TestRegistry {
    pub folder: PathBuf,
    pub private_key: PrivateKey,
}

impl TestRegistry {
    /// `folder` is created with the first release
    pub fn new(folder: impl Into<PathBuf>) -> TestRegistry {
        let private_key = PrivateKey::generate().and_then(|key| PrivateKey::parse(&key)).expect("a new key");
        TestRegistry { folder: folder.into(), private_key }
    }

    /// It, read from its folder
    pub fn registry(&self) -> Registry {
        self.at(self.folder.display().to_string())
    }

    /// It, read from this address
    pub fn at(&self, address: impl Into<String>) -> Registry {
        Registry::new(address, self.private_key.public_key())
    }

    /// Publish `app_folder` as this build
    pub fn publish(&self, app_name: &str, build: &PackedBuild, notes: &[&str], app_folder: &Path) -> Release {
        build.pack_folder(app_folder, &self.folder).expect("a folder that can be packed");
        let new = NewRelease {
            app_name: app_name.into(),
            commit: "0123456".into(),
            notes: notes.iter().map(|note| note.to_string()).collect(),
            builds: vec![build.clone()],
        };
        self.release(&[new]).into_iter().find(|app| app.id == build.app).expect("just published").release
    }

    /// Publish these, packed into the registry's folder: every app there is then
    pub fn release(&self, new: &[NewRelease]) -> Vec<App> {
        let there = self.folder.join(APPS_FILE).exists();
        let apps = there.then(|| RegistryClient::new(self.registry()).apps().expect("its own apps"));
        let apps = apps.flatten().unwrap_or_default();
        publish(&self.folder, "", apps, new, &self.folder, &self.private_key).expect("a good release")
    }
}

/// Serves a folder's files on this machine until dropped
pub struct FolderServer {
    /// `http://127.0.0.1:<port>`
    pub url: String,
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FolderServer {
    pub fn start(folder: impl Into<PathBuf>) -> FolderServer {
        let folder = folder.into();
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let address = listener.local_addr().expect("a bound address");
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            for connection in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                // A client that hangs up early is its own business
                let _ = connection.and_then(|connection| answer(connection, &folder));
            }
        });
        FolderServer { url: format!("http://{address}"), address, stop, thread: Some(thread) }
    }
}

impl Drop for FolderServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes `incoming`
        let _ = TcpStream::connect(self.address);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn answer(mut connection: TcpStream, folder: &Path) -> std::io::Result<()> {
    let mut lines = BufReader::new(connection.try_clone()?).lines();
    let request = lines.next().transpose()?.unwrap_or_default();
    while lines.next().transpose()?.is_some_and(|line| !line.is_empty()) {}
    let path = Path::new(request.split(' ').nth(1).unwrap_or_default().trim_start_matches('/')).to_path_buf();
    let inside = path.components().all(|part| matches!(part, Component::Normal(_)));
    let (status, body) = match std::fs::read(folder.join(&path)) {
        Ok(body) if inside => ("200 OK", body),
        _ => ("404 Not Found", Vec::new()),
    };
    write!(connection, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
    connection.write_all(&body)
}
