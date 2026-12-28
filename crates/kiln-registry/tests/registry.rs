//! A registry published into a folder, read from the folder and over HTTP,
//! and through the program.

use kiln_registry::testing::FolderServer;
use kiln_registry::{
    packed_folder, InstalledBuild, NewRelease, PackedFile, RegistryClient, RegistryError, RegistryFolder,
    RegistrySource, Release,
};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const TARGET: &str = "linux-x86_64";

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("app")).unwrap();
        fs::write(dir.path().join("app/program"), b"a program").unwrap();
        Fixture { dir }
    }

    fn registry(&self) -> PathBuf {
        self.dir.path().join("registry")
    }

    /// Build `build`, writing data version 5 and reading 3 to 5
    fn release(&self, build: u64) -> NewRelease {
        NewRelease {
            app: "notes".into(),
            app_name: Some("Notes".into()),
            build,
            version: format!("0.{build}"),
            data_version: 5,
            oldest_data_version: 3,
            folders: [(TARGET.to_string(), self.dir.path().join("app"))].into(),
            ..NewRelease::default()
        }
    }

    fn publish(&self, build: u64) -> Release {
        RegistryFolder::new(self.registry()).publish(&self.release(build)).unwrap()
    }

    fn client(&self) -> RegistryClient {
        RegistryClient::new(RegistrySource::Folder(self.registry()))
    }

    fn newer_than(&self, build: u64) -> Option<u64> {
        newer(&self.client(), installed(build)).unwrap()
    }
}

fn installed(build: u64) -> InstalledBuild<'static> {
    InstalledBuild { app: "notes", target: TARGET, build, data_version: Some(5) }
}

fn newer(client: &RegistryClient, installed: InstalledBuild) -> Result<Option<u64>, RegistryError> {
    client.newer_release(&installed).map(|release| release.map(|release| release.build))
}

#[test]
fn what_is_published_is_offered_from_a_folder_and_over_http() {
    let fixture = Fixture::new();
    let published = fixture.publish(7);
    let server = FolderServer::start(fixture.registry());
    let web = RegistryClient::new(RegistrySource::parse(&format!("{}/", server.url)));
    for client in [fixture.client(), web] {
        assert_eq!(client.apps().unwrap()[0].name, "Notes");
        let release = client.newer_release(&installed(6)).unwrap().unwrap();
        assert_eq!(release, published);
        let file = &release.files[TARGET];
        let mut packed = Vec::new();
        client.open_packed("notes", file).unwrap().read_to_end(&mut packed).unwrap();
        assert_eq!(packed.len() as u64, file.size);
        let out = tempfile::tempdir().unwrap();
        packed_folder::unpack(packed.as_slice(), &out.path().join("app")).unwrap();
        assert_eq!(fs::read(out.path().join("app/program")).unwrap(), b"a program");
    }
    // The hash is what `sha256sum` says
    let file = &published.files[TARGET];
    let output =
        std::process::Command::new("sha256sum").arg(fixture.registry().join("notes").join(&file.path)).output();
    if let Ok(output) = output {
        assert!(String::from_utf8(output.stdout).unwrap().starts_with(&file.sha256));
    }
}

#[test]
fn only_a_release_that_fits_is_offered() {
    let fixture = Fixture::new();
    fixture.publish(7);
    let client = fixture.client();
    let with = |change: fn(&mut InstalledBuild)| {
        let mut installed = installed(6);
        change(&mut installed);
        newer(&client, installed).unwrap()
    };
    assert_eq!(with(|_| ()), Some(7));
    assert_eq!(with(|i| i.build = 7), None, "the same build");
    assert_eq!(with(|i| i.build = 8), None, "an older build");
    assert_eq!(with(|i| i.target = "macos-aarch64"), None, "not packed for this machine");
    assert_eq!(with(|i| i.data_version = Some(3)), Some(7));
    assert_eq!(with(|i| i.data_version = Some(2)), None, "data too old");
    assert_eq!(with(|i| i.data_version = Some(6)), None, "data too new");
    assert_eq!(with(|i| i.data_version = None), Some(7));
}

#[test]
fn the_highest_build_not_withdrawn_is_offered() {
    let fixture = Fixture::new();
    let registry = RegistryFolder::new(fixture.registry());
    for build in [7, 9, 8] {
        fixture.publish(build);
    }
    assert_eq!(fixture.newer_than(1), Some(9), "published out of order");
    registry.withdraw("notes", 9).unwrap();
    assert_eq!((fixture.newer_than(1), fixture.newer_than(8)), (Some(8), None));
    fixture.publish(10);
    assert_eq!(fixture.newer_than(1), Some(10));
    for build in [7, 8, 10] {
        registry.withdraw("notes", build).unwrap();
    }
    assert_eq!(fixture.newer_than(1), None);
    assert!(matches!(registry.withdraw("notes", 11), Err(RegistryError::Missing(_))));
}

#[test]
fn publishing_refuses_what_makes_no_sense() {
    let fixture = Fixture::new();
    fixture.publish(7);
    let refused = |change: fn(&mut NewRelease)| {
        let mut new = fixture.release(8);
        change(&mut new);
        let err = RegistryFolder::new(fixture.registry()).publish(&new).unwrap_err();
        assert!(matches!(err, RegistryError::Refused(_)), "{err}");
    };
    refused(|new| new.build = 7);
    refused(|new| new.app = "../notes".into());
    refused(|new| (new.app, new.app_name) = ("other".into(), None));
    refused(|new| new.oldest_data_version = 6);
    refused(|new| new.folders.clear());
    refused(|new| new.folders = [("linux/x".to_string(), PathBuf::from("/"))].into());
    refused(|new| new.folders = [(TARGET.to_string(), PathBuf::from("/nowhere"))].into());
    assert_eq!(fixture.newer_than(1), Some(7), "nothing of them is offered");
}

#[test]
fn a_registry_that_is_down_or_makes_no_sense() {
    let fixture = Fixture::new();
    fixture.publish(7);
    let latest = fixture.registry().join("notes/latest.json");
    let release = fixture.registry().join("notes/releases/7.json");
    let whole = fs::read_to_string(&release).unwrap();

    // A newer format is no update; anything else is an error
    fs::write(&release, whole.replace("\"format\": 1", "\"format\": 2")).unwrap();
    assert_eq!(fixture.newer_than(1), None);
    fs::write(&release, whole.replace("\"build\": 7", "\"build\": 6")).unwrap();
    assert!(matches!(newer(&fixture.client(), installed(1)), Err(RegistryError::Malformed { .. })));
    fs::write(&release, &whole[..whole.len() / 2]).unwrap();
    assert!(matches!(newer(&fixture.client(), installed(1)), Err(RegistryError::Malformed { .. })));
    fs::write(&latest, r#"{"format": 2, "offers": []}"#).unwrap();
    assert_eq!(fixture.newer_than(1), None);
    fs::remove_file(&latest).unwrap();
    assert!(matches!(newer(&fixture.client(), installed(1)), Err(RegistryError::Missing(_))));

    let server = FolderServer::start(fixture.registry());
    let web = RegistryClient::new(RegistrySource::parse(&server.url));
    assert!(matches!(newer(&web, installed(1)), Err(RegistryError::Missing(_))));
    drop(server);
    assert!(matches!(newer(&web, installed(1)), Err(RegistryError::Network(_))));
}

#[test]
fn a_file_outside_the_apps_folder_is_not_read() {
    let fixture = Fixture::new();
    fixture.publish(7);
    fs::write(fixture.registry().join("secret"), b"s").unwrap();
    for path in ["../secret".to_string(), fixture.registry().join("secret").display().to_string()] {
        let file = PackedFile { path, sha256: String::new(), size: 1 };
        assert!(matches!(fixture.client().open_packed("notes", &file), Err(RegistryError::Malformed { .. })));
    }
}

/// The program, with these arguments: its answer, or what it complained of
fn program(registry: &Path, args: &[&str]) -> Result<serde_json::Value, String> {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_kiln-registry"))
        .args(&args[..1])
        .arg("--registry")
        .arg(registry)
        .args(&args[1..])
        .output()
        .unwrap();
    if output.status.success() {
        Ok(serde_json::from_slice(&output.stdout).unwrap())
    } else {
        Err(String::from_utf8(output.stderr).unwrap())
    }
}

#[test]
fn the_program_publishes_withdraws_and_answers() {
    let fixture = Fixture::new();
    let registry = fixture.registry();
    let folder = format!("{TARGET}={}", fixture.dir.path().join("app").display());
    let publish = |build: &str| {
        let release = ["publish", "--app", "notes", "--name", "Notes", "--build", build, "--version", "0.1"];
        let rest = ["--data-version", "2", "--note", "One", "--note", "Two", "--folder", &folder];
        program(&registry, &[&release[..], &rest[..]].concat())
    };
    assert_eq!(publish("3").unwrap()["notes"], serde_json::json!(["One", "Two"]));
    assert!(publish("3").unwrap_err().contains("already published"));
    assert_eq!(program(&registry, &["apps"]).unwrap()[0]["id"], "notes");
    let newer = ["newer", "--app", "notes", "--target", TARGET];
    assert_eq!(program(&registry, &newer).unwrap()["build"], 3);
    assert!(program(&registry, &[&newer[..], &["--build", "3"]].concat()).unwrap().is_null());
    assert!(program(&registry, &[&newer[..], &["--bild", "3"]].concat()).unwrap_err().contains("--bild"));
    program(&registry, &["withdraw", "--app", "notes", "--build", "3"]).unwrap();
    assert!(program(&registry, &newer).unwrap().is_null());
}
