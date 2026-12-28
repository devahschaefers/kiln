use std::fmt;
use std::io;

/// Why the registry couldn't be read or changed
#[derive(Debug)]
pub enum RegistryError {
    /// The registry, or a file it should have, isn't there
    Missing(String),
    /// The server answered with this status
    Status {
        url: String,
        status: u16,
    },
    /// The server couldn't be reached
    Network(kiln_net::Error),
    /// A file isn't what a registry holds
    Malformed {
        file: String,
        reason: String,
    },
    /// The registry's key didn't sign this file, or it was changed since
    NotSignedByRegistry {
        file: String,
    },
    /// What was given as a key isn't one. Never holds the key itself.
    BadKey(String),
    /// What was asked to be published isn't allowed
    Refused(String),
    Io(io::Error),
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryError::Missing(what) => write!(f, "{what} is not in the registry"),
            RegistryError::Status { url, status } => write!(f, "{url} answered {status}"),
            RegistryError::Network(err) => write!(f, "cannot reach the registry: {err}"),
            RegistryError::Malformed { file, reason } => write!(f, "{file} makes no sense: {reason}"),
            RegistryError::NotSignedByRegistry { file } => write!(f, "{file} is not signed with the registry's key"),
            RegistryError::BadKey(reason) => f.write_str(reason),
            RegistryError::Refused(reason) => f.write_str(reason),
            RegistryError::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for RegistryError {}

impl From<io::Error> for RegistryError {
    fn from(err: io::Error) -> Self {
        RegistryError::Io(err)
    }
}

impl From<kiln_net::Error> for RegistryError {
    fn from(err: kiln_net::Error) -> Self {
        RegistryError::Network(err)
    }
}
