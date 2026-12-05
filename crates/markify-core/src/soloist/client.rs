//! One WebSocket connection to Soloist's local API (plain `ws://` on
//! loopback). The connection runs on the calling thread until it closes;
//! commands come in over a channel.

use super::protocol::{Cmd, Event};
use anyhow::{Context, Result};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;
use tungstenite::{Message, WebSocket};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a read waits before the loop checks for commands to send
const POLL: Duration = Duration::from_millis(25);

/// Connect to `127.0.0.1:port` and run until the connection closes, `stop`
/// is set, or the command channel is dropped. Every event Soloist sends
/// goes to `on_event`.
pub fn run(port: u16, commands: &Receiver<Cmd>, stop: &AtomicBool, on_event: &mut dyn FnMut(Event)) -> Result<()> {
    let mut ws = open(port)?;
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = ws.close(None);
            let _ = ws.flush();
            return Ok(());
        }
        loop {
            match commands.try_recv() {
                Ok(cmd) => {
                    log::debug!("[soloist] > {}", cmd.name());
                    ws.send(Message::text(cmd.to_text())).context("send to Soloist")?;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    return Ok(());
                }
            }
        }
        match ws.read() {
            Ok(Message::Text(text)) => match Event::parse(text.as_str()) {
                Ok(e) => on_event(e),
                Err(e) => {
                    log::warn!(
                        "[soloist] unreadable event ({e}): {}",
                        text.as_str().chars().take(200).collect::<String>()
                    )
                }
            },
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
            {
                // Nothing yet; also answers pings that came in
                let _ = ws.flush();
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => return Ok(()),
            Err(e) => return Err(e).context("read from Soloist"),
        }
    }
}

fn open(port: u16) -> Result<WebSocket<TcpStream>> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let stream =
        TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).with_context(|| format!("connect to Soloist on {addr}"))?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
    let (ws, _) = tungstenite::client(format!("ws://{addr}/"), stream)
        .map_err(|e| anyhow::anyhow!("WebSocket handshake with Soloist: {e}"))?;
    ws.get_ref().set_read_timeout(Some(POLL))?;
    Ok(ws)
}
