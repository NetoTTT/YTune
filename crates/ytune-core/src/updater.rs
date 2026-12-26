// Update check / install, same contract as YTune Lite (tauri-plugin-updater): a `latest.json` on a
// GitHub release, an NSIS installer signed with minisign (the format `tauri signer` / `cargo packager
// signer` produce). Flow: check -> "Versão X disponível" -> on the user's click download to %TEMP%,
// verify the signature against the public key compiled in, run the installer in passive mode, quit.
//
// latest.json:
//   { "version": "0.2.0", "notes": "...", "pub_date": "...",
//     "platforms": { "windows-x86_64": { "url": "https://.../ytune-lite_0.2.0_x64-setup.exe",
//                                         "signature": "<conteúdo do .sig>" } } }
//
// The public key is NOT in the source: set YTUNE_UPDATER_PUBKEY at build time (base64 text of the
// minisign .pub file, exactly what goes into Tauri's "pubkey"). Without it, checking works but
// installing is refused. Private keys never live in this repo.
use crate::i18n::{tr, trf};
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;

pub const DEFAULT_URL: &str = "https://github.com/NetoTTT/YTune/releases/download/lite-updater/latest.json";


#[derive(Clone, Debug)]
pub struct Update {
    pub version: String,
    pub notes: String,
    pub url: String,
    pub signature: String,
}

/// "v1.2.3-beta" -> (1, 2, 3, is_release). Missing parts count as 0.
fn parse_ver(v: &str) -> (u64, u64, u64, bool) {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match v.split_once(['-', '+']) {
        Some((c, p)) => (c, !p.is_empty()),
        None => (v, false),
    };
    let mut it = core.split('.').map(|x| x.trim().parse::<u64>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0), !pre)
}

pub fn is_newer(remote: &str, local: &str) -> bool {
    parse_ver(remote) > parse_ver(local)
}

/// Parses a latest.json body; Some only when it is newer than `local` and has a Windows build.
pub fn parse_latest(j: &Value, local: &str) -> Result<Option<Update>, String> {
    let version = j["version"].as_str().ok_or_else(|| tr("latest.json sem \"version\""))?.to_string();
    if !is_newer(&version, local) {
        return Ok(None);
    }
    let p = ["windows-x86_64-nsis", "windows-x86_64"].iter().map(|k| &j["platforms"][*k]).find(|p| p.is_object())
        .ok_or_else(|| tr("latest.json sem build para Windows x64"))?;
    let url = p["url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://127.0.0.1"))
        .ok_or_else(|| tr("URL do instalador ausente ou insegura"))?.to_string();
    let signature = p["signature"].as_str().unwrap_or("").to_string();
    Ok(Some(Update { version, notes: j["notes"].as_str().unwrap_or("").to_string(), url, signature }))
}

/// Reads the feed and compares it with `local` (the running app's version).
pub fn check(agent: &ureq::Agent, url: &str, local: &str) -> Result<Option<Update>, String> {
    let r = (|| {
        let mut r = agent.get(url).call().map_err(|e| trf("falha ao buscar {}: {}", &[url, &e.to_string()]))?;
        let j: Value = r.body_mut().read_json().map_err(|e| trf("latest.json inválido: {}", &[&e.to_string()]))?;
        parse_latest(&j, local)
    })();
    crate::diag::ev!("update-check", {
        "feed": crate::diag::redact::url_lite(url), "ok": r.is_ok(), "newer": matches!(&r, Ok(Some(_))),
        "remote": r.as_ref().ok().and_then(|u| u.as_ref()).map(|u| u.version.clone()), "local": local,
        "flavor": crate::diag::FLAVOR, "err": r.as_ref().err().map(|e| e.chars().take(120).collect::<String>()),
    });
    r
}

/// Accepts the key/signature either as the base64 Tauri stores, or as the raw minisign text.
fn unwrap_b64(s: &str) -> Result<String, String> {
    use base64::Engine;
    let s = s.trim();
    if s.starts_with("untrusted comment:") {
        return Ok(s.to_string());
    }
    let raw = base64::engine::general_purpose::STANDARD.decode(s).map_err(|e| trf("base64 inválido: {}", &[&e.to_string()]))?;
    String::from_utf8(raw).map_err(|_| tr("texto inválido"))
}

pub fn verify(data: &[u8], signature: &str, pubkey: &str) -> Result<(), String> {
    if pubkey.trim().is_empty() {
        return Err(tr("chave pública do atualizador não configurada neste build"));
    }
    if signature.trim().is_empty() {
        return Err(tr("atualização sem assinatura"));
    }
    let pk_txt = unwrap_b64(pubkey).unwrap_or_else(|_| pubkey.trim().to_string());
    let pk = minisign_verify::PublicKey::decode(&pk_txt)
        .or_else(|_| minisign_verify::PublicKey::from_base64(pk_txt.trim()))
        .map_err(|e| trf("chave pública inválida: {}", &[&e.to_string()]))?;
    let sig = minisign_verify::Signature::decode(&unwrap_b64(signature)?).map_err(|e| trf("assinatura inválida: {}", &[&e.to_string()]))?;
    pk.verify(data, &sig, true).map_err(|_| tr("a assinatura do instalador não confere"))
}

/// Shown instead of the HTTP error when a release's asset answers 404: right after a release GitHub
/// may list the new version before its files are served.
pub fn just_released(version: &str) -> String {
    trf("A versão {} acabou de sair; o download ainda não está disponível. Tente de novo em alguns minutos.", &[version])
}

/// An asset that is not there (yet): HTTP 404.
pub fn is_not_found(e: &ureq::Error) -> bool {
    matches!(e, ureq::Error::StatusCode(404))
}

/// Downloads and verifies the installer; returns its path in %TEMP%. Nothing runs on failure.
pub fn download(agent: &ureq::Agent, up: &Update, pubkey: &str) -> Result<PathBuf, String> {
    if pubkey.trim().is_empty() {
        return Err(tr("chave pública do atualizador não configurada neste build"));
    }
    let mut r = agent.get(&up.url).call().map_err(|e| if is_not_found(&e) { just_released(&up.version) } else { trf("falha no download: {}", &[&e.to_string()]) })?;
    let mut data = Vec::new();
    r.body_mut().with_config().limit(300 << 20).reader().read_to_end(&mut data).map_err(|e| trf("falha no download: {}", &[&e.to_string()]))?;
    let sig = verify(&data, &up.signature, pubkey);
    crate::diag::ev!("update-install", { "step": "download", "asset": crate::diag::redact::url_lite(up.url.rsplit('/').next().unwrap_or("")), "bytes": data.len(), "signature_ok": sig.is_ok(), "version": up.version });
    sig?;
    let name = up.url.rsplit('/').next().filter(|n| n.ends_with(".exe") || n.ends_with(".msi")).unwrap_or("ytune-lite-setup.exe");
    let path = std::env::temp_dir().join(format!("ytune-lite-update-{}", up.version)).join(name);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&path, &data).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Starts the verified installer in passive mode (progress only, no questions). The caller quits.
/// Runs the installer and, once it has finished, opens the app again (the caller quits right after):
/// without the reopen the window just disappears and people keep waiting for it.
pub fn launch(path: &std::path::Path) -> Result<(), String> {
    let err = |e: std::io::Error| trf("não foi possível iniciar o instalador: {}", &[&e.to_string()]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let me = std::env::current_exe().map_err(err)?;
        let install = if path.extension().map(|e| e == "msi").unwrap_or(false) {
            format!("start \"\" /wait msiexec /i \"{}\" /passive", path.display())
        } else {
            format!("start \"\" /wait \"{}\" /P", path.display())
        };
        // cmd waits for the installer, then starts the (updated) app; /s keeps the inner quotes
        // the app quits right after this: a few seconds first so its executable is free
        let line = format!("/s /c \"ping -n 4 127.0.0.1 >nul & {install} & start \"\" \"{}\"\"", me.display());
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd.exe").raw_arg(line).creation_flags(CREATE_NO_WINDOW).spawn().map(|_| ()).map_err(err)
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new(path).arg("/P").spawn().map(|_| ()).map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn not_found_is_just_released() {
        assert!(is_not_found(&ureq::Error::StatusCode(404)));
        assert!(!is_not_found(&ureq::Error::StatusCode(500)));
        assert!(just_released("0.3.1").contains("0.3.1"));
    }

    #[test]
    fn versions() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0-beta", "0.1.0"));
        assert!(is_newer("0.1.0", "0.1.0-beta"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn latest() {
        let j = json!({ "version": "9.9.9", "notes": "Teste", "platforms": { "windows-x86_64": { "url": "https://exemplo.invalid/a.exe", "signature": "x" } } });
        let u = parse_latest(&j, "0.1.0").unwrap().unwrap();
        assert_eq!(u.version, "9.9.9");
        assert!(parse_latest(&json!({ "version": "0.0.1", "platforms": {} }), "0.1.0").unwrap().is_none());
        assert!(parse_latest(&json!({ "version": "9.0.0", "platforms": {} }), "0.1.0").is_err());
        let bad = json!({ "version": "9.0.0", "platforms": { "windows-x86_64": { "url": "http://exemplo.invalid/a.exe" } } });
        assert!(parse_latest(&bad, "0.1.0").is_err());
    }

    #[test]
    fn verify_refuses() {
        assert!(verify(b"abc", "x", "").is_err());
        assert!(verify(b"abc", "", "dW50cnVzdGVkIGNvbW1lbnQ6IHgK").is_err());
    }

    // Official minisign-verify test vector (public data, no private key involved).
    #[test]
    fn verify_vector() {
        let pk = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        let sig = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1633700835\tfile:test\tprehashed\nwLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==\n";
        assert!(verify(b"test", sig, pk).is_ok());
        assert!(verify(b"tesT", sig, pk).is_err());
    }
}
