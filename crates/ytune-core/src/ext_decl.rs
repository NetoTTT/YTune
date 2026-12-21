// Declarative tier of the extensions alpha (Linux / WebKitGTK): no extension runtime, so a MV3
// content blocker such as uBlock Origin Lite is applied from its precomputed files only.
//
// - Network: its static DNR rulesets (rulesets/main/<id>.json + rulesets/regex/<id>.json) converted to
//   a WebKit content-blocker rule list (`convert`). WebKit's url-filter is a small regex subset (no
//   alternation, no {m,n}, no lookaround, no \d), so DNR's urlFilter syntax is rewritten and regexFilters
//   that do not fit are dropped (counted). redirect / modifyHeaders and rules with request-method or
//   response-header conditions are dropped (counted). allowAllRequests on the player's hosts becomes an
//   ignore rule scoped with if-domain. Note: WebKit's if-domain/unless-domain match the TOP document's
//   host while DNR's initiatorDomains match the requesting frame; for the player (top document always
//   on HOSTS) this only differs inside third-party frames, accepted.
//   Giant requestDomains lists (EasyList/EasyPrivacy, tens of thousands of hosts) not scoped to the
//   player's hosts are skipped (`MAX_REQ_DOMAINS`, counted): they dominate compile time and memory.
// - Scriptlets: scriptlet-begin.js + the enabled rulesets of a world + scriptlet-end.js, as uBOL
//   registers them (`scriptlet_bundle`); each ruleset file finds its own hostnames, so no host list.
// - Specific cosmetic CSS: uBOL's css-specific.js needs its background worker (chrome.storage,
//   runtime.sendMessage), so the per-host lookup is done here (`specific_css`) for the player's hosts.
// Pure data work: the WebKit side (compile, cache, inject) is in ytune-service player/ext_linux.rs.
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Bump when the conversion changes: part of the compiled-list cache key.
pub const CONVERTER_VERSION: u32 = 2;
/// Block rules per compiled WebKit list (each list also repeats every ignore rule, see `chunks`).
pub const CHUNK: usize = 40_000;
/// Hard cap on converted rules (uBOL's defaults give ~120k, mostly EasyList/EasyPrivacy domain lists).
pub const MAX_RULES: usize = 200_000;
/// Rules with more requestDomains than this are skipped unless scoped to the player's hosts.
pub const MAX_REQ_DOMAINS: usize = 2_000;
/// Hosts the player loads: rules scoped to other sites (initiatorDomains) are left out.
pub const HOSTS: &[&str] = &["music.youtube.com", "www.youtube.com", "youtube.com", "m.youtube.com", "consent.youtube.com", "accounts.google.com", "consent.google.com", "www.google.com", "google.com"];
/// Hosts that get the specific cosmetic CSS.
pub const CSS_HOSTS: &[&str] = &["music.youtube.com", "www.youtube.com"];

const DOM_PREFIX: &str = r"^[a-z][a-z0-9.+-]*://([^/:]*\.)?";
const SEP: &str = "[^a-zA-Z0-9_.%-]";

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Stats {
    pub rules_in: usize,
    pub rules_out: usize,
    pub dropped_redirect: usize,
    pub dropped_headers: usize,
    pub dropped_allow_all: usize,
    pub dropped_conditions: usize,
    pub dropped_scope: usize,
    pub dropped_other_action: usize,
    pub bad_regex: usize,
    pub bad_filter: usize,
    pub dropped_budget: usize,
    pub dropped_big: usize,
    pub dropped_types: usize,
    pub allow_all: usize,
}

impl Stats {
    pub fn dropped(&self) -> usize {
        self.dropped_redirect + self.dropped_headers + self.dropped_allow_all + self.dropped_conditions + self.dropped_scope + self.dropped_other_action + self.bad_regex + self.bad_filter + self.dropped_budget + self.dropped_big + self.dropped_types
    }
}

// ---------------- url filters ----------------

fn is_meta(c: char) -> bool {
    matches!(c, '.' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '$' | '\\' | '|' | '*' | '^')
}

/// DNR urlFilter -> WebKit url-filter regexes (one, or two when a trailing `^` also has to match the
/// end of the URL). None when it cannot be expressed (non-ASCII).
pub fn url_filter(f: &str) -> Option<Vec<String>> {
    if !f.is_ascii() {
        return None;
    }
    let mut s = f;
    let mut out = String::new();
    let dom = s.starts_with("||");
    if dom {
        out.push_str(DOM_PREFIX);
        s = &s[2..];
    } else if let Some(r) = s.strip_prefix('|') {
        out.push('^');
        s = r;
    } else {
        s = s.trim_start_matches('*');
    }
    let end = !s.is_empty() && s.ends_with('|');
    if end {
        s = &s[..s.len() - 1];
    } else {
        s = s.trim_end_matches('*');
    }
    let trailing_sep = !end && s.ends_with('^');
    let body = if trailing_sep { &s[..s.len() - 1] } else { s };
    for c in body.chars() {
        match c {
            '*' => out.push_str(".*"),
            '^' => out.push_str(SEP),
            c if is_meta(c) => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    if trailing_sep {
        // `||host^`: a WebKit URL always has a path after the host, so the class alone is enough
        if dom && !body.contains('/') && !body.contains('*') {
            return Some(vec![format!("{out}{SEP}")]);
        }
        return Some(vec![format!("{out}{SEP}"), format!("{out}$")]);
    }
    if end {
        out.push('$');
    }
    if out.is_empty() {
        out.push_str(".*");
    }
    Some(vec![out])
}

/// RE2 regexFilter -> WebKit subset, or None.
pub fn regex_filter(re: &str) -> Option<String> {
    if !re.is_ascii() {
        return None;
    }
    let b: Vec<char> = re.chars().collect();
    let mut out = String::new();
    let mut class = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            '\\' => {
                let n = *b.get(i + 1)?;
                match n {
                    'd' => out.push_str(if class { "0-9" } else { "[0-9]" }),
                    'w' => out.push_str(if class { "A-Za-z0-9_" } else { "[A-Za-z0-9_]" }),
                    n if n.is_ascii_alphanumeric() => return None,
                    n => {
                        out.push('\\');
                        out.push(n);
                    }
                }
                i += 2;
                continue;
            }
            '[' if !class => {
                class = true;
                out.push('[');
                if b.get(i + 1) == Some(&'^') {
                    out.push('^');
                    i += 1;
                }
            }
            ']' if class => {
                class = false;
                out.push(']');
            }
            _ if class => out.push(c),
            '|' | '{' | '}' => return None,
            '(' => {
                if b.get(i + 1) == Some(&'?') {
                    if b.get(i + 2) == Some(&':') {
                        i += 2;
                    } else {
                        return None;
                    }
                }
                out.push('(');
            }
            '*' | '+' | '?' => {
                if b.get(i + 1) == Some(&'?') {
                    return None;
                }
                out.push(c);
            }
            '^' => {
                if i != 0 {
                    return None;
                }
                out.push('^');
            }
            '$' => {
                if i != b.len() - 1 {
                    return None;
                }
                out.push('$');
            }
            c => out.push(c),
        }
        i += 1;
    }
    if class {
        return None;
    }
    Some(out)
}

/// Does `p` stay inside what WebKit's content-blocker regex parser accepts?
pub fn webkit_ok(p: &str) -> bool {
    if !p.is_ascii() || p.is_empty() {
        return false;
    }
    let b: Vec<char> = p.chars().collect();
    let mut class = false;
    let mut depth = 0i32;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            '\\' => {
                match b.get(i + 1) {
                    Some(n) if !n.is_ascii_alphanumeric() => {}
                    _ => return false,
                }
                i += 2;
                continue;
            }
            '[' if !class => class = true,
            ']' if class => class = false,
            _ if class => {}
            '|' | '{' | '}' => return false,
            '(' => {
                if b.get(i + 1) == Some(&'?') {
                    return false;
                }
                depth += 1;
            }
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            '^' if i != 0 => return false,
            '$' if i != b.len() - 1 => return false,
            '*' | '+' | '?' if b.get(i + 1) == Some(&'?') => return false,
            _ => {}
        }
        i += 1;
    }
    !class && depth == 0
}

fn escape_domain(d: &str) -> String {
    d.chars().map(|c| if is_meta(c) { format!("\\{c}") } else { c.to_string() }).collect()
}

fn domain_pattern(d: &str) -> String {
    format!("{DOM_PREFIX}{}[:/]", escape_domain(d))
}

// ---------------- rule conversion ----------------
/// websockets, pings and the rest). Frames are handled apart (`type_variants`).
/// DNR type -> WebKit type. None for types WebKit cannot single out (ping, csp_report, websocket,
/// webtransport, webbundle, other): widening them to "raw" would turn e.g. easyprivacy's
/// `{domainType: thirdParty, resourceTypes: [ping]}` into "block every third-party fetch/XHR", which
/// blocks googlevideo and stalls playback. They are dropped from the list instead.
fn wk_type(t: &str) -> Option<&'static str> {
    match t {
        "stylesheet" => Some("style-sheet"),
        "script" => Some("script"),
        "image" => Some("image"),
        "font" => Some("font"),
        "media" => Some("media"),
        "xmlhttprequest" | "object" => Some("raw"),
        _ => None,
    }
}

const DNR_TYPES: &[&str] = &["main_frame", "sub_frame", "stylesheet", "script", "image", "font", "object", "xmlhttprequest", "ping", "csp_report", "media", "websocket", "webtransport", "webbundle", "other"];

/// WebKit (resource-type, load-context) variants of a DNR condition. WebKit has one "document" type for
/// main_frame and sub_frame, so frames get their own rule with load-context (child-frame for sub_frame
/// only, top-frame for main_frame only): a sub_frame rule must never block the player's top page. DNR's
/// default (no resourceTypes) is every type but main_frame; frames are left out then (as before: an
/// extra rule per filter for little gain), so only rules naming sub_frame block frames.
pub type Variant = (Vec<String>, Option<&'static str>);

fn type_variants(c: &Value) -> Vec<Variant> {
    let list: Vec<&str> = if let Some(t) = c["resourceTypes"].as_array() {
        t.iter().filter_map(|v| v.as_str()).collect()
    } else {
        let ex: Vec<&str> = c["excludedResourceTypes"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
        DNR_TYPES.iter().copied().filter(|t| *t != "main_frame" && *t != "sub_frame" && !ex.contains(t)).collect()
    };
    let main = list.contains(&"main_frame");
    let sub = list.contains(&"sub_frame");
    let others: BTreeSet<&str> = list.iter().filter(|t| **t != "main_frame" && **t != "sub_frame").filter_map(|t| wk_type(t)).collect();
    let mut v: Vec<Variant> = vec![];
    if !others.is_empty() {
        v.push((others.into_iter().map(String::from).collect(), None));
    }
    let doc = vec!["document".to_string()];
    match (main, sub) {
        (true, true) => v.push((doc, None)),
        (true, false) => v.push((doc, Some("top-frame"))),
        (false, true) => v.push((doc, Some("child-frame"))),
        _ => {}
    }
    v
}

/// A (registrable or longer) domain covering one of the player's hosts. A bare suffix such as "com"
/// is not: it would become if-domain "*com", i.e. every site.
fn relevant(d: &str) -> bool {
    d.contains('.') && !d.starts_with('.') && HOSTS.iter().any(|h| *h == d || h.ends_with(&format!(".{d}")) || d.ends_with(&format!(".{h}")))
}

fn wk_domains(list: &[String]) -> Vec<Value> {
    list.iter().map(|d| json!(format!("*{d}"))).collect()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str()).filter(|d| d.is_ascii()).map(|d| d.to_ascii_lowercase()).collect()).unwrap_or_default()
}

/// One converted rule with its ordering key: (DNR priority, 0 = block/make-https, 1 = ignore).
#[derive(Clone, Debug)]
pub struct Out {
    pub priority: i64,
    pub class: u8,
    pub rule: Value,
}

/// Converts one DNR rule (zero or more WebKit rules), counting what is dropped.
pub fn convert_rule(r: &Value, st: &mut Stats, out: &mut Vec<Out>) {
    st.rules_in += 1;
    let c = &r["condition"];
    let priority = r["priority"].as_i64().unwrap_or(1);
    let (action, class) = match r["action"]["type"].as_str().unwrap_or("") {
        "block" => ("block", 0u8),
        "upgradeScheme" => ("make-https", 0),
        "allow" => ("ignore-previous-rules", 1),
        "redirect" => {
            st.dropped_redirect += 1;
            return;
        }
        "modifyHeaders" => {
            st.dropped_headers += 1;
            return;
        }
        "allowAllRequests" => return allow_all(r, priority, st, out),
        _ => {
            st.dropped_other_action += 1;
            return;
        }
    };
    if ["requestMethods", "excludedRequestMethods", "responseHeaders", "excludedResponseHeaders", "tabIds", "excludedTabIds", "topDomains", "excludedTopDomains"].iter().any(|k| !c[*k].is_null()) {
        st.dropped_conditions += 1;
        return;
    }
    // scope: rules for other sites are not needed by the player
    let mut if_domains: Vec<String> = vec![];
    if !c["initiatorDomains"].is_null() {
        if_domains = strs(&c["initiatorDomains"]).into_iter().filter(|d| relevant(d)).collect();
        if if_domains.is_empty() {
            st.dropped_scope += 1;
            return;
        }
    }
    let excluded: Vec<String> = strs(&c["excludedInitiatorDomains"]);
    // url patterns
    let mut pats: Vec<String> = vec![];
    let req_domains = strs(&c["requestDomains"]);
    if req_domains.len() > MAX_REQ_DOMAINS && if_domains.is_empty() {
        st.dropped_big += 1;
        return;
    }
    if let Some(re) = c["regexFilter"].as_str() {
        match regex_filter(re) {
            Some(p) if req_domains.is_empty() => pats.push(p),
            _ => {
                st.bad_regex += 1;
                return;
            }
        }
    } else if let Some(f) = c["urlFilter"].as_str() {
        let Some(ps) = url_filter(f) else {
            st.bad_filter += 1;
            return;
        };
        if req_domains.is_empty() {
            pats = ps;
        } else if req_domains.len() <= 8 && !f.starts_with('|') {
            for d in &req_domains {
                for p in &ps {
                    let body = if p == ".*" { String::new() } else { format!(".*{p}") };
                    pats.push(format!("{}{body}", domain_pattern(d)));
                }
            }
        } else {
            st.bad_filter += 1;
            return;
        }
    } else if !req_domains.is_empty() {
        pats = req_domains.iter().map(|d| domain_pattern(d)).collect();
    } else {
        pats.push(".*".into());
    }
    if pats.iter().any(|p| !webkit_ok(p)) {
        st.bad_filter += 1;
        return;
    }
    let variants = type_variants(c);
    if variants.is_empty() {
        st.dropped_types += 1;
        return;
    }
    let load = match c["domainType"].as_str() {
        Some("thirdParty") => Some(json!(["third-party"])),
        Some("firstParty") => Some(json!(["first-party"])),
        _ => None,
    };
    let case = c["isUrlFilterCaseSensitive"].as_bool() == Some(true);
    let make = |pat: &str, act: &str, var: &Variant, ifd: Option<&[String]>, unless: Option<&[String]>| -> Value {
        let mut t = json!({ "url-filter": pat, "resource-type": var.0 });
        if case {
            t["url-filter-is-case-sensitive"] = json!(true);
        }
        if let Some(l) = &load {
            t["load-type"] = l.clone();
        }
        if let Some(ctx) = var.1 {
            t["load-context"] = json!([ctx]);
        }
        if let Some(d) = ifd.filter(|d| !d.is_empty()) {
            t["if-domain"] = json!(wk_domains(d));
        } else if let Some(d) = unless.filter(|d| !d.is_empty()) {
            t["unless-domain"] = json!(wk_domains(d));
        }
        json!({ "trigger": t, "action": { "type": act } })
    };
    let excluded_req = strs(&c["excludedRequestDomains"]);
    for var in &variants {
        for p in &pats {
            if !if_domains.is_empty() {
                out.push(Out { priority, class, rule: make(p, action, var, Some(&if_domains), None) });
                // WebKit forbids if-domain + unless-domain: exclusions under the kept domains follow as
                // ignore rules
                let ex: Vec<String> = excluded.iter().filter(|e| if_domains.iter().any(|d| *e == d || e.ends_with(&format!(".{d}")))).cloned().collect();
                if class == 0 && !ex.is_empty() {
                    out.push(Out { priority, class: 1, rule: make(p, "ignore-previous-rules", var, Some(&ex), None) });
                }
            } else {
                out.push(Out { priority, class, rule: make(p, action, var, None, Some(&excluded)) });
            }
        }
        if class == 0 {
            for d in &excluded_req {
                let ifd = if if_domains.is_empty() { None } else { Some(if_domains.as_slice()) };
                out.push(Out { priority, class: 1, rule: make(&domain_pattern(d), "ignore-previous-rules", var, ifd, None) });
            }
        }
    }
}

/// allowAllRequests (uBOL: `@@||site^$document` and site exceptions): every request of a page on one
/// of the player's hosts is allowed -> ignore-previous-rules on everything, if-domain = those hosts.
/// Exceptions for other sites are not needed (counted as scope); other shapes are dropped (counted).
fn allow_all(r: &Value, priority: i64, st: &mut Stats, out: &mut Vec<Out>) {
    let c = &r["condition"];
    let doms = strs(&c["requestDomains"]);
    if doms.is_empty() || !c["urlFilter"].is_null() || !c["regexFilter"].is_null() {
        st.dropped_allow_all += 1;
        return;
    }
    let mine: Vec<String> = doms.into_iter().filter(|d| relevant(d)).collect();
    if mine.is_empty() {
        st.dropped_scope += 1;
        return;
    }
    st.allow_all += 1;
    out.push(Out { priority, class: 1, rule: json!({ "trigger": { "url-filter": ".*", "if-domain": wk_domains(&mine) }, "action": { "type": "ignore-previous-rules" } }) });
}

/// Converts DNR rules to one ordered WebKit rule list: ascending priority, blocks before ignores at
/// each priority (DNR: allow beats block at equal priority, a higher priority wins).
pub fn convert_out(rules: &[Value]) -> (Vec<Out>, Stats) {
    let mut st = Stats::default();
    let mut out = vec![];
    for r in rules {
        convert_rule(r, &mut st, &mut out);
    }
    if out.len() > MAX_RULES {
        // every ignore is kept (cutting one over-blocks); blocks are cut lowest priority first
        let (mut blocks, ignores): (Vec<Out>, Vec<Out>) = out.into_iter().partition(|o| o.class == 0);
        let room = MAX_RULES.saturating_sub(ignores.len());
        blocks.sort_by_key(|o| std::cmp::Reverse(o.priority));
        st.dropped_budget = blocks.len().saturating_sub(room);
        blocks.truncate(room);
        out = blocks;
        out.extend(ignores);
    }
    out.sort_by_key(|o| (o.priority, o.class));
    st.rules_out = out.len();
    (out, st)
}

/// convert_out, rules only.
pub fn convert(rules: &[Value]) -> (Vec<Value>, Stats) {
    let (out, st) = convert_out(rules);
    (out.into_iter().map(|o| o.rule).collect(), st)
}

/// Splits ordered rules into WebKit lists as JSON texts. `ignore-previous-rules` only acts inside its
/// own list, so the block rules are split in CHUNK-sized parts and every list gets all the ignore
/// rules too, re-ordered by priority with its blocks.
pub fn chunks(rules: &[Out]) -> Vec<String> {
    let (blocks, ignores): (Vec<&Out>, Vec<&Out>) = rules.iter().partition(|o| o.class == 0);
    if blocks.is_empty() {
        return if ignores.is_empty() { vec![] } else { vec![serde_json::to_string(&ignores.iter().map(|o| &o.rule).collect::<Vec<_>>()).unwrap_or_default()] };
    }
    blocks
        .chunks(CHUNK)
        .map(|c| {
            let mut list: Vec<&Out> = c.iter().copied().chain(ignores.iter().copied()).collect();
            list.sort_by_key(|o| (o.priority, o.class));
            serde_json::to_string(&list.iter().map(|o| &o.rule).collect::<Vec<_>>()).unwrap_or_default()
        })
        .collect()
}

// ---------------- package ----------------

/// A uBOL-style package usable by the declarative tier: MV3 with declarative_net_request and
/// rulesets/ruleset-details.json.
pub fn detect(dir: &Path) -> bool {
    let Some(root) = crate::ext::package_root(dir) else { return false };
    let Ok(m) = std::fs::read_to_string(root.join("manifest.json")) else { return false };
    let Ok(m) = serde_json::from_str::<Value>(m.trim_start_matches('\u{feff}')) else { return false };
    m["declarative_net_request"]["rule_resources"].is_array() && root.join("rulesets").join("ruleset-details.json").is_file()
}

fn read_json(p: &Path) -> Option<Value> {
    serde_json::from_str(std::fs::read_to_string(p).ok()?.trim_start_matches('\u{feff}')).ok()
}

/// Rulesets on by default: enabled in the manifest, plus the regional ones of the UI language
/// (`lang`, 2 letters), as uBOL picks them from the browser language.
pub fn default_rulesets(root: &Path, lang: &str) -> Vec<String> {
    let mut on: Vec<String> = vec![];
    if let Some(m) = read_json(&root.join("manifest.json")) {
        for r in m["declarative_net_request"]["rule_resources"].as_array().into_iter().flatten() {
            if r["enabled"].as_bool() == Some(true) {
                if let Some(id) = r["id"].as_str() {
                    on.push(id.to_string());
                }
            }
        }
    }
    if let Some(d) = read_json(&root.join("rulesets").join("ruleset-details.json")) {
        for r in d.as_array().into_iter().flatten() {
            let id = r["id"].as_str().unwrap_or("");
            let langs = r["lang"].as_str().unwrap_or("");
            if !id.is_empty() && !lang.is_empty() && langs.split_whitespace().any(|l| l == lang) && !on.iter().any(|x| x == id) {
                on.push(id.to_string());
            }
        }
    }
    on
}

/// The DNR rules of the given rulesets (main + regex files).
pub fn load_rules(root: &Path, rulesets: &[String]) -> Vec<Value> {
    let mut all = vec![];
    for id in rulesets {
        for sub in ["main", "regex"] {
            if let Some(Value::Array(a)) = read_json(&root.join("rulesets").join(sub).join(format!("{id}.json"))) {
                all.extend(a);
            }
        }
    }
    all
}

/// Cache key of the compiled lists: manifest version, rulesets used (with the size and mtime of their
/// files, no content read: this runs at every player start) + converter version.
pub fn cache_key(root: &Path, rulesets: &[String]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(format!("c{CONVERTER_VERSION}|{}|", HOSTS.join(",")));
    if let Some(m) = read_json(&root.join("manifest.json")) {
        h.update(m["version"].as_str().unwrap_or("").as_bytes());
    }
    for id in rulesets {
        h.update(format!("|{id}"));
        for sub in ["main", "regex"] {
            if let Ok(md) = std::fs::metadata(root.join("rulesets").join(sub).join(format!("{id}.json"))) {
                let mt = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
                h.update(format!(":{sub}:{}:{mt}", md.len()));
            }
        }
    }
    format!("ubol-{}-c{CONVERTER_VERSION}", &hex::encode(h.finalize())[..12])
}

/// World folder name of `world` ("MAIN" / "ISOLATED").
fn world_dir(world: &str) -> &'static str {
    if world == "ISOLATED" {
        "isolated"
    } else {
        "main"
    }
}

/// Rulesets (in `enabled` order) that have scriptlets for `world`, from scriptlet-details.json.
pub fn scriptlet_rulesets(details: &Value, world: &str, enabled: &[String]) -> Vec<String> {
    let mut has: HashMap<&str, bool> = HashMap::new();
    for e in details.as_array().into_iter().flatten() {
        if let (Some(id), Some(w)) = (e[0].as_str(), e[1][world].as_array()) {
            has.insert(id, !w.is_empty());
        }
    }
    enabled.iter().filter(|id| has.get(id.as_str()).copied().unwrap_or(false)).cloned().collect()
}

/// begin + enabled rulesets of `world` + end, as one script (None when there is nothing to run).
pub fn scriptlet_bundle(root: &Path, world: &str, enabled: &[String]) -> Option<(String, usize)> {
    let details = read_json(&root.join("rulesets").join("scriptlet-details.json"))?;
    let ids = scriptlet_rulesets(&details, world, enabled);
    if ids.is_empty() {
        return None;
    }
    let dir: PathBuf = root.join("rulesets").join("scripting").join("scriptlet").join(world_dir(world));
    let mut s = std::fs::read_to_string(dir.join("scriptlet-begin.js")).ok()?;
    let mut n = 0;
    for id in &ids {
        if let Ok(t) = std::fs::read_to_string(dir.join(format!("{id}.js"))) {
            s.push_str("\n;\n");
            s.push_str(&t);
            n += 1;
        }
    }
    s.push_str("\n;\n");
    s.push_str(&std::fs::read_to_string(dir.join("scriptlet-end.js")).ok()?);
    Some((s, n))
}

/// uBOL's hostname contexts of `host`: every suffix ("music.youtube.com", "youtube.com", "com") and
/// entity forms ("music.youtube.*", "youtube.*").
pub fn host_contexts(host: &str) -> (Vec<String>, Vec<String>) {
    let labels: Vec<&str> = host.split('.').collect();
    let mut names = vec![];
    let mut ents = vec![];
    for i in 0..labels.len() {
        names.push(labels[i..].join("."));
        if labels.len() - i >= 2 {
            ents.push(format!("{}.*", labels[i..labels.len() - 1].join(".")));
        }
    }
    (names, ents)
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct CssStats {
    pub selectors: usize,
    pub procedural: usize,
    pub exceptions: usize,
}

fn add_list(data: &Value, ilist: i64, sel: &mut BTreeSet<String>, exc: &mut BTreeSet<String>) {
    if ilist < 0 {
        return;
    }
    let Some(list) = data["selectorLists"][ilist as usize].as_str() else { return };
    for i in list.split(',').filter_map(|x| x.trim().parse::<i64>().ok()) {
        if i >= 0 {
            if let Some(s) = data["selectors"][i as usize].as_str() {
                sel.insert(s.to_string());
            }
        } else if let Some(s) = data["selectors"][(!i) as usize].as_str() {
            exc.insert(s.to_string());
        }
    }
}

/// Specific cosmetic CSS of `host` from rulesets/scripting/specific/<id>.json (port of uBOL's
/// css-specific.js lookup): plain selectors hidden, cssable style actions applied, procedural ones
/// skipped (counted).
pub fn specific_css_from(datas: &[Value], host: &str) -> (String, CssStats) {
    let (names, ents) = host_contexts(host);
    let mut sel = BTreeSet::new();
    let mut exc = BTreeSet::new();
    for data in datas {
        let hosts = data["hostnames"].as_array().cloned().unwrap_or_default();
        let mut wanted: Vec<&String> = names.iter().collect();
        if data["hasEntities"].as_bool() == Some(true) {
            wanted.extend(ents.iter());
        }
        for (i, h) in hosts.iter().enumerate() {
            let Some(h) = h.as_str() else { continue };
            if !wanted.iter().any(|w| w.as_str() == h) {
                continue;
            }
            match &data["selectorListRefs"][i] {
                Value::Number(n) => add_list(data, n.as_i64().unwrap_or(-1), &mut sel, &mut exc),
                Value::String(s) => {
                    for x in s.split(',').filter_map(|x| x.trim().parse::<i64>().ok()) {
                        add_list(data, x, &mut sel, &mut exc);
                    }
                }
                _ => {}
            }
        }
        // "regexes" (hostname regexes) are rare and site-specific: not matched here
    }
    let mut st = CssStats { exceptions: exc.len(), ..Default::default() };
    let mut css = String::new();
    for s in sel.iter().filter(|s| !exc.contains(*s)) {
        if s.starts_with('{') {
            let v: Value = serde_json::from_str(s).unwrap_or_default();
            if v["action"][0].as_str() == Some("style") && v["tasks"].is_null() {
                if let (Some(q), Some(decl)) = (v["selector"].as_str(), v["action"][1].as_str()) {
                    let decls: Vec<String> = decl.split(';').map(str::trim).filter(|d| !d.is_empty()).map(|d| format!("{d} !important")).collect();
                    if decls.is_empty() {
                        st.procedural += 1;
                        continue;
                    }
                    css.push_str(&format!("{q}{{{}}}\n", decls.join(";")));
                    st.selectors += 1;
                    continue;
                }
            }
            st.procedural += 1;
        } else {
            css.push_str(&format!("{s}{{display:none!important}}\n"));
            st.selectors += 1;
        }
    }
    (css, st)
}

/// specific_css_from over the package files of `enabled`.
pub fn specific_css(root: &Path, enabled: &[String], host: &str) -> (String, CssStats) {
    let datas: Vec<Value> = enabled.iter().filter_map(|id| read_json(&root.join("rulesets").join("scripting").join("specific").join(format!("{id}.json")))).collect();
    specific_css_from(&datas, host)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(r: Value) -> (Vec<Value>, Stats) {
        convert(&[r])
    }

    #[test]
    fn url_filter_golden() {
        assert_eq!(url_filter("||ads.com^").unwrap(), vec![format!(r"{DOM_PREFIX}ads\.com{SEP}")]);
        assert_eq!(url_filter("|https://x/*.js|").unwrap(), vec![r"^https://x/.*\.js$".to_string()]);
        assert_eq!(url_filter("*&ad=").unwrap(), vec!["&ad=".to_string()]);
        assert_eq!(url_filter("/ads/banner^").unwrap(), vec![format!("/ads/banner{SEP}"), "/ads/banner$".to_string()]);
        assert_eq!(url_filter("||a.com/x?y=(1)").unwrap(), vec![format!(r"{DOM_PREFIX}a\.com/x\?y=\(1\)")]);
        assert_eq!(url_filter("||a.com^*/ad|").unwrap(), vec![format!(r"{DOM_PREFIX}a\.com{SEP}.*/ad$")]);
        assert!(url_filter("||ä.com").is_none());
        for f in ["||ads.com^", "|https://x/*.js|", "*&ad=", "/a^b", "||x.y^$", "a{1}|"] {
            for p in url_filter(f).unwrap() {
                assert!(webkit_ok(&p), "{f} -> {p}");
            }
        }
    }

    #[test]
    fn regex_golden() {
        assert_eq!(regex_filter(r"^https://a\.com/\d+/(?:x)").unwrap(), r"^https://a\.com/[0-9]+/(x)");
        assert_eq!(regex_filter(r"[\w-]+\.js$").unwrap(), r"[A-Za-z0-9_-]+\.js$");
        for bad in [r"a|b", r"a{2}", r"(?=x)", r"\b", r"a\1", r"a+?", r"x^", r"$x", "é"] {
            assert!(regex_filter(bad).is_none(), "{bad}");
        }
        assert!(!webkit_ok("a|b") && !webkit_ok("(?:a)") && !webkit_ok(r"\d") && webkit_ok(r"^a[|]\.b$"));
    }

    #[test]
    fn resource_types_and_domains() {
        let (v, st) = conv(json!({"id":1,"priority":10,"action":{"type":"block"},"condition":{"urlFilter":"||ads.com^","resourceTypes":["script","xmlhttprequest","sub_frame","ping"],"domainType":"thirdParty","initiatorDomains":["youtube.com","example.org"],"excludedInitiatorDomains":["music.youtube.com","foo.org"]}}));
        assert_eq!(st.rules_out, 4);
        assert_eq!(v[0]["trigger"]["resource-type"], json!(["raw", "script"]));
        // ping is never widened to raw
        let (v, _) = conv(json!({"action":{"type":"block"},"condition":{"urlFilter":"/x/","resourceTypes":["ping","script"]}}));
        assert_eq!((v.len(), &v[0]["trigger"]["resource-type"]), (1, &json!(["script"])));
        assert!(v[0]["trigger"]["load-context"].is_null());
        assert_eq!(v[0]["trigger"]["load-type"], json!(["third-party"]));
        assert_eq!(v[0]["trigger"]["if-domain"], json!(["*youtube.com"]));
        assert!(v[0]["trigger"]["unless-domain"].is_null());
        // sub_frame only: never the top page
        assert_eq!(v[1]["trigger"]["resource-type"], json!(["document"]));
        assert_eq!(v[1]["trigger"]["load-context"], json!(["child-frame"]));
        assert_eq!(v[2]["action"]["type"], "ignore-previous-rules");
        assert_eq!(v[2]["trigger"]["if-domain"], json!(["*music.youtube.com"]));
        let (v, _) = conv(json!({"action":{"type":"block"},"condition":{"urlFilter":"/x/","resourceTypes":["main_frame"]}}));
        assert_eq!((v.len(), &v[0]["trigger"]["load-context"]), (1, &json!(["top-frame"])));
        let (v, _) = conv(json!({"action":{"type":"block"},"condition":{"urlFilter":"/x/","resourceTypes":["main_frame","sub_frame"]}}));
        assert_eq!(v.len(), 1);
        assert!(v[0]["trigger"]["load-context"].is_null());
        // a bare suffix is not one of the player's hosts
        let (v, st) = conv(json!({"action":{"type":"block"},"condition":{"urlFilter":"/ad/","initiatorDomains":["com"]}}));
        assert!(v.is_empty() && st.dropped_scope == 1);
        // excluded types -> complement, no main_frame/sub_frame
        let (v, _) = conv(json!({"action":{"type":"block"},"condition":{"urlFilter":"/ad/","excludedResourceTypes":["script","image"]}}));
        assert_eq!(v[0]["trigger"]["resource-type"], json!(["font", "media", "raw", "style-sheet"]));
        // default types leave documents out
        let (v, _) = conv(json!({"action":{"type":"block"},"condition":{"urlFilter":"/ad/","excludedInitiatorDomains":["x.com"]}}));
        assert!(!v[0]["trigger"]["resource-type"].as_array().unwrap().contains(&json!("document")));
        assert_eq!(v[0]["trigger"]["unless-domain"], json!(["*x.com"]));
        // other sites only: dropped
        let (v, st) = conv(json!({"action":{"type":"block"},"condition":{"urlFilter":"/ad/","initiatorDomains":["example.org"]}}));
        assert!(v.is_empty() && st.dropped_scope == 1);
    }

    #[test]
    fn unmappable_types_dropped() {
        // easyprivacy 7479: would have been "block every third-party raw load" (googlevideo -> 0:00)
        let (v, st) = conv(json!({"id":7479,"priority":1,"action":{"type":"block"},"condition":{"domainType":"thirdParty","resourceTypes":["ping"]}}));
        assert!(v.is_empty());
        assert_eq!((st.dropped_types, st.dropped()), (1, 1));
        for t in ["csp_report", "websocket", "webtransport", "webbundle", "other"] {
            let (v, st) = conv(json!({"action":{"type":"block"},"condition":{"urlFilter":"/x/","resourceTypes":[t]}}));
            assert!(v.is_empty() && st.dropped_types == 1, "{t}");
        }
        let (v, st) = conv(json!({"action":{"type":"allow"},"condition":{"urlFilter":"/x/","resourceTypes":["ping","image"]}}));
        assert_eq!((v[0]["trigger"]["resource-type"].clone(), st.dropped_types), (json!(["image"]), 0));
        // 7436: '[' and ']' are literal, not a character class
        let ps = url_filter("[::]^").unwrap();
        assert_eq!(ps, vec![format!(r"\[::\]{SEP}"), r"\[::\]$".to_string()]);
        for p in &ps {
            assert!(webkit_ok(p), "{p}");
        }
    }

    #[test]
    fn no_blanket_third_party_raw_block() {
        let shapes = [json!(["ping"]), json!(["csp_report", "other"]), json!(["xmlhttprequest"]), json!(["ping", "websocket", "media"])];
        let rules: Vec<Value> = shapes.iter().map(|t| json!({"action":{"type":"block"},"condition":{"domainType":"thirdParty","resourceTypes":t}})).collect();
        let (v, _) = convert(&rules);
        for r in &v {
            let t = &r["trigger"];
            let broad = t["resource-type"].as_array().unwrap().iter().any(|x| x == "raw" || x == "fetch");
            let blanket = t["url-filter"] == ".*" && t["load-type"] == json!(["third-party"]) && t["if-domain"].is_null();
            // only an explicit xmlhttprequest rule may (DNR semantics) be that broad
            if r["action"]["type"] == "block" && broad && blanket {
                assert_eq!(t["resource-type"], json!(["raw"]), "{r}");
            }
        }
        assert_eq!(v.iter().filter(|r| r["trigger"]["resource-type"].as_array().unwrap().contains(&json!("raw"))).count(), 1);
    }

    #[test]
    fn request_domains_and_exclusions() {
        let (v, _) = conv(json!({"action":{"type":"block"},"condition":{"requestDomains":["a.com","b.net"],"excludedRequestDomains":["ok.a.com"]}}));
        assert_eq!(v.len(), 3);
        assert_eq!(v[0]["trigger"]["url-filter"], format!(r"{DOM_PREFIX}a\.com[:/]"));
        assert_eq!(v[2]["action"]["type"], "ignore-previous-rules");
        assert_eq!(v[2]["trigger"]["url-filter"], format!(r"{DOM_PREFIX}ok\.a\.com[:/]"));
        let (v, _) = conv(json!({"action":{"type":"block"},"condition":{"urlFilter":"/pixel","requestDomains":["a.com"]}}));
        assert_eq!(v[0]["trigger"]["url-filter"], format!(r"{DOM_PREFIX}a\.com[:/].*/pixel"));
    }

    #[test]
    fn order_and_drops() {
        let rules = vec![
            json!({"priority":30,"action":{"type":"allow"},"condition":{"urlFilter":"||ok.com^"}}),
            json!({"priority":10,"action":{"type":"block"},"condition":{"urlFilter":"||ok.com^"}}),
            json!({"priority":30,"action":{"type":"block"},"condition":{"urlFilter":"||hi.com^"}}),
            json!({"priority":10,"action":{"type":"upgradeScheme"},"condition":{"urlFilter":"||s.com^"}}),
            json!({"action":{"type":"redirect","redirect":{"extensionPath":"/x.js"}},"condition":{"urlFilter":"x"}}),
            json!({"action":{"type":"modifyHeaders"},"condition":{"urlFilter":"x"}}),
            json!({"action":{"type":"allowAllRequests"},"condition":{"urlFilter":"x"}}),
            json!({"action":{"type":"allowAllRequests"},"condition":{"requestDomains":["example.org"],"resourceTypes":["main_frame"]}}),
            json!({"action":{"type":"block"},"condition":{"urlFilter":"x","requestMethods":["post"]}}),
            json!({"action":{"type":"block"},"condition":{"regexFilter":"a|b"}}),
        ];
        let (v, st) = convert(&rules);
        let acts: Vec<&str> = v.iter().map(|r| r["action"]["type"].as_str().unwrap()).collect();
        assert_eq!(acts, vec!["block", "make-https", "block", "ignore-previous-rules"]);
        assert_eq!(st.rules_in, 10);
        assert_eq!(st.dropped_scope, 1);
        assert_eq!(st.rules_out, 4);
        assert_eq!((st.dropped_redirect, st.dropped_headers, st.dropped_allow_all, st.dropped_conditions, st.bad_regex), (1, 1, 1, 1, 1));
        assert_eq!(st.dropped(), 6);
    }

    #[test]
    fn allow_all_requests() {
        let rules = vec![
            json!({"priority":10,"action":{"type":"block"},"condition":{"urlFilter":"/ad/"}}),
            json!({"priority":20,"action":{"type":"allowAllRequests"},"condition":{"requestDomains":["youtube.com","example.org"],"resourceTypes":["main_frame","sub_frame"]}}),
        ];
        let (v, st) = convert(&rules);
        assert_eq!(st.allow_all, 1);
        assert_eq!(v[1]["action"]["type"], "ignore-previous-rules");
        assert_eq!(v[1]["trigger"]["url-filter"], ".*");
        assert_eq!(v[1]["trigger"]["if-domain"], json!(["*youtube.com"]));
    }

    #[test]
    fn size_budget() {
        // shaped like uBOL's defaults: ~85k filters, giant EasyList/EasyPrivacy domain lists, 1.5k
        // allows; must convert fast and split with the allows in every list
        let mut rules: Vec<Value> = (0..85_000).map(|i| json!({"priority":10,"action":{"type":"block"},"condition":{"urlFilter":format!("||ad{i}.example^")}})).collect();
        rules.push(json!({"priority":10,"action":{"type":"block"},"condition":{"requestDomains":(0..48_880).map(|i| format!("bad{i}.test")).collect::<Vec<_>>()}}));
        rules.push(json!({"priority":10,"action":{"type":"block"},"condition":{"requestDomains":(0..1_500).map(|i| format!("small{i}.test")).collect::<Vec<_>>()}}));
        rules.extend((0..1_500).map(|i| json!({"priority":30,"action":{"type":"allow"},"condition":{"urlFilter":format!("||ok{i}.example^")}})));
        let t = std::time::Instant::now();
        let (v, st) = convert_out(&rules);
        assert_eq!((st.rules_out, st.dropped_big), (88_000, 1));
        assert!(v.iter().all(|o| webkit_ok(o.rule["trigger"]["url-filter"].as_str().unwrap())));
        let c = chunks(&v);
        assert_eq!(c.len(), 3);
        for l in &c {
            let l: Vec<Value> = serde_json::from_str(l).unwrap();
            assert!(l.len() <= CHUNK + 1_500);
            assert_eq!(l.last().unwrap()["action"]["type"], "ignore-previous-rules");
            assert_eq!(l.iter().filter(|r| r["action"]["type"] == "ignore-previous-rules").count(), 1_500);
        }
        assert!(t.elapsed().as_secs() < 30);
        // scoped to the player's hosts: kept even when giant
        let (_, st) = conv(json!({"action":{"type":"block"},"condition":{"initiatorDomains":["youtube.com"],"requestDomains":(0..3_000).map(|i| format!("x{i}.test")).collect::<Vec<_>>()}}));
        assert_eq!((st.rules_out, st.dropped_big), (3_000, 0));
    }

    #[test]
    fn budget_keeps_allows() {
        // over the cap: every allow stays, the lowest-priority blocks go first
        let mut rules: Vec<Value> = vec![json!({"priority":1,"action":{"type":"allow"},"condition":{"urlFilter":"||ok.example^"}})];
        rules.extend((0..MAX_RULES).map(|i| json!({"priority":5,"action":{"type":"block"},"condition":{"urlFilter":format!("/b{i}/")}})));
        rules.extend((0..5).map(|i| json!({"priority":9,"action":{"type":"block"},"condition":{"urlFilter":format!("/hi{i}/")}})));
        rules.push(json!({"priority":2,"action":{"type":"allow"},"condition":{"urlFilter":"||ok2.example^"}}));
        let (v, st) = convert_out(&rules);
        assert_eq!((st.rules_out, st.dropped_budget), (MAX_RULES, 7));
        assert_eq!(v.iter().filter(|o| o.class == 1).count(), 2);
        assert_eq!(v.iter().filter(|o| o.priority == 9).count(), 5);
    }

    #[test]
    fn scriptlets_order() {
        let d = std::env::temp_dir().join(format!("ytune-decl-{}", std::process::id()));
        let w = d.join("rulesets/scripting/scriptlet/main");
        std::fs::create_dir_all(&w).unwrap();
        std::fs::write(d.join("rulesets/scriptlet-details.json"), r#"[["b",{"MAIN":["*"]}],["a",{"MAIN":["x.com"],"ISOLATED":["*"]}],["c",{"ISOLATED":["*"]}]]"#).unwrap();
        for (f, t) in [("scriptlet-begin.js", "BEGIN"), ("scriptlet-end.js", "END"), ("a.js", "A"), ("b.js", "B")] {
            std::fs::write(w.join(f), t).unwrap();
        }
        let en = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let (s, n) = scriptlet_bundle(&d, "MAIN", &en).unwrap();
        assert_eq!(n, 2);
        assert_eq!(s, "BEGIN\n;\nA\n;\nB\n;\nEND");
        assert!(scriptlet_bundle(&d, "MAIN", &["c".to_string()]).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn css_lookup() {
        let (n, e) = host_contexts("music.youtube.com");
        assert_eq!(n, vec!["music.youtube.com", "youtube.com", "com"]);
        assert_eq!(e, vec!["music.youtube.*", "youtube.*"]);
        let data = json!({
            "selectors": ["#ad", ".promo", "{\"selector\":\"body\",\"action\":[\"style\",\"overflow:auto\"],\"cssable\":true}", "{\"selector\":\"div\",\"tasks\":[[\"has-text\",\"Ad\"]]}", ".keep", "{\"selector\":\"html\",\"action\":[\"style\",\"top:0; position:static;\"]}"],
            "selectorLists": ["0,1,5", "-2", "2,3", "4"],
            "selectorListRefs": [3, 0, 1, 2],
            "hostnames": ["example.com", "youtube.com", "music.youtube.com", "youtube.*"],
            "hasEntities": true, "regexes": []
        });
        let (css, st) = specific_css_from(&[data], "music.youtube.com");
        assert_eq!(css, "#ad{display:none!important}\nbody{overflow:auto !important}\nhtml{top:0 !important;position:static !important}\n");
        assert_eq!(st, CssStats { selectors: 3, procedural: 1, exceptions: 1 });
    }

    #[test]
    fn catalog_linux_tier() {
        let c = crate::ext::parse_catalog(r#"{"schema":1,"extensions":[{"id":"ubol","name":"u","version":"1","platforms":["windows","linux"],"tiers":{"linux":"declarative"},"package":{"url":"https://e/u.zip","sha256":"00"}}]}"#).unwrap();
        let v = c.visible("linux", "0.2.9");
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].tiers.get("linux").map(String::as_str), Some("declarative"));
        assert_eq!(c.visible("windows", "0.2.9").len(), 1);
    }
}
