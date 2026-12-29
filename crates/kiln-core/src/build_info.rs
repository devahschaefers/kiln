//! What a program says of itself when asked with `--build-info`: which build of
//! which app it is, and which data it can read. Whoever publishes a build asks
//! the program itself, so what is published can't differ from what the code does.

use std::fmt;

/// Asks a program for its [`BuildInfo`], as JSON
pub const ARGUMENT: &str = "--build-info";

/// The same JSON in a file of the installed app, written when it is bundled:
/// in a Mac app's `Contents/Resources`, else beside the program. A build from
/// before `--build-info` would just open if it were asked.
pub const FILE_NAME: &str = "build-info.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildInfo {
    /// The app's id in the registry
    pub app: &'static str,
    /// Counts up from one release to the next (`None`: a development build)
    pub build: Option<u64>,
    /// For people
    pub version: &'static str,
    /// The shape of the data this build writes
    pub data_version: u32,
    /// The oldest shape of data it can bring up to date
    pub oldest_data_version: u32,
}

impl BuildInfo {
    /// Answer `--build-info` if that is what this program was started with:
    /// whether it was, and the program should end. Call it before anything
    /// else in `main`.
    pub fn print_if_asked(&self) -> bool {
        let asked = std::env::args_os().nth(1).is_some_and(|argument| argument == ARGUMENT);
        if asked {
            println!("{self}");
        }
        asked
    }
}

/// As JSON. The texts are an app's own id and version, with nothing to escape.
impl fmt::Display for BuildInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let BuildInfo { app, version, data_version, oldest_data_version, .. } = self;
        let build = self.build.map_or("null".to_string(), |build| build.to_string());
        write!(
            f,
            r#"{{"app":"{app}","build":{build},"version":"{version}","data_version":{data_version},"oldest_data_version":{oldest_data_version}}}"#
        )
    }
}

/// The build number in `KILN_BUILD_NUMBER`, as an app's `script/app` sets it when it
/// compiles: `build_number(option_env!("KILN_BUILD_NUMBER"))`. Anything but a number
/// there is a mistake that ends the program.
pub fn build_number(kiln_build: Option<&str>) -> Option<u64> {
    kiln_build.map(|number| number.parse().expect("KILN_BUILD_NUMBER is a number"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_json() {
        let info = BuildInfo {
            app: "notes",
            build: build_number(Some("1160")),
            version: "0.1.0",
            data_version: 6,
            oldest_data_version: 1,
        };
        let json = r#"{"app":"notes","build":1160,"version":"0.1.0","data_version":6,"oldest_data_version":1}"#;
        assert_eq!(info.to_string(), json);
        assert!(BuildInfo { build: build_number(None), ..info }.to_string().contains(r#""build":null"#));
    }
}
