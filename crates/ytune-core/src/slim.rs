//! "yt-slim" (issue #7): trims parts of the YouTube Music page the hidden player never uses, so the
//! web process holds less JS heap / DOM. Every knob is switched by `YTUNE_SLIM_<ID>` (`1` on, `0` off);
//! [`DEFAULT_ON`] lists the ones on when the variable is absent. Only URL patterns, element names and
//! small stubs written by us live here: nothing of YouTube's own code.

/// Knobs on by default (measured winners). Everything else needs `YTUNE_SLIM_<ID>=1`.
pub const DEFAULT_ON: &[&str] = &[];

/// Whether knob `id` (e.g. "tel-loggevent") is on.
pub fn on(id: &str) -> bool {
    let k = format!("YTUNE_SLIM_{}", id.to_ascii_uppercase().replace('-', "_"));
    match std::env::var(&k) {
        Ok(v) => v != "0",
        Err(_) => DEFAULT_ON.contains(&id),
    }
}

/// URL-filter regexes (WebKit content-blocker syntax) per knob; blocked loads fail at once.
const BLOCKS: &[(&str, &[&str])] = &[
    ("tel-loggevent", &[
        "^https://[^/]*youtube\\.com/youtubei/v1/log_event",
        "^https://[^/]*youtube\\.com/csi_204",
        "/gen_204",
        "^https://[^/]*youtube\\.com/generate_204",
        "^https://play\\.google\\.com/log",
    ]),
    ("tel-qoe", &["/api/stats/qoe", "/api/stats/delayplay"]),
    ("ads-pings", &[
        "/pagead/conversion",
        "/pagead/viewthroughconversion",
        "^https://[^/]*youtube\\.com/pagead/id",
        "^https://googleads\\.g\\.doubleclick\\.net/pagead/id",
        "^https://static\\.doubleclick\\.net/instream/ad_status\\.js",
        "^https://www\\.googletagservices\\.com/",
        "^https://imasdk\\.googleapis\\.com/js/sdkloader/",
    ]),
    ("ui-fonts", &["^https://fonts\\.gstatic\\.com/", "^https://fonts\\.googleapis\\.com/"]),
    ("ui-lottie", &["/lottie-light\\.js", "/web-animations-next-lite\\.min\\.js"]),
    ("ui-livechat", &["/youtubei/v1/live_chat/"]),
    ("ui-browse-prefetch", &[
        "/youtubei/v1/guide",
        "/youtubei/v1/account/account_menu",
        "/youtubei/v1/music/get_search_suggestions",
    ]),
];

/// Extra content-blocker rules (JSON array body, without brackets; empty when none) and a short tag
/// naming the active set (the compiled filter is stored under a name that includes it).
pub fn rules() -> (String, String) {
    let mut out = Vec::new();
    let mut tag = String::new();
    for (i, (id, pats)) in BLOCKS.iter().enumerate() {
        if !on(id) {
            continue;
        }
        tag.push_str(&format!("{i:x}"));
        for p in pats.iter() {
            out.push(format!(r#"{{"trigger":{{"url-filter":{}}},"action":{{"type":"block"}}}}"#, serde_json::to_string(p).unwrap()));
        }
    }
    (out.join(","), tag)
}

const CSS_HIDE: &str = "ytmusic-search-page,ytmusic-section-list-renderer,ytmusic-carousel,\
ytmusic-immersive-header-renderer,ytmusic-visual-header-renderer,ytmusic-two-row-item-renderer,\
ytmusic-description-shelf-renderer,ytmusic-tastebuilder-shelf-renderer,ytmusic-statement-banner-renderer,\
#song-image,tp-yt-paper-tooltip,#lyrics";
const CSS_UPSELL: &str = "ytmusic-mealbar-promo-renderer,ytmusic-upsell-dialog-renderer,ytmusic-statement-banner-renderer";
const CE_SKIP: &str = "ytmusic-tastebuilder-shelf-renderer ytmusic-tastebuilder-item-renderer ytmusic-radio-builder-renderer \
ytmusic-radio-builder-item-renderer ytmusic-upload-progression ytmusic-uploads-complete ytmusic-upload-errors \
ytmusic-upload-ineligible ytmusic-unified-share-panel-renderer ytmusic-video-download-toast-renderer \
ytmusic-editable-playlist-detail-header-renderer ytmusic-setting-single-option-menu-renderer \
ytmusic-setting-read-only-item-renderer ytmusic-ypc-transaction-error-message-renderer \
ytmusic-statement-banner-renderer ytmusic-visual-header-renderer ytmusic-immersive-header-renderer \
ytmusic-card-shelf-header-basic-renderer ytmusic-chip-cloud-renderer ytmusic-chip-cloud-chip-renderer \
ytmusic-search-suggestion ytmusic-search-suggestions-section ytmusic-sort-filter-button-renderer \
ytmusic-multi-select-menu-bar ytmusic-description-shelf-renderer";

/// Document-start script for the active knobs (empty when none).
pub fn script() -> String {
    let mut s = String::new();
    if on("tel-loggevent") {
        // merge flags into every ytcfg.set call (ytcfg is (re)declared by an inline page script)
        s.push_str(r#"(()=>{const F={networkless_logging:false,web_csi_action_sampling_enabled:false,enable_web_tiered_gel:false,log_heartbeat_on_blur:false,web_attention_logging_enabled:false,enable_client_ve_spec_logging:false,polymer_enable_property_access_logging:false,nwl_csi_killswitch:true};
const fix=(c)=>{try{if(!c||c.__ytsl)return c;const o=c.set;if(typeof o!=='function')return c;c.set=function(...a){const r=o.apply(this,a);try{const e=c.get&&c.get('EXPERIMENT_FLAGS');if(e)Object.assign(e,F);}catch(_){}return r;};c.__ytsl=1;}catch(_){}return c;};
let v;try{Object.defineProperty(window,'ytcfg',{configurable:true,get(){return v;},set(x){v=fix(x);}});}catch(_){}})();
"#);
    }
    if on("tel-ytcsi-stub") {
        s.push_str(r#"(()=>{const n=function(){};const stub=new Proxy({},{get(t,k){if(k==='now')return ()=>performance.now();if(k==='gt')return ()=>0;if(k in t)return t[k];return n;},set(t,k,v){return true;}});
try{Object.defineProperty(window,'ytcsi',{configurable:true,get(){return stub;},set(){}});}catch(_){}
try{const P=Performance.prototype,m=P.mark,ms=P.measure,q=(x)=>typeof x==='string'&&(x.startsWith('yt')||x.startsWith('mark_'));P.mark=function(a,...r){return q(a)?undefined:m.call(this,a,...r);};P.measure=function(a,...r){return q(a)?undefined:ms.call(this,a,...r);};}catch(_){}})();
"#);
    }
    if on("ui-lottie") {
        s.push_str(r#"(()=>{const a=()=>{const o={};for(const k of ['play','stop','pause','destroy','addEventListener','removeEventListener','setSpeed','goToAndStop','goToAndPlay','playSegments','setDirection','resize','setSubframe'])o[k]=function(){};return o;};
try{Object.defineProperty(window,'lottie',{configurable:true,get(){return {loadAnimation:a,setQuality(){},destroy(){},stop(){},play(){}};},set(){}});}catch(_){}})();
"#);
    }
    if on("ui-ce-block") {
        s.push_str(&format!(r#"(()=>{{const S=new Set({:?}.split(' '));const d=CustomElementRegistry.prototype.define;
CustomElementRegistry.prototype.define=function(n,...r){{if(S.has(n)||String(n).startsWith('yt-live-chat-'))return;return d.call(this,n,...r);}};}})();
"#, CE_SKIP));
    }
    let mut css = String::new();
    if on("ui-css-hide") {
        css.push_str(CSS_HIDE);
        css.push_str("{display:none!important}");
    }
    if on("ui-mealbar-upsell") {
        css.push_str(CSS_UPSELL);
        css.push_str("{display:none!important}");
    }
    if !css.is_empty() {
        s.push_str(&format!(r#"(()=>{{const c=document.createElement('style');c.textContent={};const add=()=>{{const r=document.head||document.documentElement;if(!r)return false;r.appendChild(c);return true;}};if(!add())document.addEventListener('DOMContentLoaded',add,{{once:true}});}})();
"#, serde_json::to_string(&css).unwrap()));
    }
    s
}
