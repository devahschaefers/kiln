# Sign local builds of Markify and Flint

Use the same Apple Development identity to sign every rebuild of both apps. You
can keep using the command line tools to compile and sign the apps once Xcode has
created the identity.

## Create the free Apple Development identity

1. Install and open a [compatible copy of Xcode](https://developer.apple.com/xcode/resources/).
   Complete first-launch setup. Skip optional simulator downloads.
2. In **Xcode > Settings > Accounts**, click **+** and add your Apple Account.
   Complete two-factor authentication in Xcode. Select your **Personal Team**.
3. Click **Manage Certificates**, then **+ > Apple Development**. If the team
   isn't ready to issue a certificate, create an empty macOS App project, enable
   **Automatically manage signing**, and select your Personal Team under
   **Signing & Capabilities**. Return to **Manage Certificates** to check the
   identity after Xcode finishes. Neither Rust project needs an Xcode project.
4. In Terminal, run `security find-identity -v -p codesigning`. Check that
   `Apple Development: …` appears. An identity includes a private key, so a
   downloaded `.cer` alone does not count.
5. In each repo, run `script/app --bundle-only`. Expect
   `==> sign (Apple Development)`. Inspect `Markify.app` and
   `Flint.app`, where the last line says they are, with `codesign -dvv` and `codesign -d -r-`. Both
   should show the same `TeamIdentifier` and keep their own bundle identifiers.
6. When ready to replace the installed apps, run `script/app` in each repo. On
   first use, regrant any permissions macOS requests and choose **Always Allow**
   for the app's Keychain access. Grants from an ad-hoc or self-signed build do
   not necessarily carry over to the Apple-signed build.

Apple manages free Personal Team certificates in Xcode. The command line tools
can't issue one. If you already belong to a paid team with access to Certificates,
Identifiers & Profiles, you can submit a CSR in the web portal and import the
result without Xcode. That isn't the free Personal Team route. See [Apple's
account guide](https://developer.apple.com/help/account/basics/about-your-developer-account/),
[certificate setup](https://developer.apple.com/documentation/xcode/sharing-your-teams-signing-certificates),
and [portal access requirements](https://developer.apple.com/help/account/access/resolving-access-issues/).

## If codesign asks for its private key

On the first build, choose **Always Allow** if macOS asks whether `codesign`
may use the Apple Development private key. This prompt is for the build tool,
separate from the app's access to its own Keychain items.

If the build tool still prompts on every build, look up the exact **private key**
label in Keychain Access. Expand the Apple Development certificate under **login
> My Certificates** to find its key. Use this Terminal command only if the label
identifies one private signing key in the login keychain. It updates that key's
partition list and asks for your login keychain password without echoing it.

```bash
/bin/bash <<'BASH'
set +x
set -eu
IFS= read -r -p 'Exact private key label: ' signing_key_label </dev/tty
[[ -n "$signing_key_label" ]] || exit 1
IFS= read -rs -p 'Login keychain password: ' signing_keychain_password </dev/tty
printf '\n' >/dev/tty
/usr/bin/security set-key-partition-list -S apple-tool:,apple: -t private -s \
  -l "$signing_key_label" -k "$signing_keychain_password" \
  "$HOME/Library/Keychains/login.keychain-db" >/dev/null
BASH
```

## Use or remove the local fallback

Run `script/local-code-signing` from Markify once to create **Devah Local Code
Signing**. It does nothing if the keychain already exists. Keep this identity
between builds. Creating a new certificate changes the designated requirement.

The script imports one key into a dedicated keychain file readable only by your
account. The dedicated keychain uses an empty password for unattended signing.
The setup configures signing access for that key without changing your login
keychain or adding a trusted root. This identity is for local development. It
stabilizes the designated requirement, but it does not provide an Apple Team ID.
Keychain partitions that use the build's code hash can still prompt, and the
fallback doesn't give Gatekeeper trust. See [Apple's Keychain partition
implementation](https://github.com/apple-oss-distributions/Security/blob/main/securityd/src/clientid.cpp)
and [macOS Code Signing In Depth](https://developer.apple.com/library/archive/technotes/tn2206/_index.html).

To remove the local identity after switching to Apple Development, run
`security delete-keychain "$HOME/Library/Keychains/devah-local-code-signing.keychain-db"`.
This removes the fallback identity, including its private key.

## Override signing for a build

Every build is signed by Kiln's `script/macos-sign`, which uses `KILN_SIGN_IDENTITY`
first (`script/app` puts `MARKIFY_SIGN_IDENTITY` or `FLINT_SIGN_IDENTITY` in its place
when it isn't set), then a valid Apple Development identity, then Devah Local Code
Signing, and finally ad hoc. If several Apple identities are present, set
`KILN_SIGN_IDENTITY` to a certificate hash reported by
`security find-identity -v -p codesigning` to pin every app.

`--bundle-only` signs the same way. Set the override to `-` to force ad-hoc signing, as
the releases on GitHub do: the updater then signs each new build with the certificate
the installed app has (Kiln's `docs/updates.md`).
