//! What each command does. Each answers whether all went well; what didn't is
//! told on standard error, app by app, and the others go on.

use crate::installed::{updater, Installed};
use crate::output::{bold, complain, green, megabytes, say, show_progress};
use crate::places::{time_limits, Places, KILN};
use crate::quit::quit;
use kiln_registry::{this_target, App, RegistryClient};
use kiln_update::{CheckError, PreparingLock, Release, UpdateState, Updater};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const FIRST_INSTALL: &str =
    "curl -fsSL https://raw.githubusercontent.com/devahschaefers/kiln/main/script/install-kiln | bash";

pub fn list(places: &Places) -> bool {
    let installed = Installed::all(places);
    if installed.iter().all(Installed::is_kiln) {
        say!("No apps are installed.");
    }
    // What is installed is worth showing without the registry
    let registry = registry_or_complaint(places).unwrap_or_default();
    show_builds(&installed, &registry);
    true
}

pub fn outdated(places: &Places) -> bool {
    let Some(registry) = registry_or_complaint(places) else { return false };
    let mut installed = Installed::all(places);
    installed.retain(|app| newer_release(app, &registry).is_some());
    show_builds(&installed, &registry);
    true
}

pub fn info(places: &Places, name: &str) -> bool {
    let id = name.to_lowercase();
    let installed = Installed::find(places, &id);
    let registry = registry_or_complaint(places);
    let known = registry.iter().flatten().find(|app| app.id == id);
    let Some(name) = installed.as_ref().map(|app| &app.name).or(known.map(|app| &app.name)) else {
        if let Some(registry) = &registry {
            complain!("{}", no_such_app(name, registry));
        }
        return false;
    };
    say!("{}", bold(name));
    match &installed {
        Some(app) => say!("  installed  {} ({}) in {}", app.build, app.version, places.short(&app.folder)),
        None => say!("  installed  no"),
    }
    match known.map(|app| &app.release) {
        Some(release) => {
            let day = release.published_at.split('T').next().unwrap_or_default();
            let here = if is_for_this_mac(release) { "" } else { ", but not for this Mac" };
            say!("  newest     {} ({}) of {day}{here}", release.build, release.version);
        }
        None if registry.is_some() => say!("  newest     none is released"),
        None => say!("  newest     unknown"),
    }
    if let Some(data) = places.data_folder(&id) {
        say!("  data       {}{}", places.short(&data), if data.exists() { "" } else { " (none yet)" });
    }
    registry.is_some()
}

pub fn install(places: &Places, names: &[&str]) -> bool {
    let Some(registry) = registry_or_complaint(places) else { return false };
    each(names, |id, name| {
        if let Some(app) = Installed::find(places, id) {
            say!("{} is installed already: {}.", app.name, app.build);
            return Ok(());
        }
        let app = registry.iter().find(|app| app.id == id).ok_or_else(|| no_such_app(name, &registry))?;
        if !is_for_this_mac(&app.release) {
            return Err(format!("{} isn't released for this Mac ({}).", app.name, this_target()));
        }
        if id == KILN {
            return Err(format!("This kiln isn't an installed one. To install it:\n  {FIRST_INSTALL}"));
        }
        install_app(places, app)
    })
}

fn install_app(places: &Places, app: &App) -> Result<(), String> {
    let App { id, name, .. } = app;
    let folder = folder_for_new_apps(places)?.join(format!("{name}.app"));
    if folder.symlink_metadata().is_ok() {
        return Err(format!(
            "{} is there already, and isn't Kiln's {name}. Nothing was changed.",
            places.short(&folder)
        ));
    }
    let not_installed = |reason: String| format!("{name} was not installed: {reason}");
    let lock = PreparingLock::acquire(&folder).map_err(|err| not_installed(in_words(err)))?;
    let updater = updater(places, id, folder.clone(), None);
    let release = get_ready(&updater, &lock, name, &app.release).map_err(not_installed)?;
    updater.move_other_app(false).map_err(not_installed)?;
    say!("{} {} is in {}.", bold(name), green(&release.build.to_string()), places.short(&folder));
    if updater.is_signed_ad_hoc() {
        say!(
            "This Mac has no Apple Development certificate, so {name} isn't signed by anyone: \
             after each upgrade macOS asks again whether it may use its passwords and folders."
        );
    }
    Ok(())
}

/// `/Applications`, or `~/Applications` when that can't be written
fn folder_for_new_apps(places: &Places) -> Result<&Path, String> {
    let mut reason = String::new();
    for folder in &places.applications {
        // Tried, as only that takes everything into account
        let trial = folder.join(format!(".kiln-{}", std::process::id()));
        let _ = fs::create_dir(folder);
        match fs::create_dir(&trial).and_then(|()| fs::remove_dir(&trial)) {
            Ok(()) => return Ok(folder),
            Err(err) => reason = format!("Can't write to {}: {err}", places.short(folder)),
        }
    }
    Err(reason)
}

pub fn upgrade(places: &Places, names: &[&str]) -> bool {
    let Some(registry) = registry_or_complaint(places) else { return false };
    let installed = Installed::all(places);
    if names.is_empty() {
        let mut outdated = installed;
        outdated.retain(|app| newer_release(app, &registry).is_some() || app.was_moving);
        if outdated.is_empty() {
            say!("Everything is up to date.");
        }
        let ids: Vec<_> = outdated.iter().map(|app| app.id.as_str()).collect();
        return each(&ids, |id, _| upgrade_app(places, id, &registry));
    }
    each(names, |id, name| {
        if installed.iter().any(|app| app.id == id) {
            return upgrade_app(places, id, &registry);
        }
        let known = registry.iter().find(|app| app.id == id).ok_or_else(|| no_such_app(name, &registry))?;
        Err(format!("{} isn't installed. To install it: kiln install {id}", known.name))
    })
}

fn upgrade_app(places: &Places, id: &str, registry: &[App]) -> Result<(), String> {
    // Read now: another kiln, or the app itself, may have upgraded it since this one started
    let installed = || Installed::find(places, id).ok_or_else(|| format!("{id} isn't installed any more."));
    let is_up_to_date = |app: &Installed| {
        if app.was_moving {
            // The build it is on now may yet be undone
            return Err(format!("{} is moving to a new build right now. Try again in a moment.", app.name));
        }
        say!("{} is up to date: {}.", app.name, app.build);
        Ok(())
    };
    let app = installed()?;
    if newer_release(&app, registry).is_none() {
        return is_up_to_date(&app);
    }
    let lock = PreparingLock::acquire(&app.folder)
        .map_err(|err| format!("{} stays on {}: {}", app.name, app.build, in_words(err)))?;
    // And once more, now that nobody else can
    let app = installed()?;
    let Some(newest) = newer_release(&app, registry) else { return is_up_to_date(&app) };
    let Installed { name, build, .. } = &app;
    let stays = |reason: String| format!("{name} stays on {build}: {reason}");
    let updater = app.updater(places);
    if updater.failed_before(newest.build) {
        return Err(stays(format!("{} didn't come up when it was installed before.", newest.build)));
    }
    let release = get_ready(&updater, &lock, name, newest).map_err(stays)?;
    let was_open = app.is_open();
    close(&app, &updater).map_err(stays)?;
    if was_open {
        say!("{name}: opening {}", release.build);
    }
    // This tool is tried too: a new build that doesn't start would be the end of upgrades
    updater.move_other_app(was_open || app.is_kiln()).map_err(|reason| {
        format!("{name} stays on {build}. {} was not installed: {}", release.build, with_hint(reason))
    })?;
    say!("{} {build} → {}", bold(name), green(&release.build.to_string()));
    Ok(())
}

pub fn uninstall(places: &Places, names: &[&str]) -> bool {
    let installed = Installed::all(places);
    each(names, |id, name| {
        let app = installed.iter().find(|app| app.id == id).ok_or_else(|| format!("{name} isn't installed."))?;
        let name = &app.name;
        let stays = |reason: String| format!("{name} stays installed: {reason}");
        let updater = app.updater(places);
        close(app, &updater).map_err(stays)?;
        move_to_trash(places, &app.folder).map_err(|err| stays(with_hint(err.to_string())))?;
        if app.is_kiln() && fs::read_link(places.kilns_link()).is_ok() && !places.kilns_link().exists() {
            // Its link led there, and now leads nowhere
            let _ = fs::remove_file(places.kilns_link());
        }
        say!("{} is in the Trash.", bold(name));
        if let Some(data) = places.data_folder(id).filter(|data| data.exists()) {
            say!("Its data is still in {}.", places.short(&data));
        }
        let updates =
            app.folder.with_file_name(format!(".{}-updates", app.folder.file_name().unwrap_or_default().display()));
        match updater.remove_updates() {
            Ok(false) => {}
            Ok(true) => say!("Copies of its data are in {}.", places.short(&updates)),
            Err(err) => complain!("{} could not be deleted: {err}", places.short(&updates)),
        }
        Ok(())
    })
}

/// Rename it into the Trash, under a name that is free there
fn move_to_trash(places: &Places, folder: &Path) -> io::Result<()> {
    let trash = places.home.join(".Trash");
    fs::create_dir_all(&trash)?;
    let name = PathBuf::from(folder.file_name().unwrap_or_default());
    let (stem, extension) = (name.file_stem().unwrap_or_default().display(), name.extension());
    let extension = extension.map(|extension| format!(".{}", extension.display())).unwrap_or_default();
    let mut to = trash.join(&name);
    let mut number = 2;
    while to.symlink_metadata().is_ok() {
        to = trash.join(format!("{stem} {number}{extension}"));
        number += 1;
    }
    fs::rename(folder, to)
}

/// Do something for each app, by its id and the name it was given by, and tell
/// what went wrong
fn each(names: &[&str], mut act: impl FnMut(&str, &str) -> Result<(), String>) -> bool {
    let mut done: Vec<String> = Vec::new();
    let mut all_went_well = true;
    for name in names {
        let id = name.to_lowercase();
        if done.contains(&id) {
            continue;
        }
        if let Err(reason) = act(&id, name) {
            complain!("{reason}");
            all_went_well = false;
        }
        done.push(id);
    }
    all_went_well
}

/// Download, check and sign the newest release, unless the app's own updater
/// did already
fn get_ready(updater: &Updater, lock: &PreparingLock, name: &str, newest: &Release) -> Result<Release, String> {
    if updater.is_moving() {
        return Err("it is moving to a new build right now. Try again in a moment.".into());
    }
    let label = name.to_string();
    let told = std::sync::atomic::AtomicBool::new(false);
    updater.on_change(move |state| {
        if let UpdateState::Downloading { release, received, size } = state {
            if !told.swap(true, std::sync::atomic::Ordering::SeqCst) {
                say!("{label}: downloading {} ({})", release.build, megabytes(size));
            }
            show_progress(received, size);
        }
    });
    match updater.check_locked(lock) {
        Ok(UpdateState::Ready(release)) => Ok(release),
        Ok(UpdateState::CannotSign(failure)) => {
            Err(format!("this Mac can't sign {}: {}.", failure.build, failure.reason.trim_end_matches('.')))
        }
        Ok(_) => Err(format!("{} can't read the data it has.", newest.build)),
        Err(err) => Err(in_words(err)),
    }
}

fn in_words(err: CheckError) -> String {
    match err {
        // By its own updater or by another kiln
        CheckError::Busy => "it is being updated already. Try again in a moment.".into(),
        CheckError::HasNoUpdater(build) => {
            format!("{build} is from before Kiln's updater, so kiln can't install it.")
        }
        err => with_hint(err.to_string()),
    }
}

/// Have an app quit, if it is open
fn close(app: &Installed, updater: &Updater) -> Result<(), String> {
    if updater.is_moving() {
        return Err("it is moving to a new build right now. Try again in a moment.".into());
    }
    if app.is_open() {
        say!("{}: asking it to quit", app.name);
        if !quit(&app.folder, time_limits().quit) {
            return Err("it is open and didn't quit. Quit it, then try again.".into());
        }
    }
    Ok(())
}

/// macOS guards apps from programs of others, and says so in four words
fn with_hint(reason: String) -> String {
    if reason.contains("Operation not permitted") {
        return format!(
            "{reason}. Allow the app you ran this from in System Settings > Privacy & Security > App Management, then try again."
        );
    }
    reason
}

fn show_builds(apps: &[Installed], registry: &[App]) {
    let width = |text: fn(&Installed) -> String| apps.iter().map(|app| text(app).chars().count()).max().unwrap_or(0);
    let (names, builds) = (width(|app| app.name.clone()), width(|app| app.build.to_string()));
    for app in apps {
        let name = bold(&format!("{:names$}", app.name));
        match newer_release(app, registry) {
            Some(release) => say!("{name}  {:builds$} → {}", app.build, green(&release.build.to_string())),
            None => say!("{name}  {}", app.build),
        }
    }
}

fn newer_release<'a>(installed: &Installed, registry: &'a [App]) -> Option<&'a Release> {
    let release = registry.iter().find(|app| app.id == installed.id).map(|app| &app.release);
    release.filter(|release| release.build > installed.build && is_for_this_mac(release))
}

fn is_for_this_mac(release: &Release) -> bool {
    release.files.contains_key(&this_target())
}

fn no_such_app(name: &str, registry: &[App]) -> String {
    let ids: Vec<_> = registry.iter().map(|app| app.id.as_str()).collect();
    format!("There is no app \"{name}\". There are: {}.", ids.join(", "))
}

fn registry_or_complaint(places: &Places) -> Option<Vec<App>> {
    let reason = match RegistryClient::new(places.registry.clone()).apps() {
        Ok(Some(apps)) => return Some(apps),
        Ok(None) => {
            format!("The registry is newer than this kiln can read. To install a newer kiln:\n  {FIRST_INSTALL}")
        }
        Err(err) => format!("There is no telling what is newest: {err}."),
    };
    complain!("{reason}");
    None
}
