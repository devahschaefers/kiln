//! A registry published into a folder, read from the folder and over HTTP.

use kiln_registry::testing::{FolderServer, TestRegistry};
use kiln_registry::{
    packed_folder, publish, InstalledBuild, NewRelease, PackedBuild, PackedFile, Registry, RegistryClient,
    RegistryError, Release, APPS_FILE,
};
use std::fs;
use std::io::Read;

const TARGET: &str = "linux-x86_64";

struct Fixture {
    dir: tempfile::TempDir,
    registry: TestRegistry,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("app")).unwrap();
        fs::write(dir.path().join("app/program"), b"a program").unwrap();
        let registry = TestRegistry::new(dir.path().join("registry"));
        Fixture { dir, registry }
    }

    fn publish(&self, build: u64) -> Release {
        self.registry.publish("Notes", &notes(build), &["Nicer"], &self.dir.path().join("app"))
    }

    fn client(&self) -> RegistryClient {
        RegistryClient::new(self.registry.registry())
    }

    fn apps_file(&self) -> std::path::PathBuf {
        self.registry.folder.join(APPS_FILE)
    }
}

/// Build `build`, writing data version 5 and reading 3 to 5
fn notes(build: u64) -> PackedBuild {
    PackedBuild {
        app: "notes".into(),
        build,
        version: format!("0.{build}"),
        data_version: 5,
        oldest_data_version: 3,
        target: TARGET.into(),
        compression: Default::default(),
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
    let server = FolderServer::start(&fixture.registry.folder);
    let web = RegistryClient::new(fixture.registry.at(format!("{}/", server.url)));
    for client in [fixture.client(), web] {
        assert_eq!(client.apps().unwrap().unwrap()[0].name, "Notes");
        let release = client.newer_release(&installed(6)).unwrap().unwrap();
        assert_eq!(release, published);
        let file = &release.files[TARGET];
        assert_eq!(file.url, "notes-7-linux-x86_64.tar.zst");
        let mut packed = Vec::new();
        client.open_packed(file).unwrap().read_to_end(&mut packed).unwrap();
        assert_eq!(packed.len() as u64, file.size);
        let out = tempfile::tempdir().unwrap();
        packed_folder::unpack(packed.as_slice(), &out.path().join("app")).unwrap();
        assert_eq!(fs::read(out.path().join("app/program")).unwrap(), b"a program");
    }
    // The hash is what `shasum` says
    let file = &published.files[TARGET];
    let output = std::process::Command::new("shasum")
        .args(["-a", "256"])
        .arg(fixture.registry.folder.join(&file.url))
        .output()
        .unwrap();
    assert!(String::from_utf8(output.stdout).unwrap().starts_with(&file.sha256));
}

/// As on GitHub: `apps.json` at one address, the packed files at another
#[test]
fn packed_files_can_be_anywhere_on_the_web() {
    let fixture = Fixture::new();
    let elsewhere = fixture.dir.path().join("elsewhere");
    let server = FolderServer::start(&elsewhere);
    notes(7).pack_folder(&fixture.dir.path().join("app"), &elsewhere).unwrap();
    let new = NewRelease { app_name: "Notes".into(), commit: "0123456".into(), notes: vec![], builds: vec![notes(7)] };
    let address = format!("{}/deeper", server.url);
    fs::create_dir(elsewhere.join("deeper")).unwrap();
    fs::rename(elsewhere.join(notes(7).file_name()), elsewhere.join("deeper").join(notes(7).file_name())).unwrap();
    let packed = elsewhere.join("deeper");
    let key = &fixture.registry.private_key;
    publish(&fixture.registry.folder, &address, vec![], &[new], &packed, key).unwrap();
    fs::remove_file(fixture.registry.folder.join(notes(7).file_name())).unwrap();

    let release = fixture.client().newer_release(&installed(6)).unwrap().unwrap();
    let file = &release.files[TARGET];
    assert_eq!(file.url, format!("{address}/notes-7-linux-x86_64.tar.zst"));
    let mut packed = Vec::new();
    fixture.client().open_packed(file).unwrap().read_to_end(&mut packed).unwrap();
    assert_eq!(packed.len() as u64, file.size);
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
    assert_eq!(with(|i| i.app = "other"), None, "an app that isn't there");
    assert_eq!(with(|i| i.target = "macos-aarch64"), None, "not packed for this machine");
    assert_eq!(with(|i| i.data_version = Some(3)), Some(7));
    assert_eq!(with(|i| i.data_version = Some(2)), None, "data too old");
    assert_eq!(with(|i| i.data_version = Some(6)), None, "data too new");
    assert_eq!(with(|i| i.data_version = None), Some(7));
}

#[test]
fn only_the_newest_release_is_there_and_the_other_apps_stay() {
    let fixture = Fixture::new();
    fixture.publish(7);
    let app = fixture.dir.path().join("app");
    let other = PackedBuild { app: "other".into(), ..notes(3) };
    fixture.registry.publish("Other", &other, &[], &app);
    fixture.publish(9);
    let apps = fixture.client().apps().unwrap().unwrap();
    let builds: Vec<_> = apps.iter().map(|app| (app.id.as_str(), app.release.build)).collect();
    assert_eq!(builds, [("notes", 9), ("other", 3)]);
}

#[test]
fn publishing_refuses_what_makes_no_sense() {
    let fixture = Fixture::new();
    fixture.publish(7);
    let folder = &fixture.registry.folder;
    let app = fixture.dir.path().join("app");
    let apps = fixture.client().apps().unwrap().unwrap();
    let refused = |builds: Vec<PackedBuild>| {
        let new = NewRelease { app_name: "Notes".into(), commit: "0123456".into(), notes: vec![], builds };
        let result = publish(folder, "", apps.clone(), &[new], folder, &fixture.registry.private_key);
        assert!(matches!(result, Err(RegistryError::Refused(_))), "{result:?}");
    };
    refused(vec![]);
    refused(vec![notes(7)]);
    refused(vec![notes(6)]);
    refused(vec![notes(8), notes(8)]);
    refused(vec![notes(8), PackedBuild { target: "macos-aarch64".into(), ..notes(9) }]);
    let packed = |change: fn(&mut PackedBuild)| {
        let mut build = notes(8);
        change(&mut build);
        build.pack_folder(&app, folder)
    };
    assert!(matches!(packed(|build| build.app = "../notes".into()), Err(RegistryError::Refused(_))));
    assert!(matches!(packed(|build| build.target = "linux/x".into()), Err(RegistryError::Refused(_))));
    assert!(matches!(packed(|build| build.oldest_data_version = 6), Err(RegistryError::Refused(_))));
    assert!(notes(8).pack_folder(&fixture.dir.path().join("nowhere"), folder).is_err());
    assert_eq!(newer(&fixture.client(), installed(1)).unwrap(), Some(7), "nothing of them is offered");
}

#[test]
fn a_registry_that_is_down_altered_or_makes_no_sense() {
    let fixture = Fixture::new();
    fixture.publish(7);
    let whole = fs::read_to_string(fixture.apps_file()).unwrap();
    let with = |json: &str| {
        fs::write(fixture.apps_file(), json).unwrap();
        newer(&fixture.client(), installed(1))
    };
    assert_eq!(with(&whole).unwrap(), Some(7));
    for (from, to) in [("\"build\": 7", "\"build\": 8"), ("notes-7-", "notes-6-"), ("Nicer", "nicer")] {
        assert!(whole.contains(from), "{from} in {whole}");
        assert!(matches!(with(&whole.replace(from, to)), Err(RegistryError::NotSignedByRegistry { .. })), "{to}");
    }
    assert!(matches!(with("<html>Sign in to the Wi-Fi</html>"), Err(RegistryError::Malformed { .. })));
    assert!(matches!(with(&whole[..whole.len() / 2]), Err(RegistryError::Malformed { .. })));
    // Signed by another registry
    let other = Fixture::new();
    other.publish(9);
    let others = fs::read_to_string(other.apps_file()).unwrap();
    assert!(matches!(with(&others), Err(RegistryError::NotSignedByRegistry { .. })));
    with(&whole).unwrap();
    // No key was put in place yet
    let placeholder = Registry::new(fixture.registry.folder.display().to_string(), "PLACEHOLDER");
    let err = newer(&RegistryClient::new(placeholder), installed(1)).unwrap_err();
    assert!(err.to_string().contains("\"PLACEHOLDER\" is not a registry's public key"), "{err}");

    fs::remove_file(fixture.apps_file()).unwrap();
    assert!(matches!(newer(&fixture.client(), installed(1)), Err(RegistryError::Missing(_))));
    let server = FolderServer::start(&fixture.registry.folder);
    let web = RegistryClient::new(fixture.registry.at(&server.url));
    assert!(matches!(newer(&web, installed(1)), Err(RegistryError::Missing(_))));
    drop(server);
    assert!(matches!(newer(&web, installed(1)), Err(RegistryError::Network(_))));
}

#[test]
fn a_file_outside_the_registry_is_not_read() {
    let fixture = Fixture::new();
    fixture.publish(7);
    let secret = fixture.dir.path().join("secret");
    fs::write(&secret, b"s").unwrap();
    for url in ["../secret".to_string(), secret.display().to_string(), format!("file://{}", secret.display())] {
        let file = PackedFile { url: url.clone(), sha256: String::new(), size: 1 };
        let err = fixture.client().open_packed(&file).err().unwrap();
        assert!(matches!(err, RegistryError::Malformed { .. } | RegistryError::Missing(_)), "{url}: {err}");
    }
}
