import TrayPopup from "./TrayPopup";
import HeroWaves from "./HeroWaves";
import { Github, Windows, Apple, Linux } from "./Icons";

export default function Hero() {
  return (
    <section id="top" className="relative isolate">
      <HeroWaves />
      <div className="relative mx-auto flex max-w-6xl flex-col items-center px-5 pt-24 pb-16 sm:px-6 sm:pt-20 sm:pb-24 md:pt-24 md:pb-32">
      {/* Frosted glass panel holding the hero content; the waves drift behind it */}
      <div className="grid w-full grid-cols-1 items-center gap-12 [&>*]:min-w-0 sm:rounded-[32px] sm:border sm:border-white/10 sm:bg-gradient-to-br sm:from-white/[0.07] sm:to-white/[0.025] sm:shadow-[0_30px_80px_rgba(0,0,0,0.35),inset_0_1px_0_rgba(255,255,255,0.12)] sm:backdrop-blur-[22px] sm:backdrop-saturate-[1.4] sm:p-10 lg:grid-cols-[1.05fr_0.95fr] lg:p-14">
        {/* Left */}
        <div className="text-center lg:text-left">
          {/* Platform badge */}
          <div className="reveal in mb-6 inline-flex items-center gap-2 rounded-full border border-white/10 bg-white/5 px-3 py-1 text-xs font-medium text-muted">
            <span className="h-1.5 w-1.5 rounded-full bg-violet" />
            v{__APP_VERSION__}<span className="hidden sm:inline"> · Windows · macOS · Linux</span> · Free &amp; open source
          </div>

          <h1 className="reveal font-display text-4xl font-bold leading-[1.02] tracking-tight sm:text-5xl md:text-6xl lg:text-7xl">
            YouTube Music,
            <br />
            <span className="text-gradient">on your desktop.</span>
          </h1>

          <p className="reveal mx-auto mt-6 max-w-md text-base leading-relaxed text-muted lg:mx-0 md:text-lg" style={{ transitionDelay: "80ms" }}>
            YTune is a lightweight, unofficial desktop client for YouTube Music. A native window for the official site, a mini player in your system tray and optional Discord Rich Presence.
          </p>

          <div className="reveal mt-8 flex flex-col items-center gap-3 sm:flex-row lg:items-start lg:justify-start" style={{ transitionDelay: "160ms" }}>
            <a
              href="https://github.com/NetoTTT/YTune/releases/latest"
              className="flex w-full items-center justify-center gap-2 rounded-xl bg-gradient-to-r from-violet to-blue px-6 py-3 font-semibold text-ink shadow-xl shadow-violet/25 transition hover:brightness-110 sm:w-auto"
            >
              Download latest release
            </a>
            <a
              href="https://github.com/NetoTTT/YTune"
              className="flex w-full items-center justify-center gap-2 rounded-xl border border-white/12 bg-white/5 px-6 py-3 font-semibold text-text backdrop-blur transition hover:bg-white/10 sm:w-auto"
            >
              <Github className="h-4 w-4" /> GitHub
            </a>
          </div>

          {/* Platform availability */}
          <div className="reveal mt-6 flex flex-wrap items-center justify-center gap-x-5 gap-y-2 text-xs text-muted lg:justify-start" style={{ transitionDelay: "220ms" }}>
            <span className="flex items-center gap-1.5">
              <Windows className="h-3.5 w-3.5" /> Windows .exe / .msi
            </span>
            <span className="flex items-center gap-1.5">
              <Apple className="h-3.5 w-3.5" /> macOS .dmg
            </span>
            <span className="flex items-center gap-1.5">
              <Linux className="h-3.5 w-3.5" /> Linux .AppImage / .deb / .rpm
            </span>
            <span className="opacity-60">GPL-3.0</span>
          </div>
        </div>

        {/* Right — Tray mock */}
        <div aria-label="Interactive demo of the YTune tray mini player" role="region" className="reveal flex justify-center lg:justify-end" style={{ transitionDelay: "120ms" }}>
          <div className="relative">
            <div className="absolute -inset-12 -z-10 rounded-full bg-violet/15 blur-[90px]" />
            <div className="absolute -bottom-6 -right-6 -z-10 h-40 w-40 rounded-full bg-blue/10 blur-[60px]" />
            {/* Fixed box sized for the popup at its tallest (520px + drag handle), at each scale.
                The demo can be resized/opened freely without shifting the rest of the page. */}
            <div className="relative h-[390px] w-[224px] sm:h-[486px] sm:w-[280px] lg:h-[540px] lg:w-[310px]">
              <div className="animate-float absolute left-0 top-0 origin-top-left scale-[0.72] sm:scale-90 lg:scale-100">
                <TrayPopup />
              </div>
            </div>
          </div>
        </div>
      </div>
      </div>
    </section>
  );
}
