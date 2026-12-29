//! Publish releases and look them up from a shell. Answers are JSON.

mod released_apps;
mod repository;

use kiln_registry::packed_folder::Compression;
use kiln_registry::{
    publish, this_target, App, InstalledBuild, NewRelease, PackedBuild, PrivateKey, Registry, RegistryClient,
    RegistryError, KILN_REGISTRY,
};
use released_apps::{ReleasedApps, Target};
use repository::Repository;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Has the private key, unless `--private-key-file` does
const PRIVATE_KEY_VARIABLE: &str = "KILN_REGISTRY_PRIVATE_KEY";

const USAGE: &str = "\
kiln-registry make-key-pair --private-key-file FILE
    Make the key a registry is signed with. The private key goes into FILE, which must not
    exist; the public key is printed.

kiln-registry changed-apps [--repository FOLDER] [REGISTRY]
    Each app in released-apps.json whose files changed since the commit of its release, with
    each target to build it for: [{\"app\": …, \"target\": …, \"runner\": …}, …]

kiln-registry pack --folder APP-FOLDER --program PATH --into FOLDER [--target TARGET]
              [--compression zstd|none]
    Pack an installed app folder (Folio.app) as <app>-<build>-<target>.tar.zst (none: .tar).
    PATH is its program within it (Contents/MacOS/folio), which is asked what build it is
    (--build-info).

kiln-registry publish --packed FOLDER --into FOLDER [--files-address URL]
              [--private-key-file FILE] [--repository FOLDER] [REGISTRY]
    Of the builds packed into the first folder, those of the commit that is checked out and
    of apps that changed: write into the second one the packed files, a signed apps.json with
    them and all other apps of the registry, its signature for ssh-keygen in apps.json.sig,
    and release-notes.md. Upload apps.json last.
    URL is where the packed files will be; without it, beside apps.json. The private key is
    in $KILN_REGISTRY_PRIVATE_KEY or in FILE. Writes nothing when there is nothing new.

kiln-registry newer --app ID [--build N] [--data-version N] [--target TARGET] [REGISTRY]
    The release to offer someone on build N (default 0) whose data is of that version, or
    null. Without --data-version, whatever the release can read.

kiln-registry apps [REGISTRY]
    Every app with its release.

REGISTRY is --registry FOLDER|URL --public-key KEY, and Kiln's own without them.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run(args) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("kiln-registry: {reason}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<serde_json::Value, String> {
    let mut args = args.into_iter();
    let command = args.next().ok_or(USAGE)?;
    let mut options = Options::read(args)?;
    let answer = match command.as_str() {
        "make-key-pair" => {
            let file = options.required("private-key-file")?;
            options.all_used()?;
            serde_json::json!({ "public_key": make_key_pair(Path::new(&file))? })
        }
        "changed-apps" => {
            let repository = repository(&mut options)?;
            let registry = registry(&mut options)?;
            options.all_used()?;
            changed_apps(&repository, registry)?
        }
        "pack" => {
            let (folder, program) = (options.required("folder")?, options.required("program")?);
            let into = options.required("into")?;
            let target = options.optional("target")?.unwrap_or_else(this_target);
            let compression = match options.optional("compression")?.as_deref() {
                None | Some("zstd") => Compression::Zstd,
                Some("none") => Compression::None,
                Some(other) => return Err(format!("--compression {other:?} is neither zstd nor none")),
            };
            options.all_used()?;
            let (folder, program, into) = (Path::new(&folder), Path::new(&program), Path::new(&into));
            let packed = PackedBuild::pack(folder, program, &target, compression, into);
            serde_json::json!(packed.map_err(in_words)?)
        }
        "publish" => {
            let to_publish = ToPublish {
                packed: options.required("packed")?.into(),
                into: options.required("into")?.into(),
                files_address: options.optional("files-address")?.unwrap_or_default(),
                private_key: private_key(options.optional("private-key-file")?)?,
                repository: repository(&mut options)?,
                registry: registry(&mut options)?,
            };
            options.all_used()?;
            serde_json::json!(publish_changed_apps(&to_publish)?)
        }
        "newer" => {
            let app = options.required("app")?;
            let target = options.optional("target")?.unwrap_or_else(this_target);
            let build = options.optional_number("build")?.unwrap_or(0);
            let data_version = options.optional_number("data-version")?;
            let registry = registry(&mut options)?;
            options.all_used()?;
            let installed = InstalledBuild { app: &app, target: &target, build, data_version };
            serde_json::json!(RegistryClient::new(registry).newer_release(&installed).map_err(in_words)?)
        }
        "apps" => {
            let registry = registry(&mut options)?;
            options.all_used()?;
            serde_json::json!(RegistryClient::new(registry).apps().map_err(in_words)?)
        }
        other => return Err(format!("no command {other:?}\n\n{USAGE}")),
    };
    Ok(answer)
}

fn in_words(err: RegistryError) -> String {
    err.to_string()
}

fn repository(options: &mut Options) -> Result<Repository, String> {
    Repository::open(Path::new(&options.optional("repository")?.unwrap_or_else(|| ".".into())))
}

fn registry(options: &mut Options) -> Result<Registry, String> {
    match (options.optional("registry")?, options.optional("public-key")?) {
        (None, None) => Ok(KILN_REGISTRY),
        (Some(address), Some(public_key)) => Ok(Registry::new(address, public_key)),
        _ => Err("--registry and --public-key go together".into()),
    }
}

/// Answers with the public key. The private one is never shown.
fn make_key_pair(private_key_file: &Path) -> Result<String, String> {
    let private_key = PrivateKey::generate().map_err(in_words)?;
    // Never over a key that is there
    let file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(private_key_file);
    file.and_then(|mut file| writeln!(file, "{private_key}").and_then(|()| file.sync_all()))
        .map_err(|err| format!("{}: {err}", private_key_file.display()))?;
    Ok(PrivateKey::parse(&private_key).map_err(in_words)?.public_key())
}

fn private_key(file: Option<String>) -> Result<PrivateKey, String> {
    let text = match file {
        Some(file) => std::fs::read_to_string(&file).map_err(|err| format!("{file}: {err}"))?,
        None => std::env::var(PRIVATE_KEY_VARIABLE).map_err(|_| format!("there is no {PRIVATE_KEY_VARIABLE}"))?,
    };
    PrivateKey::parse(&text).map_err(in_words)
}

/// What the registry has, to publish onto. Nothing when it isn't there yet, or
/// when another key signed it: that can't be trusted, so every app is then
/// built and published anew.
fn published_apps(registry: Registry) -> Result<Vec<App>, String> {
    match RegistryClient::new(registry).apps() {
        Ok(Some(apps)) => Ok(apps),
        Ok(None) => Err("the registry was written by a newer kiln-registry".into()),
        Err(err @ (RegistryError::Missing(_) | RegistryError::NotSignedByRegistry { .. })) => {
            eprintln!("Starting a new registry: {err}");
            Ok(Vec::new())
        }
        Err(err) => Err(in_words(err)),
    }
}

fn changed_apps(repository: &Repository, registry: Registry) -> Result<serde_json::Value, String> {
    let released_apps = ReleasedApps::read(repository.folder())?;
    let published = published_apps(registry)?;
    let mut to_build = Vec::new();
    for app in &released_apps.apps {
        let published = published.iter().find(|known| known.id == app.id).map(|app| &app.release);
        if repository.is_to_be_released(published, &released_apps.paths(app))? {
            for (target, Target { runner }) in &released_apps.targets {
                to_build.push(serde_json::json!({ "app": app.id, "target": target, "runner": runner }));
            }
        }
    }
    Ok(to_build.into())
}

struct ToPublish {
    packed: PathBuf,
    into: PathBuf,
    files_address: String,
    private_key: PrivateKey,
    repository: Repository,
    registry: Registry,
}

/// Answers with the apps that have a new release
fn publish_changed_apps(to_publish: &ToPublish) -> Result<Vec<App>, String> {
    let ToPublish { packed, into, files_address, private_key, repository, registry } = to_publish;
    if private_key.public_key() != registry.public_key {
        return Err(format!("the private key is not the one that belongs to {:?}", registry.public_key));
    }
    let released_apps = ReleasedApps::read(repository.folder())?;
    let published = published_apps(registry.clone())?;
    let (commit, build_number) = (repository.commit()?, repository.build_number()?);

    let mut builds = PackedBuild::all_in(packed).map_err(in_words)?;
    let mut releases = Vec::new();
    for app in &released_apps.apps {
        let builds: Vec<_> = builds.extract_if(.., |build| build.app == app.id).collect();
        if builds.is_empty() {
            continue;
        }
        if let Some(build) = builds.iter().find(|build| build.build != build_number) {
            return Err(format!("{} was not built from this commit, which is build {build_number}", build.file_name()));
        }
        // One that isn't there failed, or it would be here too. The next run tries again.
        if let Some(target) = released_apps.targets.keys().find(|target| !builds.iter().any(|b| b.target == **target)) {
            eprintln!("{} is not released: it wasn't built for {target}", app.name);
            continue;
        }
        let published = published.iter().find(|known| known.id == app.id).map(|app| &app.release);
        let paths = released_apps.paths(app);
        if !repository.is_to_be_released(published, &paths)? {
            eprintln!("{} is not released: it already was, from this commit or a newer one", app.name);
            continue;
        }
        let notes = repository.notes_since(published, &paths)?;
        releases.push(NewRelease { app_name: app.name.clone(), commit: commit.clone(), notes, builds });
    }
    if let Some(build) = builds.first() {
        return Err(format!("{} is not in released-apps.json", build.app));
    }
    if releases.is_empty() {
        return Ok(Vec::new());
    }
    let mut apps = publish(into, files_address, published, &releases, packed, private_key).map_err(in_words)?;
    apps.retain(|app| releases.iter().any(|new| new.builds[0].app == app.id));
    let notes_file = into.join("release-notes.md");
    std::fs::write(&notes_file, release_notes(&apps)).map_err(|err| format!("{}: {err}", notes_file.display()))?;
    Ok(apps)
}

/// What's new in each app, as the text of a GitHub release
fn release_notes(apps: &[App]) -> String {
    let mut text = String::new();
    for App { name, release, .. } in apps {
        text += &format!("## {name} {} (build {})\n\n", release.version, release.build);
        for note in &release.notes {
            // An @name in a commit's subject must not call that person here: a
            // zero-width space keeps GitHub from seeing one
            text += &format!("- {}\n", note.replace('@', "@\u{200b}"));
        }
        text.push('\n');
    }
    text
}

/// `--name value` pairs not yet asked for
struct Options(Vec<(String, String)>);

impl Options {
    fn read(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
        let mut options = Vec::new();
        while let Some(arg) = args.next() {
            let name = arg.strip_prefix("--").ok_or_else(|| format!("{arg:?} is not an option"))?;
            options.push((name.to_string(), args.next().ok_or_else(|| format!("{arg} needs a value"))?));
        }
        Ok(Options(options))
    }

    fn every(&mut self, name: &str) -> Vec<String> {
        self.0.extract_if(.., |(option, _)| option == name).map(|(_, value)| value).collect()
    }

    fn optional(&mut self, name: &str) -> Result<Option<String>, String> {
        let mut values = self.every(name);
        if values.len() > 1 {
            return Err(format!("--{name} is there twice"));
        }
        Ok(values.pop())
    }

    fn required(&mut self, name: &str) -> Result<String, String> {
        self.optional(name)?.ok_or_else(|| format!("--{name} is missing"))
    }

    fn optional_number<N: std::str::FromStr>(&mut self, name: &str) -> Result<Option<N>, String> {
        let parse = |value: String| value.parse().map_err(|_| format!("--{name} {value:?} is not a number"));
        self.optional(name)?.map(parse).transpose()
    }

    /// A misspelt option must not pass unseen
    fn all_used(&self) -> Result<(), String> {
        self.0.first().map_or(Ok(()), |(name, _)| Err(format!("no option --{name} here")))
    }
}
