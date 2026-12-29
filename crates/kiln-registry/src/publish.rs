//! Packing builds, and publishing them.

use crate::packed_folder::{pack, Compression};
use crate::release::{is_plain_name, APPS_FILE, APPS_SIGNATURE_FILE};
use crate::signed::sign;
use crate::ssh_signature;
use crate::{App, PackedFile, PrivateKey, RegistryError, Release};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::process::Command;

/// A build of an app packed for one target: `<app>-<build>-<target>.tar.zst`
/// (or `.tar`),
/// with this beside it in `<app>-<build>-<target>.json`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackedBuild {
    // What the app's program says of itself (`kiln_core::build_info`)
    pub app: String,
    pub build: u64,
    pub version: String,
    pub data_version: u32,
    pub oldest_data_version: u32,
    /// What it runs on ([`crate::this_target`])
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub compression: Compression,
}

impl PackedBuild {
    /// Pack an app's `folder` into the folder `into`. What there is to know of
    /// the build, `program` (a path within `folder`) says itself, so this only
    /// works for a program that starts on this machine.
    pub fn pack(
        folder: &Path,
        program: &Path,
        target: &str,
        compression: Compression,
        into: &Path,
    ) -> Result<PackedBuild, RegistryError> {
        let program = folder.join(program);
        let output = Command::new(&program).arg(kiln_core::build_info::ARGUMENT).output()?;
        if !output.status.success() {
            return Err(refused(format!("{} did not start: {}", program.display(), output.status)));
        }
        let mut packed: PackedBuild = serde_json::from_slice(&output.stdout).map_err(|err| {
            let said = String::from_utf8_lossy(&output.stdout).trim().to_string();
            refused(format!("{} can't be released, it says it is {said:?}: {err}", program.display()))
        })?;
        packed.target = target.into();
        packed.compression = compression;
        packed.pack_folder(folder, into)?;
        Ok(packed)
    }

    /// Pack `folder`, which holds this build, into the folder `into`
    pub fn pack_folder(&self, folder: &Path, into: &Path) -> Result<(), RegistryError> {
        for name in [&self.app, &self.target] {
            if !is_plain_name(name) {
                return Err(refused(format!("{name:?} can't name a file: use a-z, 0-9, - and _")));
            }
        }
        if self.oldest_data_version > self.data_version {
            return Err(refused("the oldest data version is above the data version".into()));
        }
        fs::create_dir_all(into)?;
        let file = File::create(into.join(self.file_name()))?;
        pack(folder, self.compression, &file)?;
        file.sync_all()?;
        let about = serde_json::to_vec_pretty(self).expect("a packed build is plain JSON");
        Ok(kiln_core::fs::write_atomic(&into.join(self.name()).with_extension("json"), &about)?)
    }

    /// Every build packed into `folder`
    pub fn all_in(folder: &Path) -> Result<Vec<PackedBuild>, RegistryError> {
        let mut builds = Vec::new();
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            if path.extension().is_some_and(|extension| extension == "json") {
                let build = serde_json::from_slice(&fs::read(&path)?);
                builds.push(build.map_err(|err| RegistryError::Malformed {
                    file: path.display().to_string(),
                    reason: err.to_string(),
                })?);
            }
        }
        Ok(builds)
    }

    /// Of the packed file
    pub fn file_name(&self) -> String {
        let extension = match self.compression {
            Compression::Zstd => "tar.zst",
            Compression::None => "tar",
        };
        format!("{}.{extension}", self.name())
    }

    fn name(&self) -> String {
        format!("{}-{}-{}", self.app, self.build, self.target)
    }
}

/// What to publish for one app
#[derive(Clone, Debug)]
pub struct NewRelease {
    /// What people call the app
    pub app_name: String,
    pub commit: String,
    /// What's new, a line each
    pub notes: Vec<String>,
    /// One build, packed for each target
    pub builds: Vec<PackedBuild>,
}

/// Write into `folder` what a registry with these releases consists of: the
/// packed files, found in `packed`, and then the signed `apps.json`, with
/// `apps.json.sig` for who has only `ssh-keygen` to check it with. Of `apps`,
/// what the registry had so far, those without a new release stay as they are.
/// The packed files will be served from `files_address`; when that is empty,
/// from beside `apps.json`. Answers with the apps now in the registry.
pub fn publish(
    folder: &Path,
    files_address: &str,
    mut apps: Vec<App>,
    releases: &[NewRelease],
    packed: &Path,
    key: &PrivateKey,
) -> Result<Vec<App>, RegistryError> {
    fs::create_dir_all(folder)?;
    for new in releases {
        let app = one_build(&new.builds)?;
        let earlier = apps.iter().position(|known| known.id == app.app);
        if let Some(earlier) = earlier.map(|index| &apps[index].release).filter(|earlier| earlier.build >= app.build) {
            let (id, build, earlier) = (&app.app, app.build, earlier.build);
            return Err(refused(format!("build {build} of {id} would be offered to nobody: {earlier} is published")));
        }
        let mut files = BTreeMap::new();
        for build in &new.builds {
            let name = build.file_name();
            let (from, to) = (packed.join(&name), folder.join(&name));
            if from != to {
                fs::copy(&from, &to)?;
            }
            let (sha256, size) = hash_and_size(&to)?;
            let url = if files_address.is_empty() { name } else { format!("{files_address}/{name}") };
            files.insert(build.target.clone(), PackedFile { url, sha256, size });
        }
        let release = Release {
            build: app.build,
            version: app.version.clone(),
            commit: new.commit.clone(),
            published_at: utc_date_time(kiln_core::time::now_secs()),
            notes: new.notes.clone(),
            data_version: app.data_version,
            oldest_data_version: app.oldest_data_version,
            files,
        };
        let app = App { id: app.app.clone(), name: new.app_name.clone(), release };
        match earlier {
            Some(index) => apps[index] = app,
            None => apps.push(app),
        }
    }
    let apps_file = sign(apps.clone(), key);
    kiln_core::fs::write_atomic(&folder.join(APPS_SIGNATURE_FILE), ssh_signature::sign(&apps_file, key).as_bytes())?;
    kiln_core::fs::write_atomic(&folder.join(APPS_FILE), &apps_file)?;
    Ok(apps)
}

/// The first of these, once it is sure that they are one build of one app, each
/// for another target
fn one_build(builds: &[PackedBuild]) -> Result<&PackedBuild, RegistryError> {
    let first = builds.first().ok_or_else(|| refused("a release needs a packed build".into()))?;
    let mut targets = BTreeSet::new();
    for build in builds {
        if !targets.insert(&build.target) {
            return Err(refused(format!("{} is packed twice for {}", build.app, build.target)));
        }
        if (PackedBuild { target: first.target.clone(), ..build.clone() }) != *first {
            return Err(refused(format!("{} and {} are not the same build", first.name(), build.name())));
        }
    }
    Ok(first)
}

fn hash_and_size(file: &Path) -> io::Result<(String, u64)> {
    let mut hash = Sha256::new();
    let size = io::copy(&mut File::open(file)?, &mut hash)?;
    Ok((format!("{:x}", hash.finalize()), size))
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
