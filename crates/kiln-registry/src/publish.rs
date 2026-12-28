//! Publishing releases into a registry folder, and withdrawing them.

use crate::packed_folder::pack;
use crate::release::{from_json, is_plain_name, to_json, AppsFile, LatestFile, APPS_FILE, FORMAT, LATEST_FILE};
use crate::{App, PackedFile, RegistryError, Release};
use kiln_core::single::{InstanceLock, LockError};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A registry on this machine, to publish into
pub struct RegistryFolder {
    folder: PathBuf,
}

/// What to publish. The packed files, their hashes and the time are worked out.
#[derive(Clone, Debug, Default)]
pub struct NewRelease {
    pub app: String,
    /// What people call the app. Needed for its first release; later it
    /// renames the app.
    pub app_name: Option<String>,
    /// A build number this app hasn't used
    pub build: u64,
    pub version: String,
    pub commit: String,
    pub notes: Vec<String>,
    pub data_version: u32,
    pub oldest_data_version: u32,
    /// The installed folder to pack for each target
    pub folders: BTreeMap<String, PathBuf>,
}

impl RegistryFolder {
    /// `folder` is created with the first release
    pub fn new(folder: impl Into<PathBuf>) -> RegistryFolder {
        RegistryFolder { folder: folder.into() }
    }

    /// Pack the folders and make this the release to offer, unless a higher
    /// build is there. The files go first, then the release, then
    /// `latest.json`, so a reader never sees a release without its files.
    pub fn publish(&self, new: &NewRelease) -> Result<Release, RegistryError> {
        check(new)?;
        fs::create_dir_all(&self.folder)?;
        let _lock = self.lock()?;
        let app_folder = self.folder.join(&new.app);
        let release_file = app_folder.join(format!("releases/{}.json", new.build));
        if release_file.exists() {
            return Err(refused(format!("build {} of {} is already published", new.build, new.app)));
        }
        let mut apps: AppsFile = self.read_or_default(Path::new(APPS_FILE))?;
        let known = apps.apps.iter_mut().find(|app| app.id == new.app);
        match (known, &new.app_name) {
            (Some(app), Some(name)) => app.name = name.clone(),
            (Some(_), None) => {}
            (None, Some(name)) => apps.apps.push(App { id: new.app.clone(), name: name.clone() }),
            (None, None) => return Err(refused(format!("{} is new to the registry: it needs a name", new.app))),
        }

        let mut files = BTreeMap::new();
        for (target, folder) in &new.folders {
            let path = format!("files/{}/{target}.tar.zst", new.build);
            let (sha256, size) = pack_to(folder, &app_folder.join(&path))?;
            files.insert(target.clone(), PackedFile { path, sha256, size });
        }
        let release = Release {
            app: new.app.clone(),
            build: new.build,
            version: new.version.clone(),
            commit: new.commit.clone(),
            published_at: utc_date_time(kiln_core::time::now_secs()),
            notes: new.notes.clone(),
            data_version: new.data_version,
            oldest_data_version: new.oldest_data_version,
            files,
        };
        kiln_core::fs::write_atomic(&release_file, &to_json(&release))?;
        kiln_core::fs::write_atomic(&self.folder.join(APPS_FILE), &to_json(&apps))?;
        self.write_latest(&new.app, None)?;
        Ok(release)
    }

    /// Stop offering a build. The highest one not withdrawn is offered
    /// instead, to those on an older one: nobody is moved back.
    pub fn withdraw(&self, app: &str, build: u64) -> Result<(), RegistryError> {
        if !is_plain_name(app) || !self.folder.join(format!("{app}/releases/{build}.json")).exists() {
            return Err(RegistryError::Missing(format!("build {build} of {app}")));
        }
        let _lock = self.lock()?;
        self.write_latest(app, Some(build))
    }

    /// Work `latest.json` out from the releases there are
    fn write_latest(&self, app: &str, also_withdraw: Option<u64>) -> Result<(), RegistryError> {
        let path = Path::new(app).join(LATEST_FILE);
        let mut latest: LatestFile = self.read_or_default(&path)?;
        latest.withdrawn.extend(also_withdraw);
        latest.withdrawn.sort_unstable();
        latest.withdrawn.dedup();
        latest.build = None;
        for entry in fs::read_dir(self.folder.join(app).join("releases"))? {
            let name = entry?.file_name();
            let build = name.to_str().and_then(|name| name.strip_suffix(".json")).and_then(|build| build.parse().ok());
            latest.build = latest.build.max(build.filter(|build| !latest.withdrawn.contains(build)));
        }
        Ok(kiln_core::fs::write_atomic(&self.folder.join(path), &to_json(&latest))?)
    }

    fn read_or_default<T: DeserializeOwned + Default>(&self, path: &Path) -> Result<T, RegistryError> {
        let json = match fs::read(self.folder.join(path)) {
            Ok(json) => json,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
            Err(err) => return Err(err.into()),
        };
        let file = path.display().to_string();
        from_json(&file, &json)?.ok_or_else(|| {
            refused(format!("{file} is in a newer format than {FORMAT}: publish with a newer kiln-registry"))
        })
    }

    /// One publisher at a time: two would each write `latest.json` without
    /// the other's release
    fn lock(&self) -> Result<InstanceLock, RegistryError> {
        let give_up = Instant::now() + Duration::from_secs(60);
        loop {
            match InstanceLock::acquire(&self.folder.join(".publishing.lock")) {
                Ok(lock) => return Ok(lock),
                Err(LockError::Held) if Instant::now() < give_up => std::thread::sleep(Duration::from_millis(50)),
                Err(LockError::Held) => return Err(refused("another release is being published".into())),
                Err(LockError::Create { err, .. } | LockError::Lock(err)) => return Err(err.into()),
            }
        }
    }
}

fn check(new: &NewRelease) -> Result<(), RegistryError> {
    if !is_plain_name(&new.app) {
        return Err(refused(format!("{:?} can't be an app id: use a-z, 0-9, - and _", new.app)));
    }
    if new.oldest_data_version > new.data_version {
        return Err(refused("the oldest data version is above the data version".into()));
    }
    if new.folders.is_empty() {
        return Err(refused("a release needs a folder to pack".into()));
    }
    for (target, folder) in &new.folders {
        if !is_plain_name(target) {
            return Err(refused(format!("{target:?} can't be a target: they look like macos-aarch64")));
        }
        if !folder.is_dir() {
            return Err(refused(format!("{} is not a folder", folder.display())));
        }
    }
    Ok(())
}

/// Pack `folder` into the file `path`: its SHA-256 and size
fn pack_to(folder: &Path, path: &Path) -> io::Result<(String, u64)> {
    fs::create_dir_all(path.parent().expect("a packed file has a folder"))?;
    let unfinished = path.with_extension("unfinished");
    let mut out = HashingWriter { file: File::create(&unfinished)?, hash: Sha256::new(), size: 0 };
    let packed = pack(folder, &mut out).and_then(|()| out.file.sync_all());
    if let Err(err) = packed.and_then(|()| fs::rename(&unfinished, path)) {
        let _ = fs::remove_file(&unfinished);
        return Err(err);
    }
    Ok((format!("{:x}", out.hash.finalize()), out.size))
}

struct HashingWriter {
    file: File,
    hash: Sha256,
    size: u64,
}

impl Write for HashingWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.file.write(bytes)?;
        self.hash.update(&bytes[..written]);
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn refused(reason: String) -> RegistryError {
    RegistryError::Refused(reason)
}

/// Seconds since the Unix epoch as `2026-12-28T04:00:00Z`
fn utc_date_time(secs: u64) -> String {
    let (hour, minute, second) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    // Days to a date, counting in 400-year eras of years that start in March
    // (Howard Hinnant's civil_from_days)
    let days = secs / 86_400 + 719_468;
    let (era, day_of_era) = (days / 146_097, days % 146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 { month_from_march + 3 } else { month_from_march - 9 };
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::utc_date_time;

    #[test]
    fn dates() {
        // As `date -u -d @<secs> +%FT%TZ` has them
        for (secs, date) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_399, "2000-02-28T23:59:59Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_798_430_400, "2026-12-28T04:00:00Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
        ] {
            assert_eq!(utc_date_time(secs), date);
        }
    }
}
