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
    // Its private key is the secret KILN_REGISTRY_PRIVATE_KEY on GitHub
    public_key: Cow::Borrowed("uh2GZfxyL7MIlrhKqZu8/bwyoJy3yjVq1xPYTLHoGxc="),
};

impl Registry {
    pub fn new(address: impl Into<String>, public_key: impl Into<String>) -> Registry {
        Registry { address: Cow::Owned(address.into()), public_key: Cow::Owned(public_key.into()) }
    }
}
