//! Is a new macOS bundle from whoever signed the installed one?

use std::path::Path;
use std::process::Command;

const CODESIGN: &str = "/usr/bin/codesign";

/// Check that `new` is signed, whole, and satisfies the designated requirement
/// of `installed`. An ad-hoc signature's requirement names that very build, so
/// an app signed that way never updates.
pub(crate) fn check(installed: &Path, new: &Path) -> Result<(), String> {
    let output = run(Command::new(CODESIGN).args(["--display", "--requirements", "-"]).arg(installed))?;
    let requirement =
        designated_requirement(&output).ok_or_else(|| "the installed app has no signature to compare".to_string())?;
    run(Command::new(CODESIGN)
        .args(["--verify", "--deep", "--strict"])
        .arg(format!("--test-requirement={requirement}"))
        .arg(new))?;
    Ok(())
}

/// The requirement `codesign --display --requirements -` prints, in the form
/// `--test-requirement` takes as text (`=` first). `# ` before it means it was
/// worked out, not written into the signature.
fn designated_requirement(output: &str) -> Option<String> {
    let line = |line: &str| Some(line.strip_prefix("# ").unwrap_or(line).strip_prefix("designated => ")?.to_string());
    output.lines().find_map(line).map(|requirement| format!("={requirement}"))
}

/// What it printed, or what it complained of
fn run(command: &mut Command) -> Result<String, String> {
    let output = command.output().map_err(|err| format!("{CODESIGN}: {err}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::designated_requirement;

    #[test]
    fn the_requirement_is_found_written_or_worked_out() {
        let requirement = r#"identifier "dev.kiln.Folio" and certificate leaf = H"ab12""#;
        for start in ["designated => ", "# designated => "] {
            let output = format!("host => identifier x\n{start}{requirement}\n");
            assert_eq!(designated_requirement(&output), Some(format!("={requirement}")));
        }
        assert_eq!(designated_requirement("Executable=/x\n"), None);
    }
}
