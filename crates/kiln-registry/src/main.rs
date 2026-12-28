//! Publish, withdraw and look up releases from a shell. Answers are JSON.

use kiln_registry::{this_target, InstalledBuild, NewRelease, RegistryClient, RegistryFolder, RegistrySource};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
kiln-registry publish --registry FOLDER --app ID --build N --version V --data-version N
              --folder TARGET=FOLDER [--folder ...] [--name NAME] [--commit HASH]
              [--oldest-data-version N] [--note TEXT ...]
    Pack each installed app folder (Folio.app, a lib folder) for its target (macos-aarch64,
    linux-x86_64) and offer the build. --name is what people call the app: needed the first
    time. --oldest-data-version is the oldest data the build can bring up to date (default 0).

kiln-registry withdraw --registry FOLDER --app ID --build N
    Stop offering a build.

kiln-registry newer --registry FOLDER|URL --app ID [--build N] [--data-version N] [--target TARGET]
    The release to offer someone on build N (default 0) whose data is of that version, or null.
    Without --data-version, whatever the release can read.

kiln-registry apps --registry FOLDER|URL
    Every app.";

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

fn run(args: Vec<String>) -> Result<String, String> {
    let mut args = args.into_iter();
    let command = args.next().ok_or(USAGE)?;
    let mut options = Options::read(args)?;
    let registry = options.required("registry")?;
    let answer = match command.as_str() {
        "publish" => {
            let mut folders = std::collections::BTreeMap::new();
            for folder in options.every("folder") {
                let (target, folder) = folder.split_once('=').ok_or("--folder needs TARGET=FOLDER")?;
                folders.insert(target.to_string(), PathBuf::from(folder));
            }
            let new = NewRelease {
                app: options.required("app")?,
                app_name: options.optional("name")?,
                build: options.required_number("build")?,
                version: options.required("version")?,
                commit: options.optional("commit")?.unwrap_or_default(),
                notes: options.every("note"),
                data_version: options.required_number("data-version")?,
                oldest_data_version: options.optional_number("oldest-data-version")?.unwrap_or(0),
                folders,
            };
            options.all_used()?;
            to_json(&RegistryFolder::new(registry).publish(&new).map_err(|err| err.to_string())?)
        }
        "withdraw" => {
            let (app, build) = (options.required("app")?, options.required_number("build")?);
            options.all_used()?;
            RegistryFolder::new(registry).withdraw(&app, build).map_err(|err| err.to_string())?;
            to_json(&serde_json::json!({ "app": app, "withdrawn": build }))
        }
        "newer" => {
            let app = options.required("app")?;
            let target = options.optional("target")?.unwrap_or_else(this_target);
            let build = options.optional_number("build")?.unwrap_or(0);
            let data_version = options.optional_number("data-version")?;
            options.all_used()?;
            let installed = InstalledBuild { app: &app, target: &target, build, data_version };
            let client = RegistryClient::new(RegistrySource::parse(&registry));
            to_json(&client.newer_release(&installed).map_err(|err| err.to_string())?)
        }
        "apps" => {
            options.all_used()?;
            to_json(&RegistryClient::new(RegistrySource::parse(&registry)).apps().map_err(|err| err.to_string())?)
        }
        other => return Err(format!("no command {other:?}\n\n{USAGE}")),
    };
    Ok(answer)
}

fn to_json(answer: &impl serde::Serialize) -> String {
    serde_json::to_string_pretty(answer).expect("answers are plain JSON")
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

    fn required_number<N: std::str::FromStr>(&mut self, name: &str) -> Result<N, String> {
        self.optional_number(name)?.ok_or_else(|| format!("--{name} is missing"))
    }

    /// A misspelt option must not pass unseen
    fn all_used(&self) -> Result<(), String> {
        self.0.first().map_or(Ok(()), |(name, _)| Err(format!("no option --{name} here")))
    }
}
