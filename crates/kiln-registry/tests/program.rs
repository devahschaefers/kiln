//! The `kiln-registry` program on a git repository with two apps: which it
//! finds to have changed, and what it publishes of them.

use kiln_registry::{this_target, APPS_FILE};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// `notes` and `maps`, each a script, and the registry they are released into
struct Fixture {
    dir: tempfile::TempDir,
    public_key: String,
}

impl Fixture {
    fn new() -> Fixture {
        let mut fixture = Fixture { dir: tempfile::tempdir().unwrap(), public_key: String::new() };
        let made = fixture.run(&["make-key-pair", "--private-key-file", &fixture.text("key")]).unwrap();
        fixture.public_key = made["public_key"].as_str().unwrap().into();
        fs::create_dir(fixture.path("repository")).unwrap();
        fixture.git(&["init", "--quiet", "--initial-branch=main"]);
        let released_apps = json!({
            "apps": [{ "id": "notes", "name": "Notes" }, { "id": "maps", "name": "Maps" }],
            "targets": { this_target(): { "runner": "some-runner" } },
            "shared_paths": ["crates", "script/sign"],
        });
        fixture.commit("released-apps.json", &released_apps.to_string(), "The list");
        fixture.commit("apps/notes/main", "1", "Notes: starts");
        fixture.commit("apps/maps/main", "1", "Maps: starts");
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).display().to_string()
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(self.path("repository"))
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.org", "-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim().into()
    }

    fn commit(&self, file: &str, content: &str, subject: &str) -> String {
        let path = self.path("repository").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--message", subject]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn build_number(&self) -> u64 {
        self.git(&["rev-list", "--count", "HEAD"]).parse().unwrap()
    }

    /// The program's answer, or what it complained of
    fn run(&self, args: &[&str]) -> Result<Value, String> {
        let output = Command::new(env!("CARGO_BIN_EXE_kiln-registry"))
            .args(args)
            .env_remove("KILN_REGISTRY_PRIVATE_KEY")
            .output()
            .unwrap();
        if output.status.success() {
            Ok(serde_json::from_slice(&output.stdout).unwrap())
        } else {
            Err(String::from_utf8(output.stderr).unwrap())
        }
    }

    fn run_on_registry(&self, args: &[&str]) -> Result<Value, String> {
        let registry = self.text("registry");
        self.run(&[args, &["--registry", &registry, "--public-key", &self.public_key]].concat())
    }

    /// The ids of the apps found to have changed
    fn changed(&self) -> Vec<String> {
        let repository = self.text("repository");
        let changed = self.run_on_registry(&["changed-apps", "--repository", &repository]).unwrap();
        let changed = changed.as_array().unwrap().iter();
        changed
            .map(|app| {
                assert_eq!((&app["runner"], &app["target"]), (&json!("some-runner"), &json!(this_target())));
                app["app"].as_str().unwrap().into()
            })
            .collect()
    }

    /// An app's folder with a program that says it is `build`
    fn write_app(&self, app: &str, build: &str) -> String {
        let folder = self.path(&format!("built/{app}"));
        fs::create_dir_all(&folder).unwrap();
        let info =
            format!(r#"{{"app":"{app}","build":{build},"version":"0.1.0","data_version":2,"oldest_data_version":1}}"#);
        fs::write(folder.join(app), format!("#!/bin/sh\n[ \"$1\" = --build-info ] && echo '{info}'\n")).unwrap();
        fs::set_permissions(folder.join(app), fs::Permissions::from_mode(0o755)).unwrap();
        folder.display().to_string()
    }

    fn pack(&self, app: &str) {
        self.pack_with(app, "zstd");
    }

    fn pack_with(&self, app: &str, compression: &str) {
        let folder = self.write_app(app, &self.build_number().to_string());
        let pack = ["pack", "--folder", &folder, "--program", app, "--into", &self.text("packed")];
        self.run(&[&pack[..], &["--compression", compression]].concat()).unwrap();
    }

    fn publish(&self) -> Result<Value, String> {
        let (packed, into) = (self.text("packed"), self.text("registry"));
        let (key, repository) = (self.text("key"), self.text("repository"));
        fs::create_dir_all(&packed).unwrap();
        self.run_on_registry(
            &[
                &["publish", "--packed", &packed, "--into", &into][..],
                &["--private-key-file", &key, "--repository", &repository],
            ]
            .concat(),
        )
    }

    /// Build and publish these: the ids of those released
    fn release(&self, apps: &[&str]) -> Vec<String> {
        let _ = fs::remove_dir_all(self.path("packed"));
        for app in apps {
            self.pack(app);
        }
        let released = self.publish().unwrap();
        released.as_array().unwrap().iter().map(|app| app["id"].as_str().unwrap().into()).collect()
    }

    /// An app's release, as the registry has it
    fn released(&self, app: &str) -> Value {
        self.run_on_registry(&["newer", "--app", app]).unwrap()
    }

    fn apps_file(&self) -> PathBuf {
        self.path("registry").join(APPS_FILE)
    }
}

#[test]
fn an_app_is_released_when_its_own_files_changed_since_its_own_release() {
    let test = Fixture::new();
    assert_eq!(test.changed(), ["notes", "maps"], "nothing is released yet");
    assert_eq!(test.release(&["notes", "maps"]), ["notes", "maps"]);
    assert_eq!(test.released("notes")["notes"], json!(["First release"]));
    assert_eq!(test.changed(), [""; 0]);

    // Documentation, and what no app is built from
    test.commit("apps/notes/README.md", "x", "Notes: a readme");
    test.commit("apps/notes/docs/picture", "x", "Notes: a picture");
    test.commit("docs/design.md", "x", "The design");
    test.commit("script/other", "x", "A script");
    assert_eq!(test.changed(), [""; 0]);

    // One app, over several pushes whose runs were skipped
    test.commit("apps/maps/main", "2", "Maps: zooms");
    test.commit("apps/notes/README.md", "y", "Notes: a better readme");
    test.commit("apps/maps/main", "3", "Maps: turns; `$(touch /tmp/x)` and @someone");
    test.commit("docs/design.md", "y", "More design");
    assert_eq!(test.changed(), ["maps"]);
    let notes_before = test.released("notes");
    assert_eq!(test.release(&["maps"]), ["maps"]);
    let subjects = json!(["Maps: turns; `$(touch /tmp/x)` and @someone", "Maps: zooms"]);
    assert_eq!(test.released("maps")["notes"], subjects);
    assert_eq!(test.released("maps")["build"], test.build_number());
    assert_eq!(test.released("maps")["commit"], test.git(&["rev-parse", "HEAD"]));
    assert_eq!(test.released("notes"), notes_before, "an app that wasn't built stays");
    let text = fs::read_to_string(test.path("registry/release-notes.md")).unwrap();
    assert!(text.starts_with(&format!("## Maps 0.1.0 (build {})\n\n- Maps: turns;", test.build_number())), "{text}");
    assert!(!text.contains("@someone") && !text.contains("Notes"), "{text}");

    // What both are built from
    test.commit("crates/shared/lib", "1", "Shared: more");
    assert_eq!(test.changed(), ["notes", "maps"]);
    // One fails to build: the next run has it again, since its own release
    assert_eq!(test.release(&["notes"]), ["notes"]);
    assert_eq!(test.changed(), ["maps"]);
    test.commit("script/sign", "1", "Signs");
    assert_eq!(test.changed(), ["notes", "maps"]);
    // Undone again
    fs::remove_file(test.path("repository/script/sign")).unwrap();
    test.commit("apps/notes/README.md", "z", "Signs no more");
    assert_eq!(test.changed(), ["maps"]);
}

/// As `kiln` itself, whose sources aren't in `apps`
#[test]
fn an_app_with_paths_of_its_own() {
    let test = Fixture::new();
    let list = fs::read_to_string(test.path("repository/released-apps.json")).unwrap();
    let list = list.replace(r#""id":"maps""#, r#""id":"maps","own_paths":["Cargo.lock"]"#);
    test.commit("released-apps.json", &list, "Maps is elsewhere");
    assert_eq!(test.release(&["notes", "maps"]), ["notes", "maps"]);
    test.commit("apps/maps/main", "2", "Not of maps");
    assert!(test.changed().is_empty());
    test.commit("Cargo.lock", "2", "A newer dependency");
    assert_eq!(test.changed(), ["maps"]);
}

#[test]
fn many_changes_make_a_short_list() {
    let test = Fixture::new();
    test.release(&["notes", "maps"]);
    for change in 1..=25 {
        test.commit("apps/notes/main", &format!("change {change}"), &format!("Notes: change {change}"));
    }
    test.release(&["notes"]);
    let notes = test.released("notes")["notes"].as_array().unwrap().clone();
    assert_eq!((notes.len(), &notes[0], &notes[20]), (21, &json!("Notes: change 25"), &json!("And 5 more")));
}

#[test]
fn a_run_started_again_changes_nothing_that_is_newer() {
    let test = Fixture::new();
    test.release(&["notes", "maps"]);
    test.commit("apps/notes/main", "2", "Notes: two");
    let older = test.commit("apps/maps/main", "2", "Maps: two");
    test.pack("maps");
    // Built, and `notes` released from this commit; then a newer run releases both
    assert_eq!(test.release(&["notes"]), ["notes"]);
    let from_older = test.released("notes");
    test.pack("notes");
    test.pack("maps");
    assert_eq!(test.publish().unwrap().as_array().unwrap().len(), 1, "only the one that was missing");
    assert_eq!(test.released("notes"), from_older);
    test.commit("crates/lib", "2", "Shared: two");
    test.release(&["notes", "maps"]);
    let newest = fs::read(test.apps_file()).unwrap();

    test.git(&["checkout", "--quiet", &older]);
    assert_eq!(test.changed(), [""; 0]);
    assert_eq!(test.release(&["notes", "maps"]), [""; 0]);
    assert_eq!(fs::read(test.apps_file()).unwrap(), newest);
}

#[test]
fn an_older_release_marked_as_latest_is_built_upon() {
    let test = Fixture::new();
    test.release(&["notes", "maps"]);
    let older = fs::read(test.apps_file()).unwrap();
    test.commit("apps/notes/main", "bad", "Notes: a bad idea");
    test.release(&["notes"]);
    fs::write(test.apps_file(), older).unwrap();
    // `notes` differs from what is offered now, so it is released again, with a higher build
    test.commit("apps/notes/main", "good", "Notes: a better idea");
    assert_eq!(test.changed(), ["notes"]);
    test.release(&["notes"]);
    assert_eq!(test.released("notes")["build"], test.build_number());
    assert_eq!(test.released("notes")["notes"], json!(["Notes: a better idea", "Notes: a bad idea"]));
}

#[test]
fn a_release_from_a_commit_that_is_gone() {
    let test = Fixture::new();
    test.commit("apps/notes/main", "2", "Notes: soon gone");
    test.release(&["notes", "maps"]);
    test.git(&["reset", "--quiet", "--hard", "HEAD~1"]);
    test.commit("docs/x.md", "1", "Another history");
    test.commit("docs/x.md", "2", "And more of it");
    // Still there, but not in this history
    assert_eq!(test.changed(), ["notes", "maps"]);
    // Not there at all
    test.git(&["reflog", "expire", "--expire=now", "--all"]);
    test.git(&["gc", "--quiet", "--prune=now"]);
    assert_eq!(test.changed(), ["notes", "maps"]);
    assert_eq!(test.release(&["notes", "maps"]), ["notes", "maps"]);
    assert_eq!(test.released("notes")["notes"], json!(["A new build"]));
}

#[test]
fn a_registry_signed_with_another_key_is_started_anew() {
    let mut test = Fixture::new();
    test.release(&["notes", "maps"]);
    let old = fs::read_to_string(test.apps_file()).unwrap();
    let other = test.run(&["make-key-pair", "--private-key-file", &test.text("other-key")]).unwrap();
    // The registry's key and the one it is to be signed with have to match
    fs::rename(test.path("other-key"), test.path("key")).unwrap();
    test.pack("notes");
    assert!(test.publish().unwrap_err().contains("the private key is not the one that belongs to"));
    assert_eq!(fs::read_to_string(test.apps_file()).unwrap(), old);
    test.public_key = other["public_key"].as_str().unwrap().into();
    assert_eq!(test.changed(), ["notes", "maps"]);
    assert_eq!(test.release(&["notes", "maps"]), ["notes", "maps"]);
}

#[test]
fn nothing_is_published_with_the_placeholder_or_without_a_key() {
    let mut test = Fixture::new();
    test.pack("notes");
    test.pack("maps");
    fs::rename(test.path("key"), test.path("moved-key")).unwrap();
    assert!(test.publish().unwrap_err().contains("No such file"));
    fs::rename(test.path("moved-key"), test.path("key")).unwrap();
    test.public_key = "PLACEHOLDER".into();
    assert!(test.publish().unwrap_err().contains("belongs to \"PLACEHOLDER\""));
    // Before anything is built, though there is no registry yet either
    let changed = test.run_on_registry(&["changed-apps", "--repository", &test.text("repository")]);
    assert!(changed.unwrap_err().contains("\"PLACEHOLDER\" is not a registry's public key"));
    assert!(!test.path("registry").exists());
    let without_key = test.run(&["publish", "--packed", "a", "--into", "b"]).unwrap_err();
    assert!(without_key.contains("there is no KILN_REGISTRY_PRIVATE_KEY"), "{without_key}");
}

#[test]
fn a_private_key_is_only_ever_in_its_file() {
    let test = Fixture::new();
    let file = test.path("key");
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    let key = fs::read_to_string(&file).unwrap();
    // One line: the Base64 of 83 bytes of PKCS#8
    assert_eq!((key.lines().count(), key.trim().len()), (1, 112));
    let again = Command::new(env!("CARGO_BIN_EXE_kiln-registry"))
        .args(["make-key-pair", "--private-key-file"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(!again.status.success(), "never over a key that is there");
    assert_eq!(fs::read_to_string(&file).unwrap(), key);
    // From the environment too
    test.pack("notes");
    test.pack("maps");
    let output = Command::new(env!("CARGO_BIN_EXE_kiln-registry"))
        .args(["publish", "--packed", &test.text("packed"), "--into", &test.text("registry")])
        .args(["--repository", &test.text("repository")])
        .args(["--registry", &test.text("registry"), "--public-key", &test.public_key])
        .env("KILN_REGISTRY_PRIVATE_KEY", &key)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    for output in [again.stdout, again.stderr, output.stdout, output.stderr] {
        assert!(!String::from_utf8(output).unwrap().contains(&key[..40]));
    }
}

#[test]
fn builds_that_are_not_of_this_commit_or_not_whole() {
    let test = Fixture::new();
    let pack =
        |folder: &str| test.run(&["pack", "--folder", folder, "--program", "notes", "--into", &test.text("packed")]);
    assert!(pack(&test.write_app("notes", "null")).unwrap_err().contains("can't be released"), "no build number");
    fs::write(test.path("built/notes/notes"), "#!/bin/sh\nexit 3\n").unwrap();
    assert!(pack(&test.text("built/notes")).unwrap_err().contains("did not start"));
    assert!(!test.path("packed").exists());

    test.pack("notes");
    test.commit("apps/notes/main", "2", "Notes: two");
    assert!(test.publish().unwrap_err().contains("was not built from this commit"));
    // With a target missing the app waits, and nothing is written
    let _ = fs::remove_dir_all(test.path("packed"));
    test.pack("notes");
    let list = fs::read_to_string(test.path("repository/released-apps.json")).unwrap();
    let two_targets = list.replace("\"targets\":{", "\"targets\":{\"other-machine\":{\"runner\":\"x\"},");
    assert_ne!(list, two_targets);
    fs::write(test.path("repository/released-apps.json"), two_targets).unwrap();
    assert_eq!(test.publish().unwrap(), json!([]));
    assert!(!test.path("registry").exists());
}

#[test]
fn a_misspelt_option_is_told() {
    let test = Fixture::new();
    test.release(&["notes", "maps"]);
    assert!(test.run_on_registry(&["newer", "--app", "notes", "--bild", "3"]).unwrap_err().contains("--bild"));
    let build = test.build_number().to_string();
    assert!(test.run_on_registry(&["newer", "--app", "notes", "--build", &build]).unwrap().is_null());
    assert_eq!(test.run_on_registry(&["apps"]).unwrap()[1]["id"], "maps");
    assert!(test.run(&["apps", "--registry", "x"]).unwrap_err().contains("go together"));
}

/// Stands in for `gh`, with a folder as GitHub: a folder for each release, in
/// which the file `draft` says that it is one, and `latest` leading to one
const FAKE_GH: &str = r#"#!/bin/bash
set -euo pipefail
cd "$FAKE_GITHUB"
case "$1 $2" in
    "api repos/me/kiln/git/matching-refs/tags/"*)
        prefix=${2##*/}
        for release in "$prefix"*/; do
            [[ -d "$release" && ! -f "$release/draft" ]] && echo "refs/tags/${release%/}"
        done
        exit 0 ;;
    "api repos/me/kiln/releases?per_page=100")
        for draft in */draft; do [[ -f "$draft" ]] && dirname "$draft"; done
        exit 0 ;;
    "api --method")
        [[ "$3" == DELETE ]] && rm -r "./${4##*/}" ;;
    "release create")
        [[ ! -e "$3" ]] && mkdir "$3" && touch "$3/draft"
        [[ -z "${GITHUB_IS_DOWN:-}" ]] || exit 1
        for file in "${@:4}"; do case "$file" in /*.tar.zst|/*.tar|/*/apps.json|/*/apps.json.sig) cp "$file" "$3/" ;; esac; done ;;
    "release edit")
        [[ "$*" == *" --draft=false --latest" ]] && rm "$3/draft" && ln -sfn "$3" latest ;;
    *) echo "gh $*?" >&2; exit 1 ;;
esac
"#;

impl Fixture {
    /// `script/release publish`, on the fake GitHub
    fn release_on_github(&self, github_is_down: bool) -> bool {
        let tools = self.path("tools");
        let github = self.path("github");
        fs::create_dir_all(&tools).unwrap();
        fs::create_dir_all(&github).unwrap();
        // The program, with the test's registry in place of Kiln's
        let program = format!(
            "#!/bin/sh\nexec '{}' \"$@\" --registry '{}' --public-key '{}'\n",
            env!("CARGO_BIN_EXE_kiln-registry"),
            github.join("latest").display(),
            self.public_key
        );
        for (name, script) in [("gh", FAKE_GH), ("kiln-registry", &program)] {
            fs::write(tools.join(name), script).unwrap();
            fs::set_permissions(tools.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!("{}:{}", tools.display(), std::env::var("PATH").unwrap());
        let output = Command::new(self.path("repository/script/release"))
            .arg("publish")
            .arg(self.path("packed"))
            .env("PATH", path)
            .env("KILN_REGISTRY_PROGRAM", tools.join("kiln-registry"))
            .env("KILN_REGISTRY_PRIVATE_KEY", fs::read_to_string(self.path("key")).unwrap())
            .env("GITHUB_REPOSITORY", "me/kiln")
            .env("GH_TOKEN", "none")
            .env("FAKE_GITHUB", &github)
            .envs(github_is_down.then_some(("GITHUB_IS_DOWN", "1")))
            .output()
            .unwrap();
        output.status.success()
    }

    /// Of the release that is the latest: its name, and each app in its
    /// `apps.json` with where its file is
    fn latest_on_github(&self) -> (String, Vec<(String, String)>) {
        let latest = self.path("github/latest");
        let name = fs::read_link(&latest).unwrap().display().to_string();
        assert!(!latest.join("draft").exists());
        assert!(latest.join("apps.json.sig").exists());
        let apps =
            self.run(&["apps", "--registry", &latest.display().to_string(), "--public-key", &self.public_key]).unwrap();
        let app = |app: &Value| {
            let url = app["release"]["files"][this_target()]["url"].as_str().unwrap().to_string();
            let file = url.strip_prefix("https://github.com/me/kiln/releases/download/").unwrap();
            assert!(self.path("github").join(file).exists(), "{url}");
            (app["id"].as_str().unwrap().to_string(), file.to_string())
        };
        (name, apps.as_array().unwrap().iter().map(app).collect())
    }
}

#[test]
fn the_release_script_publishes_on_github() {
    let test = Fixture::new();
    let script = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../script/release")).unwrap();
    let target = this_target();
    test.commit("script/release", &script, "The release script");
    fs::set_permissions(test.path("repository/script/release"), fs::Permissions::from_mode(0o755)).unwrap();
    let file = |app: &str, tag: &str, build: u64| (app.to_string(), format!("{tag}/{app}-{build}-{target}.tar.zst"));

    // `maps` fails to build. Cut short, the release stays a draft; started again, it is whole.
    let first = test.build_number();
    let first_tag = format!("build-{first}");
    test.pack("notes");
    assert!(!test.release_on_github(true));
    assert!(!test.path("github/latest").exists());
    assert!(test.path("github").join(&first_tag).join("draft").exists());
    assert!(test.release_on_github(false));
    assert_eq!(test.latest_on_github(), (first_tag.clone(), vec![file("notes", &first_tag, first)]));
    // Nothing new: no release
    assert!(test.release_on_github(false));
    assert_eq!(test.latest_on_github().0, first_tag);

    // The failed build started again, for the same commit: what is published stays as it is
    test.pack("maps");
    assert!(test.release_on_github(false));
    let second_tag = format!("build-{first}-2");
    let both = vec![file("notes", &first_tag, first), file("maps", &second_tag, first)];
    assert_eq!(test.latest_on_github(), (second_tag.clone(), both));

    // Another commit, and the app it doesn't touch keeps its file in the older release
    test.commit("apps/maps/main", "2", "Maps: two");
    fs::remove_dir_all(test.path("packed")).unwrap();
    test.pack_with("maps", "none");
    assert!(test.release_on_github(false));
    let third = test.build_number();
    let third_tag = format!("build-{third}");
    let maps = file("maps", &third_tag, third);
    let maps_newer = vec![file("notes", &first_tag, first), (maps.0, maps.1.replace(".tar.zst", ".tar"))];
    assert_eq!(test.latest_on_github(), (third_tag.clone(), maps_newer));

    // Marked back, and the same commit released once more
    fs::remove_file(test.path("github/latest")).unwrap();
    std::os::unix::fs::symlink(&second_tag, test.path("github/latest")).unwrap();
    assert!(test.release_on_github(false));
    assert_eq!(test.latest_on_github().0, format!("{third_tag}-2"));
}

/// Kiln's own list names apps that are there
#[test]
fn kilns_released_apps_are_in_the_repository() {
    let kiln = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let list: Value = serde_json::from_slice(&fs::read(kiln.join("released-apps.json")).unwrap()).unwrap();
    for app in list["apps"].as_array().unwrap() {
        match app["own_paths"].as_array() {
            None => assert!(kiln.join("apps").join(app["id"].as_str().unwrap()).join("script/app").exists(), "{app}"),
            Some(paths) => assert!(paths.iter().all(|path| kiln.join(path.as_str().unwrap()).exists()), "{app}"),
        }
    }
    for path in list["shared_paths"].as_array().unwrap() {
        assert!(kiln.join(path.as_str().unwrap()).exists(), "{path}");
    }
}
