//! Outgoing mail over SMTP (lettre on tokio + rustls). Errors map onto the
//! outbox's statuses: 0 connection trouble and 503 for 4xx replies (both
//! retried), 401 for rejected credentials, 400 for other permanent refusals.

use super::config::{ImapConfig, Security};
use super::parse::HeaderInfo;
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

/// Everyone a message goes to: To, Cc and Bcc, each address once
pub fn recipients(info: &HeaderInfo) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in info.to.iter().chain(&info.cc).chain(&info.bcc) {
        if !out.iter().any(|a| a.eq_ignore_ascii_case(&m.address)) {
            out.push(m.address.clone());
        }
    }
    out
}

/// Hand a built message to the server for these recipients. Its Bcc header
/// stays here: everyone in `recipients` would get to read it.
pub async fn send(cfg: &ImapConfig, password: &str, recipients: &[String], raw: &[u8]) -> GResult<()> {
    let bad = |a: &str| GmailError::new(400, format!("Not a valid email address: {a}"));
    let from: Address = cfg.email.parse().map_err(|_| bad(&cfg.email))?;
    let to = recipients.iter().map(|r| r.parse::<Address>().map_err(|_| bad(r))).collect::<GResult<Vec<_>>>()?;
    if to.is_empty() {
        return Err(GmailError::new(400, "The message has no recipients"));
    }
    let envelope = Envelope::new(Some(from), to).map_err(|e| GmailError::new(400, format!("SMTP envelope: {e}")))?;
    transport(cfg, password)?.send_raw(&envelope, &crate::mime::without_bcc(raw)).await.map_err(map_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mime::{build_mime, OutgoingMail};
    use crate::types::{Mailbox, Provider};
    use std::io::{BufRead, BufReader, Write};

    /// Just enough of a mail server to take one message: what it was told
    /// (commands) and handed (the message)
    fn listen() -> (u16, std::thread::JoinHandle<(Vec<String>, String)>) {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut out, _) = socket.accept().unwrap();
            let mut lines = BufReader::new(out.try_clone().unwrap()).lines();
            let (mut commands, mut message) = (Vec::new(), String::new());
            out.write_all(b"220 test\r\n").unwrap();
            while let Some(Ok(line)) = lines.next() {
                let reply: &[u8] = match line.split([' ', ':']).next().unwrap().to_ascii_uppercase().as_str() {
                    "EHLO" => b"250-test\r\n250 AUTH PLAIN\r\n",
                    "AUTH" => b"235 ok\r\n",
                    "DATA" => {
                        out.write_all(b"354 go on\r\n").unwrap();
                        for line in lines.by_ref().map_while(Result::ok).take_while(|l| l != ".") {
                            message.push_str(&line);
                            message.push('\n');
                        }
                        b"250 taken\r\n"
                    }
                    _ => b"250 ok\r\n",
                };
                commands.push(line);
                out.write_all(reply).unwrap();
                if !message.is_empty() {
                    break;
                }
            }
            (commands, message)
        });
        (port, server)
    }

    #[tokio::test]
    async fn blind_copies_are_delivered_to_and_told_to_no_one() {
        let (port, server) = listen();
        let me = "me@example.com".to_string();
        let cfg = ImapConfig {
            provider: Provider::Imap,
            email: me.clone(),
            imap_host: "127.0.0.1".into(),
            imap_port: 0,
            imap_security: Security::Plain,
            imap_username: me.clone(),
            smtp_host: "127.0.0.1".into(),
            smtp_port: port,
            smtp_security: Security::Plain,
            smtp_username: me.clone(),
            server_may_save_sent: false,
        };
        let who = |a: &str| Mailbox { name: Some("Someone Hidden".into()), address: a.into() };
        let raw = build_mime(&OutgoingMail {
            from: Mailbox { name: None, address: me },
            to: vec![Mailbox { name: None, address: "to@example.com".into() }],
            cc: vec![Mailbox { name: None, address: "TO@example.com".into() }, Mailbox { name: None, address: "cc@example.com".into() }],
            bcc: vec![who("one@secret.example"), who("two@secret.example")],
            subject: "Hi".into(),
            text: "hello".into(),
            ..Default::default()
        })
        .unwrap();
        let to = recipients(&crate::imap::parse::parse_header_block(&raw));
        send(&cfg, "pw", &to, &raw).await.unwrap();

        let (commands, message) = server.join().unwrap();
        let told: Vec<_> = commands.iter().filter_map(|c| c.strip_prefix("RCPT TO:<")?.split('>').next()).collect();
        assert_eq!(told, ["to@example.com", "cc@example.com", "one@secret.example", "two@secret.example"]);
        assert!(message.contains("Subject: Hi") && message.contains("cc@example.com") && message.contains("hello"), "{message}");
        assert!(!message.to_lowercase().contains("bcc") && !message.contains("secret.example") && !message.contains("Hidden"), "{message}");
    }
}
