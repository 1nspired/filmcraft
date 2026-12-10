//! Localhost JSON-lines control server (one request per line, one reply per line). Loopback only.
//!
//! The server only ever reads requests: a line that is not a JSON object with a string `method`
//! (an HTTP request line from a browser's cross-origin `fetch`, a stray `nc`, binary junk) gets
//! one error reply and the connection is closed, so nothing after it is executed. Lines are
//! bounded ([`MAX_LINE`]) and so is the number of open connections ([`MAX_CONNECTIONS`]); junk
//! never reaches the UI thread. Every request must carry the session credential from
//! `FILMCRAFT_CONTROL_TOKEN`; without a configured credential the listener stays closed.
//! See `docs/control-protocol.md`.

use std::io::{BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use craft_control_protocol::read_bounded_line;
use filmcraft_ui_egui::ControlRequest;
use serde_json::{Value, json};

/// Longest accepted request line (bytes, without the newline). Requests are small JSON objects;
/// anything longer is refused and the connection closed.
pub const MAX_LINE: usize = 4 * 1024 * 1024;
/// Connections served at once; further ones get an error line and are closed.
pub const MAX_CONNECTIONS: usize = 16;
/// A peer that stops sending or reading must eventually give back its connection slot.
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(120);

/// Why the control server is not serving although `--control` was given (#3436).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisabledWhy {
    /// `FILMCRAFT_CONTROL_TOKEN` is missing or is not 64 hex characters.
    Token,
    /// The port could not be bound — usually another program is already listening on it (#3313).
    Bind { port: u16, error: String },
}

/// `--control-input-only` was given but the control server is not serving: the session would be
/// unreachable, so startup fails with this error and `main` exits directly — no dialog an
/// unattended launch could not dismiss (#3436).
#[derive(Debug)]
pub struct ControlServerRequired(pub String);

impl std::fmt::Display for ControlServerRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "--control-input-only requires a running control server: {}", self.0)
    }
}

impl std::error::Error for ControlServerRequired {}

impl DisabledWhy {
    /// The reason as one line, for `filmcraft.log` and the status bar.
    pub fn reason(&self) -> String {
        match self {
            Self::Token => "FILMCRAFT_CONTROL_TOKEN must contain 64 random hex characters (see docs/control-protocol.md)".into(),
            Self::Bind { port, error } => format!("could not bind 127.0.0.1:{port}: {error}"),
        }
    }
}

/// Start the server for `--control`. Returns the request queue, a flag the app sets once it can
/// answer requests (until then they are rejected with a retryable error), and — when the server
/// is *not* running — why (#3436), for the log and the status bar.
pub fn start(port: u16, ctx: egui::Context) -> (Receiver<ControlRequest>, Arc<AtomicBool>, Option<DisabledWhy>) {
    start_with_token(port, ctx, std::env::var("FILMCRAFT_CONTROL_TOKEN").ok())
}

fn start_with_token(port: u16, ctx: egui::Context, token: Option<String>) -> (Receiver<ControlRequest>, Arc<AtomicBool>, Option<DisabledWhy>) {
    start_token_journal(port, ctx, token, None)
}
pub fn start_with_journal(
    port: u16,
    ctx: egui::Context,
    journal: filmcraft_engine::agent_bridge::CommandJournal,
) -> (Receiver<ControlRequest>, Arc<AtomicBool>, Option<DisabledWhy>) {
    start_token_journal(port, ctx, std::env::var("FILMCRAFT_CONTROL_TOKEN").ok(), Some(journal))
}
fn start_token_journal(
    port: u16,
    ctx: egui::Context,
    token: Option<String>,
    journal: Option<filmcraft_engine::agent_bridge::CommandJournal>,
) -> (Receiver<ControlRequest>, Arc<AtomicBool>, Option<DisabledWhy>) {
    let (tx, rx) = channel::<ControlRequest>();
    // An inherited environment variable shares the credential with the owner's bridge process
    // without exposing it in command-line arguments, logs, or a shared discovery file.
    let Some(token) = token.filter(|t| craft_control_protocol::valid_token(t)) else {
        // The reason goes to the log (a desktop launch has no stderr to read; #3436) and back to
        // the app, which shows it in the status bar.
        log::warn!("control server disabled: {}", DisabledWhy::Token.reason());
        return (rx, Arc::new(AtomicBool::new(true)), Some(DisabledWhy::Token));
    };
    match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => {
            log::info!("control server listening on 127.0.0.1:{port}");
            // Requests that arrive before the app can answer them are rejected with a retryable
            // error instead of queued: a queued request outlives its 60 s reply wait, and a
            // client retry would then apply the same mutation twice (#3436).
            let ready = Arc::new(AtomicBool::new(false));
            let loop_ready = Arc::clone(&ready);
            std::thread::spawn(move || accept_journal(listener, tx, ctx, token, loop_ready, journal));
            (rx, ready, None)
        }
        Err(error) => {
            // A port another program already bound is named in plain words: that is the failure
            // an agent or a desktop user can act on (#3313).
            let detail = if error.kind() == std::io::ErrorKind::AddrInUse {
                "the port is already in use (another program is bound to it; pick a free port)".to_string()
            } else {
                error.to_string()
            };
            let why = DisabledWhy::Bind { port, error: detail };
            log::warn!("control server disabled: {}", why.reason());
            (rx, Arc::new(AtomicBool::new(true)), Some(why))
        }
    }
}

#[cfg(test)]
fn accept_loop(listener: TcpListener, tx: Sender<ControlRequest>, ctx: egui::Context, token: String, ready: Arc<AtomicBool>) {
    accept_journal(listener, tx, ctx, token, ready, None)
}
fn accept_journal(
    listener: TcpListener,
    tx: Sender<ControlRequest>,
    ctx: egui::Context,
    token: String,
    ready: Arc<AtomicBool>,
    journal: Option<filmcraft_engine::agent_bridge::CommandJournal>,
) {
    let open = Arc::new(AtomicUsize::new(0));
    for mut stream in listener.incoming().flatten() {
        if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            open.fetch_sub(1, Ordering::SeqCst);
            let _ = writeln!(stream, "{}", json!({"ok": false, "error": "too many control connections"}));
            continue;
        }
        let tx = tx.clone();
        let ctx = ctx.clone();
        let journal = journal.clone();
        let token = token.clone();
        let ready = Arc::clone(&ready);
        // The slot is given back when the guard drops: after `serve` returns, if it panics, or if
        // the thread can't be started (the closure, and with it the guard, is dropped).
        let slot = Slot(Arc::clone(&open));
        let spawned = std::thread::Builder::new().name("control-conn".into()).spawn(move || {
            let _slot = slot;
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if journal.is_some() {
                    let _ = serve_journal(stream, &tx, &ctx, &token, CONNECTION_TIMEOUT, ready, journal);
                } else {
                    serve(stream, &tx, &ctx, &token, ready);
                }
            }));
        });
        if let Err(e) = spawned {
            log::warn!("control server could not start a connection thread: {e}");
        }
    }
}

/// One counted connection; decrements the open-connection count when dropped.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn serve(stream: TcpStream, tx: &Sender<ControlRequest>, ctx: &egui::Context, token: &str, ready: Arc<AtomicBool>) {
    if let Err(e) = serve_with_timeout(stream, tx, ctx, token, CONNECTION_TIMEOUT, ready) {
        log::warn!("could not configure control connection: {e}");
    }
}

fn serve_with_timeout(
    stream: TcpStream,
    tx: &Sender<ControlRequest>,
    ctx: &egui::Context,
    token: &str,
    timeout: Duration,
    ready: Arc<AtomicBool>,
) -> std::io::Result<()> {
    serve_journal(stream, tx, ctx, token, timeout, ready, None)
}
fn serve_journal(
    stream: TcpStream,
    tx: &Sender<ControlRequest>,
    ctx: &egui::Context,
    token: &str,
    timeout: Duration,
    ready: Arc<AtomicBool>,
    journal: Option<filmcraft_engine::agent_bridge::CommandJournal>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let read = stream.try_clone()?;
    let peer = stream.try_clone()?;
    let journal_ready = ready.clone();
    let handle = |method, params| {
        // Until the app can drain the queue, a request would outlive its 60 s reply wait and
        // still run after startup: reject it instead, so a client retry is the only copy (#3436).
        if !ready.load(Ordering::Relaxed) {
            return Some(json!({"ok": false, "error": "FilmCraft is still starting; send the request again"}));
        }
        dispatch_control(method, params, tx, ctx, Duration::from_secs(60))
    };

    if journal.is_some() {
        serve_lines_journal(read, stream, token, handle, journal, Some(peer), journal_ready);
    } else {
        serve_lines(read, stream, token, handle);
    }

    Ok(())
}

// The engine wrapper carries a waited render's existing caller deadline. Consume it here:
// it is transport policy, never an engine parameter or saved project field. Ordinary commands
// and clients without this field retain the existing reply budget.
fn dispatch_control(method: String, mut params: Value, tx: &Sender<ControlRequest>, ctx: &egui::Context, ordinary: Duration) -> Option<Value> {
    let timeout = if let Some(value) = params.as_object_mut().and_then(|p| p.remove("replyTimeoutMs")) {
        let command = params.get("command").and_then(Value::as_str);
        let args = &params["params"];
        let waited = method == "engine.execute"
            && match command {
                Some("file.exportMedia") => args["wait"] == true,
                Some("agent.renderSequence" | "agent.renderVersion" | "agent.renderCurrent") => args["export"]["wait"] == true,
                _ => false,
            };
        let milliseconds = value.as_u64().filter(|v| *v > 0 && *v <= 2_147_483_647);
        match (waited, milliseconds) {
            (true, Some(ms)) => Duration::from_millis(ms),
            _ => return Some(json!({"ok": false, "error": "replyTimeoutMs requires a waited render and a positive bounded integer"})),
        }
    } else {
        ordinary
    };
    let (req, rrx) = ControlRequest::new(method, params);
    tx.send(req).ok()?;
    ctx.request_repaint();
    Some(rrx.recv_timeout(timeout).unwrap_or_else(|_| json!({"ok": false, "error": "timeout"})))
}

/// Serve the shared wire protocol with FilmCraft's request size limit.
fn serve_lines<R: Read, W: Write>(read: R, out: W, token: &str, handle: impl FnMut(String, Value) -> Option<Value>) {
    craft_control_protocol::serve_lines(read, out, token, MAX_LINE, handle);
}

pub fn start_bound(port: u16, ctx: egui::Context, journal: filmcraft_engine::agent_bridge::CommandJournal) -> Result<(Receiver<ControlRequest>, u16), String> {
    let token = std::env::var("FILMCRAFT_CONTROL_TOKEN").ok().filter(|t| craft_control_protocol::valid_token(t)).ok_or_else(|| DisabledWhy::Token.reason())?;
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("poema-control".into())
        .spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                accept_journal(listener, tx, ctx, token, Arc::new(AtomicBool::new(true)), Some(journal))
            }));
        })
        .map_err(|e| e.to_string())?;
    Ok((rx, port))
}
fn serve_lines_journal<R: Read, W: Write>(
    read: R,
    mut out: W,
    token: &str,
    mut handle: impl FnMut(String, Value) -> Option<Value>,
    journal: Option<filmcraft_engine::agent_bridge::CommandJournal>,
    peer: Option<TcpStream>,
    ready: Arc<AtomicBool>,
) {
    let mut reader = BufReader::new(read);
    let mut buf = Vec::new();
    loop {
        match read_bounded_line(&mut reader, &mut buf, MAX_LINE) {
            Ok(false) | Err(craft_control_protocol::ReadFailure::Timeout) => return,
            Err(craft_control_protocol::ReadFailure::Rejected(error)) => {
                let _ = writeln!(out, "{}", json!({"ok":false,"error":error})).and_then(|()| out.flush());
                return;
            }
            Ok(true) => {}
        }
        let mut request = None;
        let mut rejected = Vec::new();
        craft_control_protocol::serve_lines(&buf[..], &mut rejected, token, MAX_LINE, |method, params| {
            request = Some((method, params));
            None
        });
        if !rejected.is_empty() {
            let _ = out.write_all(&rejected).and_then(|()| out.flush());
            return;
        }
        let Some((method, params)) = request else { continue };
        let id = serde_json::from_slice::<Value>(&buf).ok().and_then(|v| v.get("id").cloned()).unwrap_or(Value::Null);
        if !ready.load(Ordering::Relaxed) {
            let Some(mut reply) = handle(method, params) else { return };
            if let Some(obj) = reply.as_object_mut() {
                obj.insert("id".into(), id);
            }
            if writeln!(out, "{reply}").and_then(|()| out.flush()).is_err() {
                return;
            }
            continue;
        }
        if method == "engine.journal.subscribe"
            && let Some(journal) = &journal
        {
            let Ok((cursor, rx, cancellation)) = journal.subscribe() else { return };
            let Some(mut reader) = peer.as_ref().and_then(|p| p.try_clone().ok()) else { return };
            if reader.set_read_timeout(None).is_err() {
                return;
            }
            let monitor_cancellation = cancellation.clone();
            if std::thread::Builder::new()
                .name("journal-peer".into())
                .spawn(move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let _ = reader.read(&mut [0u8; 1]);
                    }));
                    drop(monitor_cancellation);
                })
                .is_err()
            {
                return;
            }
            struct ClosePeer(TcpStream);
            impl Drop for ClosePeer {
                fn drop(&mut self) {
                    let _ = self.0.shutdown(std::net::Shutdown::Both);
                }
            }
            let Some(socket) = peer.as_ref().and_then(|p| p.try_clone().ok()) else { return };
            let _close = ClosePeer(socket);
            let _cancellation = cancellation;
            if writeln!(out, "{}", json!({"id":id,"ok":true,"result":{"protocol":1,"cursor":cursor}})).and_then(|()| out.flush()).is_err() {
                return;
            }
            for event in rx {
                if writeln!(out, "{event}").and_then(|()| out.flush()).is_err() {
                    return;
                }
            }
            let _ =
                writeln!(out, "{}", json!({"event":"journal_closed","error":"subscriber fell behind; reconnect and read again"})).and_then(|()| out.flush());
            return;
        }
        let Some(mut r) = handle(method, params) else { return };
        if let Some(obj) = r.as_object_mut() {
            obj.insert("id".into(), id);
        }
        if writeln!(out, "{r}").and_then(|()| out.flush()).is_err() {
            return;
        }
    }
}

#[cfg(test)]
#[path = "control_server/tests.rs"]
mod tests;
