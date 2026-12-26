// Runs inside the hidden player window (music.youtube.com/watch). Exposes window.__ytl.cmd() for
// Rust and reports state back through the WebView2 IPC (window.ipc.postMessage). Never skips ads on its own (the app's
// opt-in auto skip clicks YouTube's own button from Rust, only once YouTube offers it).
(function () {
  if (window.top !== window) return;
  if (location.hostname !== 'music.youtube.com') return;

  // YTM asks "Leave site?" on navigation; that dialog would block the hidden player.
  window.addEventListener('beforeunload', (e) => { e.stopImmediatePropagation(); }, true);
  try { Object.defineProperty(window, 'onbeforeunload', { get: () => null, set: () => {}, configurable: false }); } catch (e) {}

  const emit = (ev, p) => { try { window.ipc.postMessage(JSON.stringify({ ev, p })); } catch (e) {} };

  // Media keys / Windows SMTC: WebView2 routes them to this page's navigator.mediaSession. YTM's own
  // next/previous would follow YTM's queue, so those two are redirected to the Lite queue.
  try {
    const ms = navigator.mediaSession;
    if (ms && ms.setActionHandler) {
      const orig = ms.setActionHandler.bind(ms);
      const mine = {
        nexttrack: () => emit('yt-media', 'next'),
        previoustrack: () => emit('yt-media', 'prev'),
      };
      ms.setActionHandler = (action, handler) => orig(action, mine[action] || handler);
      for (const a in mine) orig(a, mine[a]);
    }
  } catch (e) {}
  const log = (m) => emit('yt-log', String(m));
  const urlId = () => new URLSearchParams(location.search).get('v') || '';
  const queue = [];
  // Next track of the app queue (set by Rust) and the track the app expects to be playing. At the end
  // of a track the bridge switches to `nextId` itself, before YTM's own autoplay can start its pick.
  let nextId = '', expectId = '', prevExpect = '', autoLoaded = '', userPaused = false;
  let p = null; // #movie_player (YouTube player API)
  const curId = () => { try { return (p && (p.getVideoData() || {}).video_id) || urlId(); } catch (e) { return urlId(); } };

  // Lean mode CSS: the script runs at document creation, before <html>/<head> exist.
  if (window.__YTL_LEAN_CSS) {
    const css = document.createElement('style');
    css.textContent = window.__YTL_LEAN_CSS;
    const add = () => { const r = document.head || document.documentElement; if (!r) return false; r.appendChild(css); return true; };
    if (!add()) { const mo = new MutationObserver(() => { if (add()) mo.disconnect(); }); mo.observe(document, { childList: true, subtree: true }); }
  }

  // Video is never shown: ask for the smallest stream to save decode work.
  function forceTiny() {
    if (!p) return;
    try { p.setPlaybackQualityRange && p.setPlaybackQualityRange('tiny', 'tiny'); } catch (e) {}
    try { p.setPlaybackQuality && p.setPlaybackQuality('tiny'); } catch (e) {}
  }

  window.__ytl = {
    cmd(c) {
      if (!p) { queue.push(c); return; }
      try {
        if (c.op === 'pauseVideo') userPaused = true;
        if (c.op === 'playVideo') userPaused = false;
        if (c.op === 'setNext') { nextId = c.id || ''; return; }
        if (c.op === 'load' && autoLoaded && autoLoaded === c.id) {
          // Already switched by the 'ended' handler below (same track the app asks for now).
          autoLoaded = ''; expectId = c.id; log('load: ja trocado no fim da faixa ' + c.id); return;
        }
        if (c.op === 'load') {
          userPaused = false; prevExpect = expectId; expectId = c.id; autoLoaded = '';
          // Switch track inside the loaded page (no reload, no page rebuild).
          if (p.loadVideoById) { p.loadVideoById({ videoId: c.id, suggestedQuality: 'tiny' }); [800, 2500, 6000].forEach((t) => setTimeout(forceTiny, t)); }
          else location.href = 'https://music.youtube.com/watch?v=' + encodeURIComponent(c.id);
        } else if (c.op === 'seek') {
          p.seekTo(c.t, true);
        } else if (['playVideo', 'pauseVideo', 'setVolume', 'mute', 'unMute'].includes(c.op)) {
          p[c.op](...(c.args || []));
        }
      } catch (e) { log('cmd failed ' + c.op + ': ' + e); }
    },
  };

  // YouTube's own skip button, only once the player really made it available (container visible,
  // countdown over). Used by the Rust skip_ad command after a user click.
  function skipBtn() {
    const b = document.querySelector('.ytp-skip-ad-button, .ytp-ad-skip-button-modern, .ytp-ad-skip-button');
    if (!b || b.disabled) return null;
    if (b.checkVisibility && !b.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return null;
    const r = b.getBoundingClientRect();
    return r.width > 0 && r.height > 0 ? b : null;
  }
  // Seconds until YouTube offers "skip" (its own preview countdown, e.g. "5"), -1 when not shown.
  function skipCount() {
    const el = document.querySelector('.ytp-preview-ad__text, .ytp-ad-preview-text-modern, .ytp-ad-preview-text, .ytp-preview-ad, .ytp-ad-preview-container');
    if (!el || !visible(el)) return -1;
    const m = (el.textContent || '').match(/\d+/);
    return m ? +m[0] : -1;
  }
  // Called by Rust right before the trusted click. YTM's song artwork/controls can sit on top of the
  // player in some layouts, so for one second only YouTube's own skip button takes pointer input:
  // the real click then lands on that button and nothing else.
  window.__ytuneSkipRect = () => {
    const b = skipBtn();
    if (!b) return null;
    let st = document.getElementById('__ytune_skip_focus');
    if (!st) {
      st = document.createElement('style');
      st.id = '__ytune_skip_focus';
      (document.head || document.documentElement).appendChild(st);
    }
    st.textContent = 'html.ytune-skip-focus * { pointer-events: none !important; }' +
      ' html.ytune-skip-focus .ytp-skip-ad-button, html.ytune-skip-focus .ytp-skip-ad-button *,' +
      ' html.ytune-skip-focus .ytp-ad-skip-button-modern, html.ytune-skip-focus .ytp-ad-skip-button-modern *,' +
      ' html.ytune-skip-focus .ytp-ad-skip-button, html.ytune-skip-focus .ytp-ad-skip-button * { pointer-events: auto !important; }';
    document.documentElement.classList.add('ytune-skip-focus');
    setTimeout(() => document.documentElement.classList.remove('ytune-skip-focus'), 1000);
    const r = b.getBoundingClientRect();
    const x = r.left + r.width / 2, y = r.top + r.height / 2;
    const hit = document.elementFromPoint(x, y);
    const onBtn = !!hit && (hit === b || b.contains(hit));
    log('skip: botao em ' + Math.round(x) + ',' + Math.round(y) + ' alvo=' + (hit ? hit.tagName.toLowerCase() + '.' + String(hit.className).split(' ')[0] : 'nada') + (onBtn ? ' (ok)' : ' (BLOQUEADO)'));
    return { x, y, onBtn };
  };

  // Ad detection. Each source is reported separately so a stale one can be told apart: the player's
  // own "ad-showing" class, the player API ad state, and (fallback) YouTube's ad overlay, which only
  // counts while it is really visible (a hidden leftover overlay must not keep the app in "ad").
  function visible(el) {
    if (!el) return false;
    if (el.checkVisibility && !el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }
  function adSources() {
    const el = document.getElementById('movie_player');
    const cls = !!el && (el.classList.contains('ad-showing') || el.classList.contains('ad-interrupting'));
    let api = false;
    try { api = !!(p && p.getAdState && p.getAdState() === 1); } catch (e) {}
    const ov = visible(document.querySelector('.ytp-ad-player-overlay, .ytp-ad-player-overlay-layout'));
    return { cls, api, ov };
  }
  const STALE_MS = 12000;
  let adWatch = { t: -1, since: 0, ovSince: 0, cSince: 0, released: false, moved: false };
  function adInfo() {
    const v = document.querySelector('#movie_player video, video');
    return v ? { at: Math.round(v.currentTime * 10) / 10, ad_d: Math.round((v.duration || 0) * 10) / 10, paused: v.paused, rs: v.readyState } : { at: -1, ad_d: 0, paused: true, rs: 0 };
  }
  // Watchdog: an "ad" is considered stale (and released, so the queue can go on) when
  //  - its own video clock has not moved for STALE_MS although the user did not pause, or
  //  - only the overlay fallback says "ad" (no ad class, no ad API state) for STALE_MS, or
  //  - the media playing is the track itself (same duration and clock as the track) for STALE_MS,
  //    i.e. the ad class was left behind on a player that is already back on the music.
  // Releasing only drops the app's ad state; nothing is clicked or skipped. A real ad keeps its
  // clock moving and carries the player's ad class, so it is left alone.
  function adNow() {
    const s = adSources();
    const raw = s.cls || s.api || s.ov;
    const now = Date.now();
    if (!raw) { adWatch = { t: -1, since: 0, ovSince: 0, cSince: 0, released: false, moved: false }; return false; }
    const i = adInfo();
    if (adWatch.released) {
      if (i.at !== adWatch.t && !adWatch.moved) { adWatch.moved = true; log('anuncio liberado voltou a andar (at=' + i.at + ')'); }
      adWatch.t = i.at;
      return false;
    }
    if (!adWatch.since) adWatch.since = now;
    if (i.at !== adWatch.t || userPaused) { adWatch.t = i.at; adWatch.since = now; }
    const ovOnly = s.ov && !s.cls && !s.api;
    if (!ovOnly) adWatch.ovSince = 0; else if (!adWatch.ovSince) adWatch.ovSince = now;
    let ct = -1, cd = 0;
    try { ct = p.getCurrentTime(); cd = p.getDuration(); } catch (e) {}
    const isTrack = cd > 0 && Math.abs(i.ad_d - cd) < 1 && Math.abs(i.at - ct) < 1 && !i.paused;
    if (!isTrack) adWatch.cSince = 0; else if (!adWatch.cSince) adWatch.cSince = now;
    const frozen = now - adWatch.since > STALE_MS;
    const ovStale = ovOnly && now - adWatch.ovSince > STALE_MS;
    const cStale = isTrack && now - adWatch.cSince > STALE_MS;
    if (frozen || ovStale || cStale) {
      adWatch.released = true;
      const why = frozen ? 'clock' : ovStale ? 'overlay-only' : 'track-playing';
      const from = frozen ? adWatch.since : ovStale ? adWatch.ovSince : adWatch.cSince;
      emit('yt-ad-stale', Object.assign({ id: curId(), why, stuck_ms: now - from, ct, cd }, s, i));
      return false;
    }
    return true;
  }

  // Prefer the audio-only "Song" version when YTM offers the toggle.
  let songTries = 0, songDone = false, songFor = '';
  function trySong() {
    if (songFor !== curId()) { songFor = curId(); songTries = 0; songDone = false; }
    if (songDone || ++songTries > 30) return;
    const tog = document.querySelector('ytmusic-av-toggle');
    if (!tog) return;
    const btns = Array.from(tog.querySelectorAll('button, .song-button, tp-yt-paper-button, [role=button]'));
    const song = btns.find((b) => /song|m[uú]sica|canci[oó]n/i.test((b.textContent || '') + ' ' + (b.className || '')));
    if (!song) return;
    songDone = true;
    const active = song.getAttribute('aria-pressed') === 'true' || song.classList.contains('active') ||
      song.hasAttribute('active') || tog.getAttribute('playback-mode') === 'ATV_PREFERRED';
    if (!active) song.click();
  }

  function sendCfg() {
    try {
      const y = window.ytcfg;
      if (!y || !y.get) return;
      // SESSION_INDEX: which signed-in Google account the page uses (X-Goog-AuthUser);
      // DELEGATED_SESSION_ID: the brand account / channel acting (X-Goog-PageId)
      const si = y.get('SESSION_INDEX'), pg = y.get('DELEGATED_SESSION_ID');
      emit('yt-cfg', { clientVersion: y.get('INNERTUBE_CLIENT_VERSION'), visitorData: y.get('VISITOR_DATA'), hl: y.get('HL'), gl: y.get('GL'),
        authUser: si == null ? null : String(si), pageId: pg ? String(pg) : null });
    } catch (e) {}
  }

  const t0 = Date.now();
  let errSent = '';
  const wait = setInterval(() => {
    const err = document.querySelector('.ytp-error-content-wrap-reason');
    if (err && err.textContent.trim() && errSent !== urlId()) {
      errSent = urlId();
      emit('yt-error', { code: 'page', text: err.textContent.trim().slice(0, 200), id: urlId() });
    }
    const el = document.getElementById('movie_player');
    if (el && el.getPlayerState) { p = el; clearInterval(wait); start(); return; }
    if (Date.now() - t0 > 20000) { clearInterval(wait); log('movie_player did not appear in 20s'); emit('yt-error', { code: 'noplayer', id: urlId() }); }
  }, 250);

  function start() {
    sendCfg();
    let lastState = -2;
    if (!expectId) expectId = curId();
    let lastSwitch = 0;
    const endSwitch = (why) => {
      const id = curId();
      if (!nextId || adSources().cls || id !== expectId || Date.now() - lastSwitch < 2500) return false;
      lastSwitch = Date.now();
      log('fim da faixa (' + why + '): trocando para ' + nextId);
      emit('yt-state', { s: 0, id, early: why });
      autoLoaded = nextId; prevExpect = expectId; expectId = nextId;
      try { p.loadVideoById({ videoId: nextId, suggestedQuality: 'tiny' }); [800, 2500].forEach((t) => setTimeout(forceTiny, t)); } catch (e) { autoLoaded = ''; }
      return true;
    };
    // YTM's own autoplay reacts to the player's end state (it even starts its pick after our switch),
    // so switch a moment before it: in the last ~0.4 s of the track (timeupdate runs ~4x/s). The
    // 'ended' event and the end state stay as fallbacks.
    document.addEventListener('timeupdate', (e) => {
      if (!e.target || e.target.tagName !== 'VIDEO' || !nextId || e.target.paused) return;
      let t = 0, d = 0;
      try { t = p.getCurrentTime(); d = p.getDuration(); } catch (x) { return; }
      if (d > 5 && t > 5 && d - t < 0.45) endSwitch('near');
    }, true);
    document.addEventListener('ended', (e) => { if (e.target && e.target.tagName === 'VIDEO') endSwitch('ended'); }, true);
    p.addEventListener('onStateChange', (s) => {
      // The end of a track we already switched away from (late event): not a new end.
      if (s === 0 && Date.now() - lastSwitch < 2500) { lastState = 0; return; }
      if (s === 0 && lastState !== 0 && endSwitch('state0')) { lastState = 0; return; }
      lastState = s; if (s === 1) forceTiny();
      const id = curId();
      // Something else than the app's track (YTM autoplay) started: report it so it can be measured.
      if ((s === 1 || s === 3) && expectId && id && id !== expectId && id !== prevExpect && !adSources().cls) emit('yt-foreign', { s, id, expect: expectId });
      emit('yt-state', { s, id });
    });
    p.addEventListener('onError', (e) => emit('yt-error', { code: e, id: curId() }));
    forceTiny();
    emit('yt-ready', { id: curId() });
    let tick = 0, lastAd = false, lastSkip = false, lastCd = -1, lastLeft = -1;
    // 250 ms tick: ad/skip state every tick while an ad runs, everything else once per second.
    setInterval(() => {
      tick++;
      const full = tick % 4 === 0;
      if (!full && !lastAd) return;
      const ad = adNow();
      const skip = ad && !!skipBtn();
      // countdown to "skip" and seconds left in the ad (for the app's skip notice)
      const cd = ad && !skip ? skipCount() : -1;
      let left = -1;
      if (ad) { const i = adInfo(); if (i.ad_d > 0) left = Math.max(0, Math.ceil(i.ad_d - i.at)); }
      if (ad !== lastAd || skip !== lastSkip || cd !== lastCd || left !== lastLeft) {
        lastAd = ad; lastSkip = skip; lastCd = cd; lastLeft = left;
        emit('yt-ad', { ad, skip, cd, left, id: curId() });
      }
      if (!full) return;
      trySong();
      let t = 0, d = 0, s = -1, v = 0, m = false;
      try { t = p.getCurrentTime(); d = p.getDuration(); s = p.getPlayerState(); v = p.getVolume(); m = p.isMuted(); } catch (e) {}
      // onStateChange(0) is not always fired by YTM; report the end from the polled state too.
      if (s === 0 && lastState !== 0 && Date.now() - lastSwitch >= 2500) { lastState = 0; if (!endSwitch('poll')) emit('yt-state', { s: 0, id: curId() }); }
      const tp = { t, d, s, v, m, ad, id: curId() };
      if (ad) Object.assign(tp, adInfo(), adSources());
      emit('yt-time', tp);
    }, 250);
    while (queue.length) window.__ytl.cmd(queue.shift());
  }
})();
