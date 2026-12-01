import type { ReactNode } from "react";
import DiscordActivity from "./DiscordActivity";

const card = "reveal rounded-3xl border border-white/10 glass-card p-6 sm:p-10";
const eyebrow = "mb-3 text-sm font-semibold uppercase tracking-[0.2em] text-violet";
const h2 = "font-display text-3xl font-bold tracking-tight md:text-4xl";
const link = "text-violet underline-offset-4 hover:underline";

export function DiscordSection() {
  return (
    <section id="discord" className="mx-auto max-w-6xl px-4 py-16 sm:px-6">
      <div className={`${card} grid items-center gap-10 md:grid-cols-2`}>
        <div>
          <p className={eyebrow}>Discord Rich Presence</p>
          <h2 className={h2}>Show what you&apos;re listening to.</h2>
          <p className="mt-4 leading-relaxed text-muted">
            When enabled, YTune updates your Discord status with the current song, artist and album cover, plus an
            &ldquo;Open in YouTube Music&rdquo; button so friends can jump to the track. It talks to the Discord desktop app
            locally. It is optional and can be turned off at any time.
          </p>
        </div>
        <div className="flex justify-center"><DiscordActivity /></div>
      </div>
    </section>
  );
}

export function Lightweight() {
  return (
    <section id="lightweight" className="mx-auto max-w-6xl px-4 py-16 sm:px-6">
      <div className={card}>
        <p className={eyebrow}>Lightweight</p>
        <h2 className={h2}>No bundled browser.</h2>
        <div className="mt-6 grid gap-6 text-muted md:grid-cols-2">
          <p className="leading-relaxed">
            Many desktop wrappers are built with Electron, which ships a full copy of Chromium inside every app. YTune is
            built with <a className={link} href="https://tauri.app">Tauri 2</a> and Svelte: a small Rust core that uses the
            webview already provided by your operating system (WebView2 on Windows, WKWebView on macOS, WebKitGTK on Linux).
            That keeps the download and install size small.
          </p>
          <p className="leading-relaxed">
            YouTube Music is still a heavy web app, so the webview itself uses real memory. Since version 0.4.0 YTune focuses on keeping
            that in check over long sessions: the visualizer only runs while the popup is open, the popup is destroyed when
            closed, the hidden main window switches to a low-memory mode, and an idle reload releases memory that builds up over time.
          </p>
        </div>
      </div>
    </section>
  );
}

const faqs: { q: string; a: ReactNode }[] = [
  { q: "Is YTune official?", a: <>No. YTune is an unofficial, community project and is not affiliated with, endorsed by or sponsored by Google LLC, YouTube or Discord. It simply loads the official music.youtube.com website in a desktop window.</> },
  { q: "Does it collect any data?", a: <>No. There is no YTune account, server or analytics. You sign in to YouTube Music directly with Google inside the window, exactly as in a browser. See the <a className={link} href="https://github.com/NetoTTT/YTune#privacy-policy">privacy policy</a>.</> },
  { q: "Does it block ads?", a: <>No. It is the official site, so ads behave like on the web. If you have YouTube Music Premium, it works just like it does in your browser.</> },
  { q: "Why does my antivirus or SmartScreen warn me?", a: <>New releases from small open-source projects have little download reputation yet, so Windows SmartScreen or some antivirus engines may show a warning. Releases are code-signed through SignPath, the source is public, and you can build it yourself. Only download from the official GitHub releases page.</> },
  { q: "Which platforms are supported?", a: <>Windows, macOS (Apple Silicon and Intel) and Linux.</> },
];

export function FAQ() {
  return (
    <section id="faq" className="mx-auto max-w-3xl px-4 py-16 sm:px-6">
      <div className="reveal mb-8 text-center">
        <p className={eyebrow}>FAQ</p>
        <h2 className={h2}>Questions, answered.</h2>
      </div>
      <div className="space-y-3">
        {faqs.map((f) => (
          <details key={f.q} className="faq reveal group rounded-2xl border border-white/10 glass-card p-5 transition-colors duration-300 open:border-violet/30">
            <summary className="cursor-pointer list-none font-display font-semibold text-text">
              <span className="mr-2 inline-block text-violet transition-transform duration-300 ease-out group-open:rotate-45" aria-hidden="true">+</span>{f.q}
            </summary>
            <p className="mt-3 leading-relaxed text-muted">{f.a}</p>
          </details>
        ))}
      </div>
      <p id="privacy" className="reveal mt-8 text-center text-sm text-muted">
        Privacy: YTune does not collect, store or send personal data. Read the full{" "}
        <a className={link} href="https://github.com/NetoTTT/YTune#privacy-policy">privacy policy</a>.
      </p>
    </section>
  );
}
