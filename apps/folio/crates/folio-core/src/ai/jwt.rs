//! Checking an OpenID Connect ID token, as Sign in with ChatGPT requires before its identity is
//! trusted (/siwc/token-sharing-open-source/sign-in, step 4; the signature check follows
//! /siwc/website, step 6): an RS256 signature by a key in the issuer's published JWKS (matched by
//! `kid`), the issuer, the audience (the issued client id), the expiry and issue time (5 seconds'
//! leeway), the nonce sent with this attempt, and a subject.
//!
//! ring does the RSA (PKCS#1 v1.5, SHA-256, 2048 to 8192 bits); nothing else is trusted until
//! the signature is.

use base64::Engine;
use serde_json::Value;

/// Clock leeway, seconds (as OpenAI's examples allow)
pub const LEEWAY: u64 = 5;

/// The claims Folio uses from a checked ID token
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// The account's stable, opaque id
    pub subject: String,
    pub email: String,
    pub name: String,
}

fn b64(s: &str) -> Result<Vec<u8>, String> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).map_err(|_| "it isn't base64url".to_string())
}

fn json_part(s: &str, what: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_slice(&b64(s).map_err(|e| format!("its {what} is damaged ({e})"))?).map_err(|_| format!("its {what} isn't JSON"))?;
    if v.is_object() {
        Ok(v)
    } else {
        Err(format!("its {what} isn't an object"))
    }
}

/// The token's claims, without checking anything (for tests and for reading claims of a token
/// already checked)
pub fn claims_unchecked(token: &str) -> Option<Value> {
    json_part(token.split('.').nth(1)?, "payload").ok()
}

/// Check `token` as described above; `now` in Unix seconds. Ok: who it names. Err: why not, in
/// a few words (never the token).
/// The token is for this client: `aud` names it, and when `aud` names others too, `azp` says it
/// was issued to this one (OpenID Connect Core 3.1.3.7, steps 3 to 5); an `azp` present must be it
fn audience_ok(c: &Value, client: &str) -> bool {
    let azp = &c["azp"];
    if !azp.is_null() && azp.as_str() != Some(client) {
        return false;
    }
    match &c["aud"] {
        Value::String(a) => a == client,
        Value::Array(a) if a.len() == 1 => a[0].as_str() == Some(client),
        Value::Array(a) => a.iter().any(|x| x.as_str() == Some(client)) && azp.as_str() == Some(client),
        _ => false,
    }
}

pub fn verify(token: &str, jwks: &Value, issuer: &str, audience: &str, nonce: &str, now: u64) -> Result<Identity, String> {
    let parts: Vec<&str> = token.split('.').collect();
    let [h, p, s] = parts[..] else { return Err("it isn't a signed JWT".into()) };
    let header = json_part(h, "header")?;
    if header["alg"].as_str() != Some("RS256") {
        return Err(format!("it is signed with {}, not RS256", header["alg"].as_str().unwrap_or("nothing")));
    }
    let kid = header["kid"].as_str().filter(|k| !k.trim().is_empty()).ok_or("it names no signing key")?;
    let key = jwks["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|k| {
            k["kid"].as_str() == Some(kid)
                && k["kty"].as_str() == Some("RSA")
                && k["alg"].as_str().is_none_or(|a| a == "RS256")
                && k["use"].as_str().is_none_or(|u| u == "sig")
        })
        .ok_or("its signing key isn't one the issuer publishes")?;
    let (n, e) = match (key["n"].as_str(), key["e"].as_str()) {
        (Some(n), Some(e)) => (b64(n)?, b64(e)?),
        _ => return Err("the issuer's key is incomplete".into()),
    };
    let sig = b64(s).map_err(|_| "its signature is damaged".to_string())?;
    let signed = &token[..h.len() + 1 + p.len()];
    ring::signature::RsaPublicKeyComponents { n: &n, e: &e }
        .verify(&ring::signature::RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &sig)
        .map_err(|_| "its signature doesn't match the issuer's key".to_string())?;

    let c = json_part(p, "payload")?;
    if c["iss"].as_str() != Some(issuer) {
        return Err("it comes from another issuer".into());
    }
    if !audience_ok(&c, audience) {
        return Err("it was issued to another client".into());
    }
    let exp = c["exp"].as_u64().ok_or("it has no expiry")?;
    if exp + LEEWAY <= now {
        return Err("it has expired".into());
    }
    let iat = c["iat"].as_u64().ok_or("it has no issue time")?;
    if iat > now + LEEWAY {
        return Err("it was issued in the future (is this computer's clock right?)".into());
    }
    if c["nonce"].as_str() != Some(nonce) {
        return Err("its nonce isn't this sign-in's".into());
    }
    let subject = c["sub"].as_str().filter(|s| !s.trim().is_empty()).ok_or("it names no account")?.to_string();
    if let Some(sid) = c.get("sid") {
        if sid.as_str().is_none_or(|s| s.trim().is_empty()) {
            return Err("its session id is invalid".into());
        }
    }
    let text = |k: &str| c[k].as_str().unwrap_or("").trim().to_string();
    Ok(Identity { subject, email: text("email"), name: text("name") })
}

#[cfg(test)]
mod tests {
    //! The tokens below were signed once, for these tests, with throwaway 2048-bit keys that
    //! were then deleted (only the public half of the first is here): iss
    //! `http://127.0.0.1:1/issuer`, aud `oaiapp_test`, nonce `n-123`, iat 1800000000, exp
    //! 4100000000, sub `user-1`, email `reader@example.com`, name `Rea Der`.
    use super::*;
    use serde_json::json;

    const ISS: &str = "http://127.0.0.1:1/issuer";
    const NOW: u64 = 1_800_000_100;
    include!("../../tests/data/jwt_fixtures.rs");

    fn jwks() -> Value {
        json!({"keys": [{"kty": "RSA", "kid": "test-key", "use": "sig", "alg": "RS256", "n": N, "e": E}]})
    }

    #[test]
    fn a_good_token_names_its_account() {
        let who = verify(GOOD, &jwks(), ISS, "oaiapp_test", "n-123", NOW).unwrap();
        assert_eq!(who, Identity { subject: "user-1".into(), email: "reader@example.com".into(), name: "Rea Der".into() });
        // Within the leeway either side
        assert!(verify(GOOD, &jwks(), ISS, "oaiapp_test", "n-123", 1_800_000_000 - 4).is_ok());
        assert!(verify(GOOD, &jwks(), ISS, "oaiapp_test", "n-123", 4_100_000_004).is_ok());
    }

    #[test]
    fn the_audience_is_this_client_alone_or_named_by_azp() {
        use serde_json::json;
        let ok = |c: Value| audience_ok(&c, "me");
        assert!(ok(json!({"aud": "me"})));
        assert!(ok(json!({"aud": ["me"]})));
        assert!(ok(json!({"aud": ["me", "other"], "azp": "me"})));
        assert!(!ok(json!({"aud": ["me", "other"]})), "several audiences need azp");
        assert!(!ok(json!({"aud": ["me", "other"], "azp": "other"})));
        assert!(!ok(json!({"aud": "me", "azp": "other"})), "an azp present must be this client");
        assert!(!ok(json!({"aud": "other"})) && !ok(json!({"aud": []})) && !ok(json!({})));
    }

    #[test]
    fn anything_off_is_refused_and_says_why() {
        let no = |t: &str, iss: &str, aud: &str, nonce: &str, now: u64| verify(t, &jwks(), iss, aud, nonce, now).unwrap_err();
        assert!(no(GOOD, ISS, "oaiapp_other", "n-123", NOW).contains("another client"));
        assert!(no(GOOD, "https://auth.openai.com", "oaiapp_test", "n-123", NOW).contains("another issuer"));
        assert!(no(GOOD, ISS, "oaiapp_test", "n-999", NOW).contains("nonce"));
        assert!(no(GOOD, ISS, "oaiapp_test", "n-123", 4_100_000_005).contains("expired"));
        assert!(no(GOOD, ISS, "oaiapp_test", "n-123", 1_799_999_990).contains("future"));
        assert!(no(OTHER_KEY, ISS, "oaiapp_test", "n-123", NOW).contains("signature"));
        // The payload changed after signing (the email swapped)
        let parts: Vec<&str> = GOOD.split('.').collect();
        let mut c = claims_unchecked(GOOD).unwrap();
        c["email"] = json!("attacker@example.com");
        let forged = format!("{}.{}.{}", parts[0], base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(c.to_string()), parts[2]);
        assert!(no(&forged, ISS, "oaiapp_test", "n-123", NOW).contains("signature"));
        // alg "none", and a key id the issuer doesn't publish
        let none = format!("{}.{}.", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(r#"{"alg":"none","kid":"test-key"}"#), parts[1]);
        assert!(no(&none, ISS, "oaiapp_test", "n-123", NOW).contains("not RS256"));
        let other_kid = format!("{}.{}.{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","kid":"elsewhere"}"#), parts[1], parts[2]);
        assert!(no(&other_kid, ISS, "oaiapp_test", "n-123", NOW).contains("isn't one the issuer publishes"));
        assert!(no("abc", ISS, "oaiapp_test", "n-123", NOW).contains("isn't a signed JWT"));
        // A key published for encryption, not signing, isn't used
        let enc = json!({"keys": [{"kty": "RSA", "kid": "test-key", "use": "enc", "n": N, "e": E}]});
        assert!(verify(GOOD, &enc, ISS, "oaiapp_test", "n-123", NOW).is_err());
    }
}
