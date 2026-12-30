//! `kiln`: installs, upgrades and removes Kiln's apps on a Mac, and itself.
//! What there is comes from the registry, and moving an app to a new build is
//! `kiln_update`'s work, as it is for the apps' own updaters (docs/updates.md).

mod commands;
mod installed;
mod output;
mod places;
mod quit;

use installed::Installed;
use kiln_core::build_info::{build_number, BuildInfo};
use output::{complain, say};
use places::Places;
use std::process::ExitCode;

const HELP: &str = "\
Installs, upgrades and removes Kiln's apps.

  kiln list                 the installed apps, and which have a newer build
  kiln outdated             only those with a newer build
  kiln install <app>...     install apps
  kiln upgrade [<app>...]   move all apps, or these, to their newest build (also: update)
  kiln info <app>           builds, version, and where the app and its data are
  kiln uninstall <app>...   move apps to the Trash; their data stays

An app that is open is asked to quit, and opened again. kiln upgrades itself too.
Exit status: 0 done, 1 something didn't work, 2 not a command.";

/// What `kiln --build-info` answers: read by whoever publishes this build
fn build_info() -> BuildInfo {
    BuildInfo {
        app: places::KILN,
        build: build_number(option_env!("KILN_BUILD_NUMBER")),
        version: env!("CARGO_PKG_VERSION"),
        // It keeps none
        data_version: 0,
        oldest_data_version: 0,
        data_paths: &[],
    }
}

fn main() -> ExitCode {
    // As the helper that moves an app, or this tool, to a new build
    if kiln_update::run_as_helper_if_asked() || build_info().print_if_asked() {
        return ExitCode::SUCCESS;
    }
    // By an older kiln that was just replaced by this one
    if kiln_update::is_opened_by_helper() {
        say_that_this_build_works();
        return ExitCode::SUCCESS;
    }

    let args: Vec<String> = std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args.is_empty() || args == ["help"] || args.iter().any(|arg| ["--help", "-h"].contains(arg)) {
        say!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let (command, apps) = (args[0], &args[1..]);
    let is_command = match command {
        "list" | "outdated" => apps.is_empty(),
        "info" => apps.len() == 1,
        "install" | "uninstall" => !apps.is_empty(),
        "upgrade" | "update" => true,
        _ => false,
    };
    if !is_command || apps.iter().any(|app| app.starts_with('-')) {
        complain!("kiln: \"{}\" is not a command.\n\n{HELP}", args.join(" "));
        return ExitCode::from(2);
    }
    if !cfg!(target_os = "macos") {
        let system = kiln_registry::this_target();
        complain!("There is nothing for this system ({system}) yet: Kiln's apps are only released for Macs.");
        return ExitCode::FAILURE;
    }

    let places = match Places::from_environment() {
        Ok(places) => places,
        Err(reason) => {
            complain!("kiln: {reason}");
            return ExitCode::FAILURE;
        }
    };
    let all_went_well = match command {
        "list" => commands::list(&places),
        "outdated" => commands::outdated(&places),
        "info" => commands::info(&places, apps[0]),
        "install" => commands::install(&places, apps),
        "uninstall" => commands::uninstall(&places, apps),
        _ => commands::upgrade(&places, apps),
    };
    if all_went_well {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn say_that_this_build_works() {
    let folder = std::env::current_exe().and_then(|program| program.canonicalize());
    let installed = folder.ok().and_then(|program| Installed::kiln_in(program.parent()?));
    let Some(installed) = installed else { return };
    let updater = kiln_update::launch(kiln_update::InstalledApp {
        id: installed.id,
        build: installed.build,
        data_version: installed.data_version.unwrap_or(0),
        folder: installed.folder,
        data_paths: vec![],
        registry: kiln_update::KILN_REGISTRY,
        time_limits: kiln_update::TimeLimits::default(),
    });
    if let Some(updater) = updater {
        updater.report_up();
    }
}
