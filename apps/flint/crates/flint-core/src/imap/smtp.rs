//! Outgoing mail over SMTP (lettre on tokio + rustls). Errors map onto the
//! outbox's statuses: 0 connection trouble and 503 for 4xx replies (both
//! retried), 401 for rejected credentials, 400 for other permanent refusals.

use super::config::{ImapConfig, Security};
use crate::google::gmail::{GResult, GmailError};
use lettre::address::Envelope;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use std::time::Duration;

const SMTP_TIMEOUT: Duration = Duration::from_secs(60);

fn map_err(e: lettre::transport::smtp::Error) -> GmailError {
    let code = e.status().map(|c| c.to_string());
    let status = match code.as_deref() {
        Some("535" | "534" | "530") => 401,
        _ if e.is_transient() => 503,
        _ if e.is_permanent() => 400,
        _ => 0,
    };
    GmailError::new(status, format!("SMTP: {e}"))
}

fn transport(cfg: &ImapConfig, password: &str) -> GResult<AsyncSmtpTransport<Tokio1Executor>> {
    let params = || TlsParameters::new(cfg.smtp_host.clone()).map_err(|e| GmailError::new(0, format!("SMTP TLS setup: {e}")));
    let tls = match cfg.smtp_security {
        Security::Tls => Tls::Wrapper(params()?),
        Security::StartTls => Tls::Required(params()?),
        Security::Plain => Tls::None,
    };
    Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(cfg.smtp_host.clone())
        .port(cfg.smtp_port)
        .tls(tls)
        .credentials(Credentials::new(cfg.smtp_username.clone(), password.to_string()))
        .timeout(Some(SMTP_TIMEOUT))
        .build())
}

/// Connect, (STARTTLS,) authenticate, NOOP
pub async fn check_login(cfg: &ImapConfig, password: &str) -> GResult<()> {
    let ok = transport(cfg, password)?.test_connection().await.map_err(map_err)?;
    if ok {
        Ok(())
    } else {
        Err(GmailError::new(0, format!("SMTP: {} did not answer", cfg.smtp_host)))
    }
}

/// Hand a built message to the server for these recipients
pub async fn send(cfg: &ImapConfig, password: &str, recipients: &[String], raw: &[u8]) -> GResult<()> {
    let bad = |a: &str| GmailError::new(400, format!("Not a valid email address: {a}"));
    let from: Address = cfg.email.parse().map_err(|_| bad(&cfg.email))?;
    let to = recipients.iter().map(|r| r.parse::<Address>().map_err(|_| bad(r))).collect::<GResult<Vec<_>>>()?;
    if to.is_empty() {
        return Err(GmailError::new(400, "The message has no recipients"));
    }
    let envelope = Envelope::new(Some(from), to).map_err(|e| GmailError::new(400, format!("SMTP envelope: {e}")))?;
    transport(cfg, password)?.send_raw(&envelope, raw).await.map_err(map_err)?;
    Ok(())
}
