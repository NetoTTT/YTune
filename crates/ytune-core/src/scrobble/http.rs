// Tiny HTTP seam so the clients can be tested without network.
use std::time::Duration;

/// Status code + body text. Err = transport failure (DNS, timeout, TLS...).
pub type Resp = Result<(u16, String), String>;

pub trait Http {
    fn post_form(&self, url: &str, form: &[(String, String)]) -> Resp;
    fn get(&self, url: &str, headers: &[(&str, String)]) -> Resp;
    fn post_json(&self, url: &str, headers: &[(&str, String)], body: &serde_json::Value) -> Resp;
}

/// ureq agent with timeouts that returns 4xx/5xx as normal responses.
pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .build()
        .into()
}

fn read(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Resp {
    let mut r = r.map_err(|e| e.to_string())?;
    let code = r.status().as_u16();
    let body = r.body_mut().read_to_string().unwrap_or_default();
    Ok((code, body))
}

impl Http for ureq::Agent {
    fn post_form(&self, url: &str, form: &[(String, String)]) -> Resp {
        read(self.post(url).send_form(form.iter().map(|(k, v)| (k.as_str(), v.as_str()))))
    }
    fn get(&self, url: &str, headers: &[(&str, String)]) -> Resp {
        let mut r = self.get(url);
        for (k, v) in headers {
            r = r.header(*k, v);
        }
        read(r.call())
    }
    fn post_json(&self, url: &str, headers: &[(&str, String)], body: &serde_json::Value) -> Resp {
        let mut r = self.post(url);
        for (k, v) in headers {
            r = r.header(*k, v);
        }
        read(r.send_json(body))
    }
}
