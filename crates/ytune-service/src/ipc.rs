// Local transport (the only one today; see `Transport` for adding TCP/WebSocket later): a named pipe on Windows (\\.\pipe\ytune-<user>), a unix socket elsewhere
// ($XDG_RUNTIME_DIR/ytune.sock, else the data folder). Byte streams carrying JSON lines.
// Windows pipes are synchronous here: a connection is used one direction at a time (request then
// response, or events only after subscribe), never read and written at once.
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

/// Default endpoint for this user (YTUNE_IPC overrides it, e.g. for tests).
pub fn endpoint() -> String {
    if let Ok(e) = std::env::var("YTUNE_IPC") {
        if !e.is_empty() {
            return e;
        }
    }
    imp::default_endpoint()
}

#[cfg(windows)]
fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

pub type Stream = imp::Stream;

pub struct Listener(imp::Listener);

#[derive(Debug, PartialEq)]
pub enum BindError {
    /// another service answers there
    InUse,
    Other(String),
}

impl Listener {
    pub fn bind(ep: &str) -> Result<Listener, BindError> {
        imp::Listener::bind(ep).map(Listener)
    }

    pub fn accept(&mut self) -> std::io::Result<Stream> {
        self.0.accept()
    }
}

/// One byte-stream connection carrying JSON lines, whatever the transport underneath.
pub trait Conn: std::io::Read + std::io::Write + Send {
    /// A second handle on the same connection (one reads, the other writes).
    fn split_off(&self) -> std::io::Result<Box<dyn Conn>>;
}

impl Conn for Stream {
    fn split_off(&self) -> std::io::Result<Box<dyn Conn>> {
        Ok(Box::new(self.try_clone()?))
    }
}

/// A transport the service listens on and clients dial. `Local` (named pipe / unix socket) is the
/// default; a network transport (TCP/WebSocket for mobile or Termux front ends) implements the same
/// trait and the server, the protocol and the clients stay unchanged.
pub trait Transport: Send + Sync {
    fn bind(&self, ep: &str) -> Result<Box<dyn Acceptor>, BindError>;
    fn connect(&self, ep: &str) -> std::io::Result<Box<dyn Conn>>;
    /// Removes what a listener left behind.
    fn cleanup(&self, _ep: &str) {}
}

pub trait Acceptor: Send {
    fn accept(&mut self) -> std::io::Result<Box<dyn Conn>>;
}

/// Named pipe on Windows, unix socket elsewhere.
pub struct Local;

impl Transport for Local {
    fn bind(&self, ep: &str) -> Result<Box<dyn Acceptor>, BindError> {
        Ok(Box::new(Listener::bind(ep)?))
    }
    fn connect(&self, ep: &str) -> std::io::Result<Box<dyn Conn>> {
        Ok(Box::new(connect(ep)?))
    }
    fn cleanup(&self, ep: &str) {
        cleanup(ep)
    }
}

impl Acceptor for Listener {
    fn accept(&mut self) -> std::io::Result<Box<dyn Conn>> {
        Ok(Box::new(Listener::accept(self)?))
    }
}

/// Removes what the listener left behind (the socket file on unix).
pub fn cleanup(ep: &str) {
    imp::cleanup(ep)
}

pub fn connect(ep: &str) -> std::io::Result<Stream> {
    imp::connect(ep)
}

/// A request/response connection.
pub struct Client {
    w: Box<dyn Conn>,
    r: BufReader<Box<dyn Conn>>,
    id: u64,
}

impl Client {
    /// Dials the local transport.
    pub fn connect(ep: &str) -> Result<Client, String> {
        Client::over(Box::new(connect(ep).map_err(|e| e.to_string())?))
    }

    /// Wraps a connection made by any transport.
    pub fn over(s: Box<dyn Conn>) -> Result<Client, String> {
        let r = BufReader::new(s.split_off().map_err(|e| e.to_string())?);
        Ok(Client { w: s, r, id: 0 })
    }

    pub fn call(&mut self, cmd: &str, args: serde_json::Value) -> Result<serde_json::Value, String> {
        self.call_raw(cmd, args)?
    }

    /// Outer error: the connection failed; inner: the service's answer.
    pub fn call_raw(&mut self, cmd: &str, args: serde_json::Value) -> Result<Result<serde_json::Value, String>, String> {
        self.id += 1;
        let line = crate::proto::request(self.id, cmd, args);
        self.w.write_all(format!("{line}\n").as_bytes()).map_err(|e| e.to_string())?;
        self.w.flush().map_err(|e| e.to_string())?;
        let mut resp = String::new();
        if self.r.read_line(&mut resp).map_err(|e| e.to_string())? == 0 {
            return Err("service closed the connection".into());
        }
        Ok(crate::proto::parse_response(&resp))
    }

    /// Turns the connection into an event stream; returns the hello.
    pub fn subscribe(mut self) -> Result<(serde_json::Value, BufReader<Box<dyn Conn>>), String> {
        // the pid lets a front end tell its own subscriptions from other clients (`clients`)
        let hello = self.call("subscribe", serde_json::json!({ "pid": std::process::id() }))?;
        Ok((hello, self.r))
    }
}

/// Is a service answering at `ep`? (quick: one hello round trip)
pub fn alive(ep: &str) -> Option<serde_json::Value> {
    Client::connect(ep).ok()?.call("hello", serde_json::json!({})).ok()
}

pub fn wait_until(mut ok: impl FnMut() -> bool, total: Duration) -> bool {
    let t0 = std::time::Instant::now();
    loop {
        if ok() {
            return true;
        }
        if t0.elapsed() >= total {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(windows)]
mod imp {
    use super::BindError;
    use std::fs::File;
    use std::os::windows::io::FromRawHandle;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};

    pub type Stream = File;

    pub fn default_endpoint() -> String {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        format!(r"\\.\pipe\ytune-{}", super::sanitize(&user))
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn create(name: &[u16], first: bool) -> Result<HANDLE, (bool, String)> {
        let mut mode = PIPE_ACCESS_DUPLEX;
        if first {
            mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let h = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(mode.0),
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                0,
                None,
            )
        };
        if h == INVALID_HANDLE_VALUE {
            let e = unsafe { GetLastError() };
            return Err((e == ERROR_ACCESS_DENIED, format!("CreateNamedPipe: {e:?}")));
        }
        Ok(h)
    }

    pub struct Listener {
        name: Vec<u16>,
        next: HANDLE,
    }

    // the handle is only used by the accepting thread
    unsafe impl Send for Listener {}

    impl Listener {
        pub fn bind(ep: &str) -> Result<Listener, BindError> {
            let name = wide(ep);
            match create(&name, true) {
                Ok(next) => Ok(Listener { name, next }),
                Err((true, _)) => Err(BindError::InUse),
                Err((false, e)) => Err(BindError::Other(e)),
            }
        }

        pub fn accept(&mut self) -> std::io::Result<File> {
            let h = self.next;
            if let Err(e) = unsafe { ConnectNamedPipe(h, None) } {
                if e.code() != ERROR_PIPE_CONNECTED.to_hresult() {
                    return Err(std::io::Error::other(e.to_string()));
                }
            }
            // a fresh instance waits for the next client before this one is handed out
            self.next = create(&self.name, false).map_err(|(_, e)| std::io::Error::other(e))?;
            Ok(unsafe { File::from_raw_handle(h.0 as _) })
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.next);
            }
        }
    }

    pub fn cleanup(_ep: &str) {}

    pub fn connect(ep: &str) -> std::io::Result<File> {
        // all instances busy (231): the server makes a new one right away
        for _ in 0..40 {
            match std::fs::OpenOptions::new().read(true).write(true).open(ep) {
                Err(e) if e.raw_os_error() == Some(231) => std::thread::sleep(std::time::Duration::from_millis(25)),
                r => return r,
            }
        }
        std::fs::OpenOptions::new().read(true).write(true).open(ep)
    }
}

#[cfg(unix)]
mod imp {
    use super::BindError;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};

    pub type Stream = UnixStream;

    pub fn default_endpoint() -> String {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(std::path::PathBuf::from).unwrap_or_else(ytune_core::paths::data_dir);
        let _ = std::fs::create_dir_all(&dir);
        dir.join("ytune.sock").to_string_lossy().into_owned()
    }

    pub struct Listener(UnixListener);

    impl Listener {
        pub fn bind(ep: &str) -> Result<Listener, BindError> {
            match UnixListener::bind(ep) {
                Ok(l) => Ok(Listener(Self::private(ep, l))),
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                    if UnixStream::connect(ep).is_ok() {
                        return Err(BindError::InUse);
                    }
                    // stale socket of a service that died
                    let _ = std::fs::remove_file(ep);
                    UnixListener::bind(ep).map(|l| Listener(Self::private(ep, l))).map_err(|e| BindError::Other(e.to_string()))
                }
                Err(e) => Err(BindError::Other(e.to_string())),
            }
        }

        fn private(ep: &str, l: UnixListener) -> UnixListener {
            let _ = std::fs::set_permissions(ep, std::fs::Permissions::from_mode(0o600));
            l
        }

        pub fn accept(&mut self) -> std::io::Result<UnixStream> {
            self.0.accept().map(|(s, _)| s)
        }
    }

    pub fn cleanup(ep: &str) {
        let _ = std::fs::remove_file(ep);
    }

    pub fn connect(ep: &str) -> std::io::Result<UnixStream> {
        UnixStream::connect(ep)
    }
}

/// A unique throwaway endpoint (tests of this crate and of its users).
#[doc(hidden)]
pub fn test_endpoint(tag: &str) -> String {
    let n = format!("ytune-test-{tag}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos());
    #[cfg(windows)]
    return format!(r"\\.\pipe\{n}");
    #[cfg(unix)]
    return std::env::temp_dir().join(format!("{n}.sock")).to_string_lossy().into_owned();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_single_instance() {
        let ep = test_endpoint("ipc");
        let mut l = Listener::bind(&ep).unwrap();
        assert_eq!(Listener::bind(&ep).err(), Some(BindError::InUse));
        let t = std::thread::spawn(move || {
            for _ in 0..2 {
                let s = l.accept().unwrap();
                let mut w = s.try_clone().unwrap();
                let mut r = BufReader::new(s);
                let mut line = String::new();
                while r.read_line(&mut line).unwrap() > 0 {
                    let v: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let out = crate::proto::ok(&v["id"], serde_json::json!({ "echo": v["cmd"] }));
                    w.write_all(format!("{out}\n").as_bytes()).unwrap();
                    line.clear();
                }
            }
        });
        let mut c = Client::connect(&ep).unwrap();
        assert_eq!(c.call("ping", serde_json::json!({})).unwrap()["echo"], "ping");
        assert_eq!(c.call("pong", serde_json::json!({})).unwrap()["echo"], "pong");
        let mut c2 = Client::connect(&ep).unwrap();
        drop(c);
        assert_eq!(c2.call("again", serde_json::json!({})).unwrap()["echo"], "again");
        drop(c2);
        t.join().unwrap();
        cleanup(&ep);
    }
}
