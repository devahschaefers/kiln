use std::borrow::Cow;

/// Where a registry is, and the key that has to have signed what it says
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registry {
    /// What its `apps.json` is under: `https://example.org/apps`, or a folder
    /// on this machine
    pub address: Cow<'static, str>,
    /// As `kiln-registry make-key-pair` prints it
    pub public_key: Cow<'static, str>,
}

/// Kiln's own apps. GitHub leads this address to the release marked as latest.
pub const KILN_REGISTRY: Registry = Registry {
    address: Cow::Borrowed("https://github.com/devahschaefers/kiln/releases/latest/download"),
    // PLACEHOLDER: put the public key here that `kiln-registry make-key-pair`
    // prints. Until then nothing can be read or published.
    public_key: Cow::Borrowed("PLACEHOLDER"),
};

impl Registry {
    pub fn new(address: impl Into<String>, public_key: impl Into<String>) -> Registry {
        Registry { address: Cow::Owned(address.into()), public_key: Cow::Owned(public_key.into()) }
    }
}
