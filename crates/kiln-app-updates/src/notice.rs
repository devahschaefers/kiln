//! What an app says about its updates, in one line.

/// Something about updates the user should hear of once
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateNotice {
    /// The newer build didn't come up, so the one before it is back
    Failed,
    /// A newer build is here, but this Mac can't sign it as the installed app is
    CannotSign,
    /// The restart into the newer build couldn't be started
    CannotRestart,
}

impl UpdateNotice {
    /// The line to show, in an app of that name
    pub fn text(self, app_name: &str) -> String {
        match self {
            UpdateNotice::Failed => format!("The update didn't work, so {app_name} is back on the build it was."),
            UpdateNotice::CannotSign => format!("{app_name} has an update, but this Mac can't sign it."),
            UpdateNotice::CannotRestart => format!("{app_name} couldn't start the update, so nothing was changed."),
        }
    }
}
