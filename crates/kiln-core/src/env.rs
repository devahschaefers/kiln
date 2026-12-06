//! Reading the environment variables apps use as switches and settings.
//!
//! Two rules, because the apps need both:
//! - a **switch** ([`flag`], [`value`], [`parse`]) is on when it is set, not
//!   empty and not `"0"`, so `X=0` and `X=` both turn it off;
//! - a **setting** ([`non_empty`], [`path`]) is any non-empty value, `"0"`
//!   included (a file called `0` is still a file).
//!
//! A value that isn't valid Unicode reads as unset, except through [`path`].

use std::path::PathBuf;
use std::str::FromStr;

/// Is the switch `name` on: set, not empty and not `"0"`?
pub fn flag(name: &str) -> bool {
    value(name).is_some()
}

/// The switch `name`'s value when it is on (see [`flag`])
pub fn value(name: &str) -> Option<String> {
    switch(std::env::var(name).ok())
}

/// The switch `name`'s value parsed as `T`, when it is on and parses
pub fn parse<T: FromStr>(name: &str) -> Option<T> {
    value(name)?.parse().ok()
}

/// The setting `name`, when set and not empty
pub fn non_empty(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The setting `name` as a path, when set and not empty (any bytes)
pub fn path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn switch(v: Option<String>) -> Option<String> {
    v.filter(|v| !v.is_empty() && v != "0")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each test owns its variable names, so tests running in parallel don't
    // see each other's values.
    fn with(name: &str, v: Option<&str>, f: impl FnOnce()) {
        match v {
            Some(v) => std::env::set_var(name, v),
            None => std::env::remove_var(name),
        }
        f();
        std::env::remove_var(name);
    }

    #[test]
    fn a_switch_is_on_unless_unset_empty_or_zero() {
        let n = "KILN_CORE_TEST_SWITCH";
        with(n, None, || assert!(!flag(n)));
        with(n, Some(""), || assert!(!flag(n)));
        with(n, Some("0"), || assert!(!flag(n)));
        with(n, Some("1"), || assert!(flag(n)));
        with(n, Some("yes"), || assert_eq!(value(n).as_deref(), Some("yes")));
        with(n, Some("00"), || assert!(flag(n)));
    }

    #[test]
    fn parse_reads_an_on_switch() {
        let n = "KILN_CORE_TEST_PARSE";
        with(n, Some("250"), || assert_eq!(parse::<u64>(n), Some(250)));
        with(n, Some("0"), || assert_eq!(parse::<u64>(n), None));
        with(n, Some("soon"), || assert_eq!(parse::<u64>(n), None));
    }

    #[test]
    fn a_setting_is_any_non_empty_value() {
        let n = "KILN_CORE_TEST_SETTING";
        with(n, None, || assert_eq!(non_empty(n), None));
        with(n, Some(""), || assert_eq!(path(n), None));
        with(n, Some("0"), || assert_eq!(non_empty(n).as_deref(), Some("0")));
        with(n, Some("/tmp/demo.db"), || assert_eq!(path(n), Some(PathBuf::from("/tmp/demo.db"))));
    }
}
