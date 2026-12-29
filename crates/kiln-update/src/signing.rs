//! Gives a downloaded Mac app the installed one's signature.
//!
//! macOS knows an app by its signature: what the user allowed one (its
//! Keychain items, its folders) holds for a new build only if that satisfies
//! the installed app's designated requirement. Builds come signed ad hoc, which
//! satisfies nobody's, so this Mac signs them again with the certificate the
//! installed app has.

use sha1::{Digest, Sha1};
use std::fs;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// The Mac's own programs for signatures
pub(crate) struct SigningTools {
    pub codesign: PathBuf,
    pub security: PathBuf,
    /// For each thing asked of them
    pub time_limit: Duration,
}

#[derive(Debug)]
pub(crate) enum SigningError {
    /// The new app's own signature says that it isn't whole
    Damaged(String),
    /// It may be fine, but this Mac can't give it the installed app's signature
    CannotSign(String),
}

/// What is signed of an installed app: a bundle as a whole; of any other
/// folder, its program
pub(crate) fn signed_code(folder: &Path, program: &Path) -> PathBuf {
    if folder.join("Contents/Info.plist").exists() {
        folder.into()
    } else {
        folder.join(program)
    }
}

impl SigningTools {
    pub fn new(time_limit: Duration) -> SigningTools {
        SigningTools { codesign: "/usr/bin/codesign".into(), security: "/usr/bin/security".into(), time_limit }
    }

    /// Make sure that `new` is whole and that to macOS it is the app that is
    /// `installed`, signing it again if it has to be. `scratch` is a folder
    /// that doesn't exist, on return either.
    pub fn sign_as_installed(&self, installed: &Path, new: &Path, scratch: &Path) -> Result<(), SigningError> {
        self.verify(new, None).map_err(SigningError::Damaged)?;
        self.sign(installed, new, scratch).map_err(SigningError::CannotSign)
    }

    /// Make sure that `new`, of which none is installed, is whole, and sign it
    /// with an Apple Development certificate if this Mac has one, so that to
    /// macOS its later builds are the same app
    pub fn sign_first_install(&self, new: &Path) -> Result<(), SigningError> {
        self.verify(new, None).map_err(SigningError::Damaged)?;
        let sign = || match self.identities("\"Apple Development: ")?.first() {
            Some(identity) => self.sign_with(identity, new).and_then(|()| self.verify(new, None)),
            None => Ok(()),
        };
        sign().map_err(SigningError::CannotSign)
    }

    fn sign(&self, installed: &Path, new: &Path, scratch: &Path) -> Result<(), String> {
        // Signed ad hoc, it is another app to macOS after every update anyway
        let Some(certificate) = self.certificate(installed, scratch)? else {
            return Ok(());
        };
        let mut requirements = self.codesign(&["--display", "--requirements", "-"], installed)?;
        requirements =
            designated_requirement(&requirements).ok_or("the installed app has no designated requirement")?;
        if self.verify(new, Some(&requirements)).is_ok() {
            return Ok(());
        }
        let mut identities = self.identities("")?;
        // The installed app's own first. After a renewal it is another one, which
        // the requirement tells from anyone else's.
        identities.sort_by_key(|identity| *identity != certificate);
        let mut reason = "there is no certificate on this Mac to sign it with".to_string();
        for identity in identities {
            let signed = self.sign_with(&identity, new).and_then(|()| self.verify(new, Some(&requirements)));
            match signed {
                Ok(()) => return Ok(()),
                Err(err) => reason = err,
            }
        }
        Err(reason)
    }

    /// Sign `app`, the code within it first. All of it keeps its identifiers,
    /// entitlements and flags.
    fn sign_with(&self, identity: &str, app: &Path) -> Result<(), String> {
        let keep = "--preserve-metadata=identifier,entitlements,flags";
        self.codesign(&["--force", "--deep", "--timestamp=none", keep, "--sign", identity], app).map(|_| ())
    }

    /// Is `app` signed and whole, and does it satisfy the requirement?
    fn verify(&self, app: &Path, requirement: Option<&str>) -> Result<(), String> {
        let requirement = requirement.map(|requirement| format!("--test-requirement={requirement}"));
        let options = ["--verify", "--deep", "--strict"].into_iter().chain(requirement.as_deref());
        self.codesign(&options.collect::<Vec<_>>(), app).map(|_| ())
    }

    /// The SHA-1 of the certificate `app` is signed with, as `codesign` and
    /// `security` name an identity (`None`: signed ad hoc)
    pub fn certificate(&self, app: &Path, scratch: &Path) -> Result<Option<String>, String> {
        fs::create_dir(scratch).map_err(|err| err.to_string())?;
        // Writes the chain as `0`, `1`, …: its own certificate is the first
        let extract = format!("--extract-certificates={}/", scratch.display());
        let certificate =
            self.codesign(&["--display", &extract], app).and_then(|_| match fs::read(scratch.join("0")) {
                Ok(certificate) => Ok(Some(format!("{:X}", Sha1::digest(certificate)))),
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(err.to_string()),
            });
        let _ = fs::remove_dir_all(scratch);
        certificate
    }

    /// The valid ones this Mac can sign code with, of those listed with `text`
    fn identities(&self, text: &str) -> Result<Vec<String>, String> {
        let mut security = Command::new(&self.security);
        let list = self.run(security.args(["find-identity", "-v", "-p", "codesigning"]))?;
        // `  1) <SHA-1> "<name>"`
        let sha1 = |line: &str| line.split_whitespace().nth(1).filter(|word| is_sha1(word)).map(str::to_string);
        Ok(list.lines().filter(|line| line.contains(text)).filter_map(sha1).collect())
    }

    fn codesign(&self, options: &[&str], app: &Path) -> Result<String, String> {
        self.run(Command::new(&self.codesign).args(options).arg(app))
    }

    /// What it printed, or what it complained of
    fn run(&self, command: &mut Command) -> Result<String, String> {
        let program = command.get_program().display().to_string();
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|err| format!("{program}: {err}"))?;
        let printed = read_all(child.stdout.take());
        let complaint = read_all(child.stderr.take());
        // `codesign` may be waiting for an answer to a question about the key
        let Some(status) = ended_within(&mut child, self.time_limit) else {
            // SAFETY: only sends a signal, to the group it was started in
            unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
            let _ = child.wait();
            return Err(format!("{program} was not done after {} seconds", self.time_limit.as_secs()));
        };
        if status.success() {
            return Ok(printed.join().unwrap_or_default());
        }
        let complaint = without_quoted(complaint.join().unwrap_or_default().trim());
        Err(if complaint.is_empty() { format!("{program} ended with {status}") } else { complaint })
    }
}

fn read_all(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.map(|mut pipe| pipe.read_to_end(&mut bytes));
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

fn ended_within(child: &mut Child, limit: Duration) -> Option<ExitStatus> {
    let give_up = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < give_up => std::thread::sleep(Duration::from_millis(10)),
            _ => return None,
        }
    }
}

/// `codesign` quotes a certificate's name, which has its owner's email address:
/// nothing for a log or a window
fn without_quoted(text: &str) -> String {
    text.split('"').enumerate().map(|(index, part)| if index % 2 == 0 { part } else { "\"…\"" }).collect()
}

fn is_sha1(word: &str) -> bool {
    word.len() == 40 && word.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The requirement `codesign --display --requirements -` prints, in the form
/// `--test-requirement` takes as text (`=` first). `# ` before it means it was
/// worked out, not written into the signature.
fn designated_requirement(output: &str) -> Option<String> {
    let line = |line: &str| Some(line.strip_prefix("# ").unwrap_or(line).strip_prefix("designated => ")?.to_string());
    output.lines().find_map(line).map(|requirement| format!("={requirement}"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A script in place of one of the Mac's programs
    pub fn script(path: &Path, body: &str) -> PathBuf {
        fs::write(path, format!("#!/bin/bash\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        path.into()
    }

    /// What to sign a test with: this Mac's own identity, if it has one that
    /// signs without asking
    pub fn identity() -> Option<String> {
        let tools = SigningTools::new(Duration::from_secs(20));
        let identity = tools.identities("").unwrap().into_iter().next();
        if identity.is_none() {
            eprintln!("skipped: this Mac has no identity to sign code with");
        }
        identity
    }

    /// `App.app` in `folder`: a program and a library, each signed ad hoc, the
    /// app with an entitlement and the hardened runtime
    pub fn write_app(folder: &Path, content: &str) -> PathBuf {
        let app = folder.join("App.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::create_dir_all(app.join("Contents/Frameworks")).unwrap();
        fs::create_dir_all(app.join("Contents/Resources")).unwrap();
        for file in ["MacOS/app", "Frameworks/library.dylib"] {
            // Any program will do, but the Mac's own are for a chip others aren't
            fs::copy(std::env::current_exe().unwrap(), app.join("Contents").join(file)).unwrap();
        }
        fs::write(app.join("Contents/Resources/content"), content).unwrap();
        let info = r#"<plist version="1.0"><dict><key>CFBundleExecutable</key><string>app</string>
            <key>CFBundleIdentifier</key><string>dev.kiln.SigningTest</string></dict></plist>"#;
        fs::write(app.join("Contents/Info.plist"), info).unwrap();
        let entitlements = folder.join("entitlements");
        let allow_jit =
            r#"<plist version="1.0"><dict><key>com.apple.security.cs.allow-jit</key><true/></dict></plist>"#;
        fs::write(&entitlements, allow_jit).unwrap();
        sign(&app.join("Contents/Frameworks/library.dylib"), &["--sign", "-", "--identifier", "a.library"]);
        let entitlements = entitlements.display().to_string();
        sign(&app, &["--sign", "-", "--options", "runtime", "--entitlements", &entitlements]);
        app
    }

    pub fn sign(code: &Path, options: &[&str]) {
        let output = Command::new("codesign").arg("--force").args(options).arg(code).output().unwrap();
        assert!(output.status.success(), "{}", without_quoted(&String::from_utf8_lossy(&output.stderr)));
    }

    fn describe(code: &Path) -> String {
        let output = Command::new("codesign").args(["-dvv", "--entitlements", "-"]).arg(code).output().unwrap();
        String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned()
    }

    struct Fixture {
        dir: tempfile::TempDir,
        installed: PathBuf,
        new: PathBuf,
        tools: SigningTools,
    }

    impl Fixture {
        fn new() -> Fixture {
            let dir = tempfile::tempdir().unwrap();
            for folder in ["old", "new"] {
                fs::create_dir(dir.path().join(folder)).unwrap();
            }
            let installed = write_app(&dir.path().join("old"), "old");
            let new = write_app(&dir.path().join("new"), "new");
            Fixture { dir, installed, new, tools: SigningTools::new(Duration::from_secs(20)) }
        }

        /// With the installed app signed by `identity`
        fn signed_with(identity: &str) -> Fixture {
            let fixture = Fixture::new();
            sign(&fixture.installed, &["--deep", "--sign", identity]);
            fixture
        }

        fn sign_as_installed(&self) -> Result<(), SigningError> {
            let scratch = self.dir.path().join("scratch");
            let result = self.tools.sign_as_installed(&self.installed, &self.new, &scratch);
            assert!(!scratch.exists());
            result
        }

        fn cannot_sign(&self) -> String {
            match self.sign_as_installed() {
                Err(SigningError::CannotSign(reason)) => reason,
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_new_app_gets_the_installed_ones_signature_and_keeps_the_rest() {
        let Some(identity) = identity() else { return };
        let fixture = Fixture::signed_with(&identity);
        fixture.sign_as_installed().unwrap();
        // To macOS it is the same app
        let requirement = fixture.tools.codesign(&["--display", "--requirements", "-"], &fixture.installed).unwrap();
        let requirement = designated_requirement(&requirement).unwrap();
        fixture.tools.verify(&fixture.new, Some(&requirement)).unwrap();
        let app = describe(&fixture.new);
        assert!(app.contains("Identifier=dev.kiln.SigningTest\n"));
        assert!(app.contains("flags=0x10000(runtime)") && app.contains("com.apple.security.cs.allow-jit"));
        let library = describe(&fixture.new.join("Contents/Frameworks/library.dylib"));
        assert!(library.contains("Identifier=a.library\n") && library.contains("flags=0x0(none)"));
        assert!(library.contains("Authority=") && !library.contains("allow-jit"));
    }

    #[test]
    fn one_that_already_is_the_same_app_to_macos_is_left_alone() {
        let Some(identity) = identity() else { return };
        let mut fixture = Fixture::signed_with(&identity);
        sign(&fixture.new, &["--deep", "--sign", &identity]);
        let signature = fixture.new.join("Contents/_CodeSignature/CodeResources");
        let program = fixture.new.join("Contents/MacOS/app");
        let before = (fs::read(&signature).unwrap(), fs::read(&program).unwrap());
        // It isn't even asked which identities there are
        fixture.tools.security = "/nowhere".into();
        fixture.sign_as_installed().unwrap();
        assert!(before == (fs::read(&signature).unwrap(), fs::read(&program).unwrap()));
    }

    #[test]
    fn an_installed_app_signed_ad_hoc_takes_a_new_one_that_is_too() {
        let mut fixture = Fixture::new();
        fixture.tools.security = "/nowhere".into();
        fixture.sign_as_installed().unwrap();
        assert!(describe(&fixture.new).contains("Signature=adhoc"));
    }

    #[test]
    fn an_app_that_is_not_whole_is_damaged_however_the_installed_one_is_signed() {
        let fixture = Fixture::new();
        fs::write(fixture.new.join("Contents/Resources/content"), "altered").unwrap();
        let damaged = |reason: &str| {
            let result = fixture.sign_as_installed();
            assert!(matches!(&result, Err(SigningError::Damaged(said)) if said.contains(reason)), "{result:?}");
        };
        damaged("a sealed resource is missing or invalid");
        let removed = Command::new("codesign").arg("--remove-signature").arg(&fixture.new).status().unwrap();
        assert!(removed.success());
        damaged("not signed at all");
    }

    #[test]
    fn another_app_does_not_become_the_installed_one() {
        let Some(identity) = identity() else { return };
        let fixture = Fixture::signed_with(&identity);
        sign(&fixture.new, &["--sign", "-", "--identifier", "dev.kiln.Another"]);
        let reason = fixture.cannot_sign();
        assert!(reason.contains("failed to satisfy specified code requirement"), "{reason}");
    }

    #[test]
    fn a_mac_that_cannot_sign_says_why() {
        let Some(identity) = identity() else { return };
        let mut fixture = Fixture::signed_with(&identity);
        let tool = |name: &str, body: &str| script(&fixture.dir.path().join(name), body);

        let no_identity = tool("no-identity", "echo '     0 valid identities found'");
        let refuses = "[[ $* == *--sign* ]] && { echo 'x: \"Someone: a@b.c\" errSecInternalComponent' >&2; exit 1; }
            exec /usr/bin/codesign \"$@\"";
        let refuses = tool("refuses", refuses);
        let asks = tool("asks", "[[ $* == *--sign* ]] && { sleep 60; exit; }\nexec /usr/bin/codesign \"$@\"");

        let security = std::mem::replace(&mut fixture.tools.security, no_identity);
        assert_eq!(fixture.cannot_sign(), "there is no certificate on this Mac to sign it with");
        fixture.tools.security = security;
        fixture.tools.codesign = refuses;
        assert_eq!(fixture.cannot_sign(), "x: \"…\" errSecInternalComponent");
        // As when the Keychain asks whether it may use the key, and nobody answers
        fixture.tools.codesign = asks;
        fixture.tools.time_limit = Duration::from_secs(1);
        let started = Instant::now();
        let reason = fixture.cannot_sign();
        assert!(reason.ends_with("was not done after 1 seconds"), "{reason}");
        assert!(started.elapsed() < Duration::from_secs(20));
        // And once it can
        fixture.tools = SigningTools::new(Duration::from_secs(20));
        fixture.sign_as_installed().unwrap();
    }

    /// With stand-ins for the Mac's programs: which certificate is used isn't
    /// left to those of whoever runs the tests
    #[test]
    fn a_first_install_is_signed_with_an_apple_development_certificate_or_not_at_all() {
        let mut fixture = Fixture::new();
        let tool = |name: &str, body: &str| script(&fixture.dir.path().join(name), body);
        let (other, development) = ("0".repeat(40), "D".repeat(40));
        let other = format!("echo '  1) {other} \"Developer ID Application: Someone\"'");
        let both = tool("both", &format!("{other}\necho '  2) {development} \"Apple Development: Someone\"'"));
        let without = tool("without", &other);
        let asked = fixture.dir.path().join("asked");
        let codesign = tool("codesign", &format!("echo \"$*\" >> '{}'", asked.display()));
        let refuses = tool("refuses", "[[ $* != *--sign* ]] || { echo 'the key is locked' >&2; exit 1; }");

        fixture.tools.codesign = codesign;
        fixture.tools.security = without;
        fixture.tools.sign_first_install(&fixture.new).unwrap();
        assert!(!fs::read_to_string(&asked).unwrap().contains("--sign"), "it stays signed ad hoc");
        fixture.tools.security = both;
        fixture.tools.sign_first_install(&fixture.new).unwrap();
        assert!(fs::read_to_string(&asked).unwrap().contains(&format!("--sign {development} ")));
        // With a certificate that can't be used now, it isn't installed as another app than later ones
        fixture.tools.codesign = refuses;
        let result = fixture.tools.sign_first_install(&fixture.new);
        assert!(matches!(&result, Err(SigningError::CannotSign(why)) if why == "the key is locked"), "{result:?}");
    }

    /// After a renewal: the installed app's certificate is gone, and of those
    /// there are the second one will do
    #[test]
    fn any_identity_that_satisfies_the_requirement_will_do() {
        let Some(identity) = identity() else { return };
        let mut fixture = Fixture::signed_with(&identity);
        let list = format!("echo '  1) {} \"Another\"'; echo '  2) {identity} \"Renewed\"'", "0".repeat(40));
        fixture.tools.security = script(&fixture.dir.path().join("security"), &list);
        assert_eq!(fixture.tools.identities("").unwrap().len(), 2);
        // Not found by its certificate: that is what `certificate` answers for another one
        let codesign = "for option; do [[ $option == --extract-certificates=* ]] && { \
            echo other > \"${option#*=}0\"; exit; }; done\nexec /usr/bin/codesign \"$@\"";
        fixture.tools.codesign = script(&fixture.dir.path().join("codesign"), codesign);
        fixture.sign_as_installed().unwrap();
    }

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
