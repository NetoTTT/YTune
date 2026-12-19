// "Listen together" link: the apps' client of the relay (the desktop service and the phone) (relay/PROTOCOL.md). One worker thread
// per room holds a WebSocket (TLS through rustls for https relays, plain for local test relays),
// sends the heartbeat, measures the clock offset once and reconnects with backoff when the network
// drops. It only moves messages: what the host sends and how a guest follows are decided by the
// session (`queue_session`), with the math in `ytune_core::together`.
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};
use ytune_core::together::{clock_offset, now_ms};

/// Which YTune this process is (`lite`, `tui`, `android`): sent to the relay as `app` (v6), so a
/// room can tell apart one account on several apps. Set once at start; unset sends nothing.
static APP: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

pub fn set_app(app: &'static str) {
    let _ = APP.set(app);
}

/// The heartbeat, byte for byte what the relay auto-answers.
pub const PING: &str = r#"{"t":"ping"}"#;

/// Longest wait between reconnect attempts.
const BACKOFF_MAX: Duration = Duration::from_secs(30);

/// How long a read waits before the worker looks at what it has to send.
const POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Host,
    Guest,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Host => "host",
            Role::Guest => "guest",
        }
    }
}

/// What the link reports to the session.
#[derive(Debug, Clone, PartialEq)]
pub enum TEv {
    /// the relay gave the host a room code (`POST /room`)
    Created(String),
    /// connected: the relay's `hello`
    Up(Value),
    /// a relay message (`state`, `members`, `suggest`, ...)
    Msg(Value),
    /// clock offset to the relay (ms to add to the local clock), from the `sync` answer
    Offset(i64),
    /// connection lost; trying again in `retry_in` seconds
    Down { error: String, retry_in: u64 },
    /// the room is over for good (`closed`, or the relay refused the room): the link stopped
    Ended(String),
}

/// Why a room cannot be joined (the relay's HTTP answer to the upgrade).
fn refusal(status: u16, role: Role) -> Option<&'static str> {
    match status {
        404 if role == Role::Guest => Some("no such room"),
        409 => Some("room already has a host"),
        403 => Some("room is full"),
        400 => Some("bad room code"),
        _ => None,
    }
}

/// A running link. Dropping it closes the connection and stops the worker.
pub struct Link {
    out: Sender<String>,
    stop: Arc<AtomicBool>,
}

impl Link {
    /// Starts the worker. `code`: None for a host that needs a fresh room. Events go to `emit`.
    pub fn start(relay: &str, role: Role, code: Option<String>, name: &str, emit: Arc<dyn Fn(TEv) + Send + Sync>) -> Link {
        let (out, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let w = Worker { relay: relay.trim_end_matches('/').to_string(), role, code, name: name.to_string(), key: host_key(), emit, rx, stop: stop.clone() };
        let _ = std::thread::Builder::new().name("ytune-together".into()).spawn(move || w.run());
        Link { out, stop }
    }

    /// Sends one JSON message to the relay (dropped while disconnected: the session resends state).
    pub fn send(&self, v: &Value) {
        let _ = self.out.send(v.to_string());
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

struct Worker {
    relay: String,
    role: Role,
    code: Option<String>,
    name: String,
    /// host only: proves to the relay that a reconnecting host is the same one (v5 relays keep the room)
    key: String,
    emit: Arc<dyn Fn(TEv) + Send + Sync>,
    rx: Receiver<String>,
    stop: Arc<AtomicBool>,
}

enum Over {
    Stopped,
    Ended(String),
    Lost(String),
}

impl Worker {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn run(mut self) {
        let mut attempt: u32 = 0;
        let mut joined_once = false;
        while !self.stopped() {
            let over = match self.connect_once(joined_once) {
                Ok(o) => {
                    joined_once = true;
                    attempt = 0;
                    o
                }
                Err(o) => o,
            };
            match over {
                Over::Stopped => return,
                Over::Ended(why) => {
                    (self.emit)(TEv::Ended(why));
                    return;
                }
                Over::Lost(e) => {
                    let wait = backoff(attempt);
                    attempt = attempt.saturating_add(1);
                    (self.emit)(TEv::Down { error: e, retry_in: wait.as_secs().max(1) });
                    let until = Instant::now() + wait;
                    while Instant::now() < until {
                        if self.stopped() {
                            return;
                        }
                        // nothing to send while down: the session sends fresh state on `Up`
                        while self.rx.try_recv().is_ok() {}
                        std::thread::sleep(POLL);
                    }
                }
            }
        }
    }

    /// One connection, from the room code to its end. Err: it never got connected.
    fn connect_once(&mut self, rejoin: bool) -> Result<Over, Over> {
        let code = match &self.code {
            Some(c) => c.clone(),
            None => {
                let c = new_room(&self.relay).map_err(Over::Lost)?;
                (self.emit)(TEv::Created(c.clone()));
                self.code = Some(c.clone());
                c
            }
        };
        let mut url = format!("{}/room/{}?role={}&name={}", ws_base(&self.relay), code, self.role.as_str(), url_encode(&self.name));
        if let Some(app) = APP.get() {
            url.push_str("&app=");
            url.push_str(app);
        }
        if self.role == Role::Host {
            url.push_str("&key=");
            url.push_str(&self.key);
        }
        let mut ws = match open(&url) {
            Ok(ws) => ws,
            // a host coming back may still meet its own dropped socket for a moment: retried
            Err(OpenErr::Status(s)) => match refusal(s, self.role) {
                Some(why) if !(rejoin && self.role == Role::Host && s == 409) => return Err(Over::Ended(why.into())),
                _ => return Err(Over::Lost(format!("HTTP {s}"))),
            },
            Err(OpenErr::Other(e)) => return Err(Over::Lost(e)),
        };
        Ok(self.session(&mut ws))
    }

    fn session(&mut self, ws: &mut WebSocket<Stream>) -> Over {
        let mut heartbeat = Duration::from_secs(30);
        let mut last_ping = Instant::now();
        let mut last_heard = Instant::now();
        let mut sync_at: Option<i64> = None;
        // anything queued before this connection is stale
        while self.rx.try_recv().is_ok() {}
        loop {
            if self.stopped() {
                let _ = ws.close(None);
                let _ = ws.flush();
                return Over::Stopped;
            }
            while let Ok(text) = self.rx.try_recv() {
                if let Err(e) = ws.send(Message::text(text)) {
                    return Over::Lost(e.to_string());
                }
            }
            if last_ping.elapsed() >= heartbeat {
                last_ping = Instant::now();
                if let Err(e) = ws.send(Message::text(PING)) {
                    return Over::Lost(e.to_string());
                }
            }
            // three heartbeats without a word (not even the pong): the connection is dead
            if last_heard.elapsed() > heartbeat * 3 + Duration::from_secs(5) {
                return Over::Lost("no answer from the relay".into());
            }
            match ws.read() {
                Ok(Message::Text(t)) => {
                    last_heard = Instant::now();
                    let Ok(v) = serde_json::from_str::<Value>(t.as_str()) else { continue };
                    match v["t"].as_str().unwrap_or("") {
                        "hello" => {
                            heartbeat = Duration::from_secs(v["heartbeat"].as_u64().unwrap_or(30).clamp(1, 300));
                            last_ping = Instant::now();
                            (self.emit)(TEv::Up(v));
                            if self.role == Role::Guest {
                                let at = now_ms();
                                sync_at = Some(at);
                                if let Err(e) = ws.send(Message::text(json!({ "t": "sync", "at": at }).to_string())) {
                                    return Over::Lost(e.to_string());
                                }
                            }
                        }
                        "pong" => {}
                        "sync" => {
                            let recv = now_ms();
                            let at = v["at"].as_i64().or(sync_at);
                            if let (Some(at), Some(now)) = (at, v["now"].as_i64()) {
                                (self.emit)(TEv::Offset(clock_offset(at, now, recv)));
                            }
                        }
                        "closed" => {
                            let _ = ws.close(None);
                            let _ = ws.flush();
                            return Over::Ended(v["why"].as_str().unwrap_or("closed").to_string());
                        }
                        _ => (self.emit)(TEv::Msg(v)),
                    }
                }
                Ok(Message::Close(_)) => return Over::Lost("closed by the relay".into()),
                Ok(_) => last_heard = Instant::now(),
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => return Over::Lost(e.to_string()),
            }
        }
    }
}

/// 1 s, 2 s, 4 s ... up to `BACKOFF_MAX`.
/// A random 32-char key for this host link.
fn host_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for i in 0..2u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// The relay to use: a relay set by hand in the config wins; otherwise the address last read from
/// the published index (refreshed in the background once per run), else the built-in default.
pub fn relay_for(configured: &str) -> String {
    use ytune_core::together::{DEFAULT_RELAY, RELAY_INDEX};
    if configured != DEFAULT_RELAY {
        return configured.to_string();
    }
    let cache = ytune_core::paths::data_dir().join("relay_index.json");
    static REFRESH: std::sync::Once = std::sync::Once::new();
    REFRESH.call_once(|| {
        let cache = cache.clone();
        let _ = std::thread::Builder::new().name("ytune-relay-index".into()).spawn(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))).build().into();
            let Ok(mut r) = agent.get(RELAY_INDEX).call() else { return };
            let Ok(body) = r.body_mut().read_to_string() else { return };
            if relay_from_index(&body).is_some() {
                let _ = std::fs::write(&cache, body);
            }
        });
    });
    std::fs::read_to_string(&cache).ok().and_then(|s| relay_from_index(&s)).unwrap_or_else(|| DEFAULT_RELAY.to_string())
}

/// The `relay` address of an index document, when it is a plain https URL.
pub fn relay_from_index(s: &str) -> Option<String> {
    let v: Value = serde_json::from_str(s).ok()?;
    let u = v["relay"].as_str()?.trim().trim_end_matches('/');
    (u.starts_with("https://") && u.len() > 8 && !u.contains(char::is_whitespace)).then(|| u.to_string())
}

pub fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(1u64 << attempt.min(5)).min(BACKOFF_MAX)
}

/// `https://x` -> `wss://x`, `http://x` -> `ws://x`.
fn ws_base(relay: &str) -> String {
    if let Some(r) = relay.strip_prefix("https://") {
        format!("wss://{r}")
    } else if let Some(r) = relay.strip_prefix("http://") {
        format!("ws://{r}")
    } else {
        relay.to_string()
    }
}

fn url_encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// `POST /room`: a fresh room code.
fn new_room(relay: &str) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).build().into();
    let mut r = agent.post(&format!("{relay}/room")).send_empty().map_err(|e| e.to_string())?;
    let text = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    v["code"].as_str().map(String::from).ok_or_else(|| "no room code".into())
}

/// The socket under the WebSocket: plain (local test relays) or TLS.
pub enum Stream {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Stream::Plain(s) => s,
            Stream::Tls(s) => s.get_ref(),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

enum OpenErr {
    Status(u16),
    Other(String),
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    static CFG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CFG.get_or_init(|| {
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    })
    .clone()
}

/// Opens the WebSocket at `url` (`ws://` or `wss://`); reads then poll every `POLL`.
fn open(url: &str) -> Result<WebSocket<Stream>, OpenErr> {
    let other = |e: &dyn std::fmt::Display| OpenErr::Other(e.to_string());
    let (tls, rest) = if let Some(r) = url.strip_prefix("wss://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("ws://") {
        (false, r)
    } else {
        return Err(OpenErr::Other(format!("bad relay url {url}")));
    };
    let hostport = rest.split('/').next().unwrap_or("");
    let host = hostport.rsplit_once(':').map(|(h, _)| h).unwrap_or(hostport).to_string();
    let port = hostport.rsplit_once(':').and_then(|(_, p)| p.parse::<u16>().ok()).unwrap_or(if tls { 443 } else { 80 });
    let addr = (host.as_str(), port).to_socket_addrs().map_err(|e| other(&e))?.next().ok_or_else(|| OpenErr::Other("no address".into()))?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| other(&e))?;
    let _ = tcp.set_nodelay(true);
    tcp.set_read_timeout(Some(Duration::from_secs(15))).map_err(|e| other(&e))?;
    tcp.set_write_timeout(Some(Duration::from_secs(15))).map_err(|e| other(&e))?;
    let stream = if tls {
        let name = rustls::pki_types::ServerName::try_from(host.clone()).map_err(|e| other(&e))?;
        let conn = rustls::ClientConnection::new(tls_config(), name).map_err(|e| other(&e))?;
        Stream::Tls(Box::new(rustls::StreamOwned::new(conn, tcp)))
    } else {
        Stream::Plain(tcp)
    };
    let (ws, _) = tungstenite::client(url, stream).map_err(|e| match e {
        tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r)) => OpenErr::Status(r.status().as_u16()),
        e => other(&e),
    })?;
    ws.get_ref().tcp().set_read_timeout(Some(POLL)).map_err(|e| other(&e))?;
    Ok(ws)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_index() {
        assert_eq!(relay_from_index(r#"{"relay":"https://relay.example.com/"}"#).as_deref(), Some("https://relay.example.com"));
        assert_eq!(relay_from_index(r#"{"relay":"http://x"}"#), None);
        assert_eq!(relay_from_index("nope"), None);
    }

    #[test]
    fn urls_and_backoff() {
        assert_eq!(ws_base("https://r.example.dev"), "wss://r.example.dev");
        assert_eq!(ws_base("http://127.0.0.1:9"), "ws://127.0.0.1:9");
        assert_eq!(url_encode("Ana Maria/ç"), "Ana%20Maria%2F%C3%A7");
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(3), Duration::from_secs(8));
        assert_eq!(backoff(40), BACKOFF_MAX);
        assert_eq!(refusal(404, Role::Guest), Some("no such room"));
        assert_eq!(refusal(404, Role::Host), None);
    }
}

/// An in-process relay for tests: the relay's rules (relay/PROTOCOL.md) over plain WebSockets on
/// localhost, with hooks to drop connections and to read what the clients sent.
#[cfg(any(test, feature = "mock"))]
pub mod mock {
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tungstenite::Message;

    /// Relay clock ahead of the local one (the guest's offset must find it).
    pub const SKEW_MS: i64 = 7_000;

    struct Member {
        id: u64,
        name: String,
        host: bool,
        tx: Sender<String>,
        /// bumped to drop this connection abruptly (network loss)
        kill: Arc<AtomicU64>,
        /// v3 temporary DJ
        dj: bool,
        /// v5 liked vids and photo
        likes: Value,
        photo: Value,
    }

    struct Room {
        members: Vec<Member>,
        last: Option<Value>,
        /// v2 settings `{mode, accept_sends, auto_play}`
        settings: Value,
        queue: Vec<Value>,
        sugg: Vec<Value>,
        next_entry: u64,
        /// v3: the host's upcoming message (`{t, list, cur?, at?}`, v4 window)
        up: Value,
    }

    impl Default for Room {
        fn default() -> Self {
            Room { members: vec![], last: None, settings: json!({ "mode": "host", "accept_sends": true, "auto_play": false }), queue: vec![], sugg: vec![], next_entry: 0, up: json!({ "t": "upcoming", "list": [] }) }
        }
    }

    fn to_host(r: &Room, v: &Value) {
        for m in r.members.iter().filter(|m| m.host) {
            let _ = m.tx.send(v.to_string());
        }
    }

    /// A `send` (or v1 `suggest`) by member `id`, routed like the relay does; Some(why) refused.
    fn send(r: &mut Room, id: u64, host: bool, v: &Value) -> Option<&'static str> {
        let vid = v["vid"].as_str().filter(|x| x.len() == 11)?;
        let name = r.members.iter().find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or_default();
        let trusted = host || r.members.iter().any(|m| m.id == id && m.dj);
        if r.settings["accept_sends"] == false && !trusted {
            return Some("sends off");
        }
        r.next_entry += 1;
        let mut e = json!({ "id": format!("e{}", r.next_entry), "vid": vid, "from": name, "by": id.to_string() });
        for k in ["title", "artist", "thumb", "dur"] {
            if !v[k].is_null() {
                e[k] = v[k].clone();
            }
        }
        if r.settings["mode"] == "requests" {
            if !trusted && r.queue.iter().filter(|x| x["by"] == id.to_string()).count() >= 10 {
                return Some("too many pending");
            }
            r.queue.push(e);
            broadcast(r, &json!({ "t": "queue", "list": r.queue }), None);
            return None;
        }
        if host {
            return Some("host mode");
        }
        let mut sg = e.clone();
        sg["t"] = json!("suggest");
        if r.settings["auto_play"] == true {
            sg["auto"] = json!(true);
            to_host(r, &sg);
            return None;
        }
        r.sugg.push(e);
        to_host(r, &sg);
        broadcast(r, &json!({ "t": "suggestions", "list": r.sugg }), None);
        None
    }

    #[derive(Default)]
    struct World {
        rooms: HashMap<String, Room>,
        next_code: u64,
        next_id: u64,
        /// (from host?, raw text) of everything the clients sent
        log: Vec<(bool, String)>,
    }

    pub struct MockRelay {
        pub url: String,
        w: Arc<Mutex<World>>,
    }

    fn now() -> i64 {
        ytune_core::together::now_ms() + SKEW_MS
    }

    impl MockRelay {
        pub fn start() -> MockRelay {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", l.local_addr().unwrap());
            let w: Arc<Mutex<World>> = Arc::default();
            let w2 = w.clone();
            std::thread::spawn(move || {
                for s in l.incoming().flatten() {
                    let w = w2.clone();
                    std::thread::spawn(move || conn(s, w));
                }
            });
            MockRelay { url, w }
        }

        /// Raw messages the clients sent: (from the host, text).
        pub fn log(&self) -> Vec<(bool, String)> {
            self.w.lock().unwrap().log.clone()
        }

        /// Drops every guest connection without a close frame (their network went away).
        pub fn drop_guests(&self) {
            let w = self.w.lock().unwrap();
            for r in w.rooms.values() {
                for m in r.members.iter().filter(|m| !m.host) {
                    m.kill.fetch_add(1, Ordering::Relaxed);
                }
            }
        }

        pub fn guests(&self) -> usize {
            self.w.lock().unwrap().rooms.values().map(|r| r.members.iter().filter(|m| !m.host).count()).sum()
        }
    }

    /// The request bytes already read, then the socket.
    struct Replay {
        pre: Vec<u8>,
        pos: usize,
        s: TcpStream,
    }

    impl Read for Replay {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pos < self.pre.len() {
                let n = buf.len().min(self.pre.len() - self.pos);
                buf[..n].copy_from_slice(&self.pre[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            self.s.read(buf)
        }
    }

    impl Write for Replay {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.s.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.s.flush()
        }
    }

    fn broadcast(r: &Room, v: &Value, except: Option<u64>) {
        for m in r.members.iter().filter(|m| Some(m.id) != except) {
            let _ = m.tx.send(v.to_string());
        }
    }

    fn members(r: &Room) -> Value {
        json!({ "t": "members", "list": r.members.iter().map(|m| {
            let mut o = json!({ "id": m.id.to_string(), "name": m.name, "host": m.host });
            if m.dj {
                o["dj"] = json!(true);
            }
            if m.likes.as_array().is_some_and(|l| !l.is_empty()) {
                o["likes"] = m.likes.clone();
            }
            if m.photo.is_string() {
                o["photo"] = m.photo.clone();
            }
            o
        }).collect::<Vec<_>>() })
    }

    fn conn(mut s: TcpStream, w: Arc<Mutex<World>>) {
        let mut head = vec![];
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            match s.read(&mut b) {
                Ok(1) => head.push(b[0]),
                _ => return,
            }
        }
        let text = String::from_utf8_lossy(&head).to_string();
        let line = text.lines().next().unwrap_or("").to_string();
        let reply = |s: &mut TcpStream, status: &str, body: &str| {
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        };
        if line.starts_with("POST /room") {
            let mut g = w.lock().unwrap();
            g.next_code += 1;
            const A: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
            let n = g.next_code as usize;
            let code: String = (0..6).map(|i| A[(n / A.len().pow(i as u32)) % A.len()] as char).collect();
            reply(&mut s, "200 OK", &json!({ "code": code }).to_string());
            return;
        }
        let path = line.split(' ').nth(1).unwrap_or("").to_string();
        let (p, q) = path.split_once('?').unwrap_or((&path, ""));
        let code = p.trim_start_matches("/room/").to_string();
        let arg = |k: &str| q.split('&').find_map(|kv| kv.strip_prefix(&format!("{k}="))).unwrap_or("").to_string();
        let host = arg("role") == "host";
        let name = arg("name");
        let (tx, rx) = mpsc::channel::<String>();
        let kill = Arc::new(AtomicU64::new(0));
        let id;
        {
            let mut g = w.lock().unwrap();
            g.next_id += 1;
            id = g.next_id;
            let r = g.rooms.entry(code.clone()).or_default();
            let has_host = r.members.iter().any(|m| m.host);
            let refuse = if host && has_host { Some("409 Conflict") } else if !host && !has_host { Some("404 Not Found") } else if r.members.len() >= 12 { Some("403 Forbidden") } else { None };
            if let Some(st) = refuse {
                if r.members.is_empty() {
                    g.rooms.remove(&code);
                }
                drop(g);
                reply(&mut s, st, "");
                return;
            }
        }
        let mut ws = match tungstenite::accept(Replay { pre: head, pos: 0, s: s.try_clone().unwrap() }) {
            Ok(ws) => ws,
            Err(_) => return,
        };
        s.set_read_timeout(Some(Duration::from_millis(30))).unwrap();
        {
            let mut g = w.lock().unwrap();
            let r = g.rooms.entry(code.clone()).or_default();
            let _ = ws.send(Message::text(json!({ "t": "hello", "v": 5, "id": id.to_string(), "host": host, "heartbeat": 1, "now": now() }).to_string()));
            if !host {
                if let Some(st) = &r.last {
                    let _ = ws.send(Message::text(st.to_string()));
                }
                let mut room = r.settings.clone();
                room["t"] = json!("room");
                let _ = ws.send(Message::text(room.to_string()));
                let _ = ws.send(Message::text(json!({ "t": "queue", "list": r.queue }).to_string()));
                let _ = ws.send(Message::text(json!({ "t": "suggestions", "list": r.sugg }).to_string()));
                let _ = ws.send(Message::text(r.up.to_string()));
            } else {
                // a new host starts a fresh room
                r.queue.clear();
                r.sugg.clear();
                r.up = Room::default().up;
                r.settings = Room::default().settings;
            }
            r.members.push(Member { id, name, host, tx, kill: kill.clone(), dj: false, likes: Value::Null, photo: Value::Null });
            broadcast(r, &members(r), None);
        }
        let leave = |w: &Arc<Mutex<World>>| {
            let mut g = w.lock().unwrap();
            let Some(r) = g.rooms.get_mut(&code) else { return };
            r.members.retain(|m| m.id != id);
            if host {
                broadcast(r, &json!({ "t": "closed", "why": "host left" }), None);
                g.rooms.remove(&code);
            } else {
                broadcast(r, &members(r), None);
            }
        };
        loop {
            if kill.load(Ordering::Relaxed) > 0 {
                let _ = s.shutdown(std::net::Shutdown::Both);
                leave(&w);
                return;
            }
            while let Ok(t) = rx.try_recv() {
                if ws.send(Message::text(t)).is_err() {
                    leave(&w);
                    return;
                }
            }
            match ws.read() {
                Ok(Message::Text(t)) => {
                    let raw = t.as_str().to_string();
                    let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
                    let mut g = w.lock().unwrap();
                    g.log.push((host, raw.clone()));
                    if raw == super::PING {
                        let _ = ws.send(Message::text(r#"{"t":"pong"}"#));
                        continue;
                    }
                    let Some(r) = g.rooms.get_mut(&code) else { continue };
                    match v["t"].as_str().unwrap_or("") {
                        "state" if host => {
                            let mut st = json!({ "t": "state", "vid": v["vid"], "pos": v["pos"], "playing": v["playing"], "rt": now() });
                            for k in ["title", "artist", "thumb", "dur"] {
                                if !v[k].is_null() {
                                    st[k] = v[k].clone();
                                }
                            }
                            r.last = Some(st.clone());
                            for m in r.members.iter().filter(|m| !m.host) {
                                let _ = m.tx.send(st.to_string());
                            }
                        }
                        "sync" => {
                            let _ = ws.send(Message::text(json!({ "t": "sync", "at": v["at"], "now": now() }).to_string()));
                        }
                        "upcoming" if host => {
                            let mut up = json!({ "t": "upcoming", "list": v["list"].as_array().cloned().unwrap_or_default() });
                            for k in ["cur", "at"] {
                                if v[k].is_u64() {
                                    up[k] = v[k].clone();
                                }
                            }
                            if up != r.up {
                                r.up = up;
                                broadcast(r, &r.up, Some(id));
                            }
                        }
                        "likes" => {
                            if let Some(m) = r.members.iter_mut().find(|m| m.id == id) {
                                m.likes = v["vids"].clone();
                                m.photo = v["photo"].clone();
                            }
                            broadcast(r, &members(r), None);
                        }
                        "role" if host => {
                            let on = v["dj"] == true;
                            if let Some(m) = r.members.iter_mut().find(|m| !m.host && v["id"] == m.id.to_string()) {
                                if m.dj != on {
                                    m.dj = on;
                                    broadcast(r, &members(r), None);
                                }
                            }
                        }
                        "ctl" if !host => {
                            let me = r.members.iter().find(|m| m.id == id);
                            if !me.is_some_and(|m| m.dj) {
                                let _ = ws.send(Message::text(json!({ "t": "refused", "what": "ctl", "why": "not dj" }).to_string()));
                                continue;
                            }
                            let mut out = v.clone();
                            out["from"] = json!(me.map(|m| m.name.clone()).unwrap_or_default());
                            out["by"] = json!(id.to_string());
                            to_host(r, &out);
                        }
                        t @ ("suggest" | "send") if !(host && t == "suggest") => {
                            if let Some(why) = send(r, id, host, &v) {
                                let _ = ws.send(Message::text(json!({ "t": "refused", "what": "send", "why": why }).to_string()));
                            }
                        }
                        "room" if host => {
                            let mut st = r.settings.clone();
                            if v["mode"] == "host" || v["mode"] == "requests" {
                                st["mode"] = v["mode"].clone();
                            }
                            for k in ["accept_sends", "auto_play"] {
                                if v[k].is_boolean() {
                                    st[k] = v[k].clone();
                                }
                            }
                            r.settings = st.clone();
                            st["t"] = json!("room");
                            broadcast(r, &st, None);
                        }
                        "queue_op" if host => {
                            let mut q = std::mem::take(&mut r.queue);
                            let changed = ytune_core::together::apply_queue_op(&mut q, v["op"].as_str().unwrap_or(""), v["id"].as_str().unwrap_or(""), v["to"].as_i64()).unwrap_or(false);
                            r.queue = q;
                            if changed {
                                broadcast(r, &json!({ "t": "queue", "list": r.queue }), None);
                            }
                        }
                        "sugg_op" if host => {
                            let before = r.sugg.len();
                            if v["op"] == "clear" {
                                r.sugg.clear();
                            } else {
                                r.sugg.retain(|x| x["id"] != v["id"]);
                            }
                            if r.sugg.len() != before {
                                broadcast(r, &json!({ "t": "suggestions", "list": r.sugg }), None);
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Message::Close(_)) => {
                    leave(&w);
                    let _ = ws.flush();
                    return;
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => {
                    leave(&w);
                    return;
                }
            }
        }
    }
}
