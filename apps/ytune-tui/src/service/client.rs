// The TUI as a client of the service: one ordered command connection and one event stream, both
// turned into Msg::Remote for the app loop.
use super::{ipc, proto};
use crate::app::Msg;
use serde_json::{json, Value};
use std::io::BufRead;
use std::sync::mpsc::{self, Sender};

/// Commands go out in order on a worker thread; answers that matter come back as events.
pub struct Link {
    tx: Sender<Value>,
}

impl Link {
    pub fn start(ep: String, app: Sender<Msg>) -> Link {
        let (tx, rx) = mpsc::channel::<Value>();
        std::thread::Builder::new()
            .name("ytune-link".into())
            .spawn(move || {
                let mut conn: Option<ipc::Client> = None;
                for v in rx {
                    let cmd = v["cmd"].as_str().unwrap_or("").to_string();
                    let mut r = None;
                    // one reconnect: the service may have been restarted
                    for _ in 0..2 {
                        if conn.is_none() {
                            conn = ipc::Client::connect(&ep).ok();
                        }
                        let Some(c) = conn.as_mut() else { break };
                        match c.call_raw(&cmd, v["args"].clone()) {
                            Ok(x) => {
                                r = Some(x);
                                break;
                            }
                            Err(_) => conn = None,
                        }
                    }
                    let ev = match r {
                        Some(Ok(d)) if cmd == "get_cookies" => json!({ "ev": "cookies", "data": d }),
                        Some(Ok(_)) => continue,
                        Some(Err(e)) => json!({ "ev": "error", "data": { "text": e } }),
                        None => json!({ "ev": "gone" }),
                    };
                    if app.send(Msg::Remote(ev)).is_err() {
                        return;
                    }
                }
            })
            .expect("link thread");
        Link { tx }
    }

    pub fn send(&self, v: Value) {
        let _ = self.tx.send(v);
    }
}

/// Subscribes and forwards every event; `gone` when the service stops.
pub fn subscribe(ep: &str, app: Sender<Msg>) -> Result<Value, String> {
    let (hello, mut r) = ipc::Client::connect(ep)?.subscribe()?;
    check_version(&hello)?;
    std::thread::Builder::new()
        .name("ytune-events".into())
        .spawn(move || {
            let mut line = String::new();
            loop {
                line.clear();
                match r.read_line(&mut line) {
                    Ok(n) if n > 0 => {
                        if let Ok(v) = serde_json::from_str::<Value>(&line) {
                            if app.send(Msg::Remote(v)).is_err() {
                                return;
                            }
                        }
                    }
                    _ => {
                        let _ = app.send(Msg::Remote(json!({ "ev": "gone" })));
                        return;
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(hello)
}

pub fn check_version(hello: &Value) -> Result<(), String> {
    match hello["proto"].as_u64() {
        Some(v) if v == proto::PROTO_VERSION as u64 => Ok(()),
        v => Err(ytune_core::i18n::trf("Versão do serviço incompatível ({}): rode ytune off e tente de novo", &[&v.map(|v| v.to_string()).unwrap_or("?".into())])),
    }
}
