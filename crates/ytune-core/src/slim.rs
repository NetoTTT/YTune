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
    ("sw", &["^https://music\\.youtube\\.com/sw\\.js"]),
    ("gtm-block", &["^https?://www\\.googletagmanager\\.com/gtm\\.js", "^https?://www\\.googletagmanager\\.com/ns\\.html"]),
    ("payments-block", &["^https?://payments\\.youtube\\.com/payments/v4/js/integrator\\.js"]),
    ("log-urls", &[
        "^https://music\\.youtube\\.com/youtubei/v1/log_event",
        "^https://[^/]*\\.youtube\\.com/csi_204",
        "^https://[^/]*\\.google\\.com/gen_204",
        "^https://play\\.google\\.com/log",
    ]),
];

/// ytcfg EXPERIMENT_FLAGS overrides per knob (JS object literal bodies).
const FLAGS: &[(&str, &str)] = &[
    ("tel-loggevent", "networkless_logging:false,web_csi_action_sampling_enabled:false,enable_web_tiered_gel:false,log_heartbeat_on_blur:false,web_attention_logging_enabled:false,enable_client_ve_spec_logging:false,polymer_enable_property_access_logging:false,nwl_csi_killswitch:true"),
    ("exp-polymer-logging", "polymer_property_access_logging_debug:false,polymer_enable_property_access_logging:false,cow_logging_in_component_wrapper:false,web_enable_wiz_next_hover_logging:false,expectation_logging:false,web_flexible_menu_logging_rate_limit:true"),
    ("sw-off", "music_web_enable_service_worker:false"),
    ("prefetch-off", "web_prefetch_preload_video:false"),
    ("animations-off", "enable_player_bar_slide_up_animation:false,enable_music_web_cairo_voting_animation:false,enable_web_delhi_icons:false"),
    ("logging-off", "web_attention_logging_enabled:false,enable_attention_logging_measure_on_shown:false,enable_client_sli_logging:false,enable_observability_logging_web_remix:false,web_tracing_export_to_csi:false,web_csi_action_sampling_enabled:false,log_heartbeat_with_lifecycles:false,log_gel_compression_latency:false,web_enable_wiz_next_hover_logging:false,log_window_onerror_fraction:0,ytcsi_debug_max_size:0"),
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
    let flags: Vec<&str> = FLAGS.iter().filter(|(id, _)| on(id)).map(|(_, f)| *f).collect();
    if !flags.is_empty() {
        // merge flags into every ytcfg.set call (ytcfg is (re)declared by an inline page script)
        s.push_str(&format!(r#"(()=>{{const F={{{}}};
const fix=(c)=>{{try{{if(!c||c.__ytsl)return c;const o=c.set;if(typeof o!=='function')return c;c.set=function(...a){{try{{for(const x of a)if(x&&typeof x==='object'&&x.EXPERIMENT_FLAGS)Object.assign(x.EXPERIMENT_FLAGS,F);}}catch(_){{}}const r=o.apply(this,a);try{{const e=c.get&&c.get('EXPERIMENT_FLAGS');if(e)Object.assign(e,F);}}catch(_){{}}return r;}};c.__ytsl=1;}}catch(_){{}}return c;}};
let v;try{{Object.defineProperty(window,'ytcfg',{{configurable:true,get(){{return v;}},set(x){{v=fix(x);}}}});}}catch(_){{}}}})();
"#, flags.join(",")));
    }
    if on("sw") || on("sw-off") {
        s.push_str(r#"(()=>{try{const sw=navigator.serviceWorker;if(sw){sw.register=()=>Promise.reject(new Error('disabled'));if(sw.getRegistrations)sw.getRegistrations().then(r=>r.forEach(x=>x.unregister())).catch(()=>{});}}catch(_){}})();
"#);
    }
    if on("gtm-block") {
        s.push_str("(()=>{try{if(!window.dataLayer)window.dataLayer=[];}catch(_){}})();\n");
    }
    if on("ui-observers") {
        // ResizeObserver only for the player; other targets are never observed (hidden UI)
        s.push_str(r#"(()=>{try{const P=ResizeObserver.prototype,o=P.observe,K='ytmusic-player-bar,#movie_player,ytmusic-player,.html5-video-player,video';P.observe=function(t,...r){try{if(t&&t.closest&&!t.closest(K)&&!(t.querySelector&&t.querySelector('#movie_player,video')))return;}catch(_){}return o.call(this,t,...r);};}catch(_){}})();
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
    if on("i18n-a11y-announcer") {
        css.push_str("#ytmusic-a11y-announcer,yt-a11y-announcements-manager,#a11y-announcements-container{display:none!important}");
    }
    if on("animations-off") {
        css.push_str("*,*::before,*::after{animation:none!important;transition:none!important}");
    }
    if on("ytp-chrome-css") {
        css.push_str(".ytp-chrome-bottom,.ytp-chrome-top,.ytp-gradient-top,.ytp-gradient-bottom,.ytp-tooltip,.ytp-settings-menu,.ytp-popup,.ytp-endscreen-content,.ytp-ce-element,.ytp-storyboard-framepreview,.ytp-spinner,.ytp-cards-teaser,.ytp-paid-content-overlay{display:none!important}");
    }
    if !css.is_empty() {
        s.push_str(&format!(r#"(()=>{{const c=document.createElement('style');c.textContent={};const add=()=>{{const r=document.head||document.documentElement;if(!r)return false;r.appendChild(c);return true;}};if(!add())document.addEventListener('DOMContentLoaded',add,{{once:true}});}})();
"#, serde_json::to_string(&css).unwrap()));
    }
    s
}
