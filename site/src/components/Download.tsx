import { Windows, Apple, Linux, Github } from "./Icons";

const RELEASES = "https://github.com/NetoTTT/YTune/releases/latest";
const link = "text-violet underline-offset-4 hover:underline";

const platforms = [
  { name: "Windows", icon: Windows, files: ".exe (installer) or .msi", note: "Windows 10/11. Uses the system WebView2 runtime." },
  { name: "macOS", icon: Apple, files: ".dmg", note: "Separate builds for Apple Silicon (aarch64) and Intel (x64)." },
  { name: "Linux", icon: Linux, files: ".AppImage, .deb or .rpm", note: "Uses WebKitGTK from your distribution." },
];

export default function Download() {
  return (
    <section id="download" className="relative mx-auto max-w-6xl px-4 py-16 sm:px-6 sm:py-24">
      <div className="reveal relative overflow-hidden rounded-3xl border border-white/10 glass-card px-4 py-14 text-center sm:px-8 sm:py-20">
        <div className="absolute -top-24 left-1/2 -z-10 h-72 w-72 -translate-x-1/2 rounded-full bg-violet/20 blur-[100px]" />
        <h2 className="font-display text-3xl font-bold tracking-tight sm:text-5xl md:text-6xl">
          Download. Open. <span className="text-gradient">Listen.</span>
        </h2>
        <p className="mx-auto mt-5 max-w-md text-muted">Free and open source. Pick the file for your system on the latest release page.</p>
        <a href={RELEASES} className="mt-8 inline-flex items-center justify-center gap-2 rounded-xl bg-gradient-to-r from-violet to-blue px-7 py-3.5 font-semibold text-ink shadow-xl shadow-violet/25 transition hover:brightness-110">
          Download latest release
        </a>
        <ul className="mx-auto mt-10 grid max-w-4xl gap-4 text-left md:grid-cols-3">
          {platforms.map(({ name, icon: Icon, files, note }) => (
            <li key={name} className="rounded-2xl border border-white/8 glass-card p-5">
              <p className="flex items-center gap-2 font-display font-semibold"><Icon className="h-5 w-5" /> {name}</p>
              <p className="mt-2 font-mono text-sm text-violet">{files}</p>
              <p className="mt-2 text-sm text-muted">{note}</p>
            </li>
          ))}
        </ul>
        <div className="mx-auto mt-10 max-w-2xl space-y-2 text-sm text-muted">
          <p>
            Free code signing provided by <a className={link} href="https://signpath.io">SignPath.io</a>, certificate by{" "}
            <a className={link} href="https://signpath.org">SignPath Foundation</a>.
          </p>
          <p>
            Code signing policy: see the{" "}
            <a className={link} href="https://github.com/NetoTTT/YTune#code-signing-policy">code signing policy</a> in the README
            for who builds, approves and signs releases.
          </p>
        </div>
      </div>

      <footer className="mt-16 flex flex-col items-center justify-between gap-6 border-t border-white/8 pt-8 text-center sm:flex-row sm:text-left">
        <div>
          <p className="flex items-center justify-center gap-2 sm:justify-start">
            <img src={`${import.meta.env.BASE_URL}icon.png`} alt="" aria-hidden="true" width={28} height={28} className="h-7 w-7" />
            <span className="font-display font-semibold">YTune</span>
            <span className="text-sm text-muted">· GPL-3.0</span>
          </p>
          <p className="mt-2 max-w-md text-xs text-muted">
            Unofficial project, not affiliated with Google LLC, YouTube or Discord. &ldquo;YouTube&rdquo; and &ldquo;YouTube Music&rdquo; are trademarks of Google LLC.
          </p>
        </div>
        <nav aria-label="Footer" className="flex flex-wrap items-center justify-center gap-5 text-sm text-muted">
          <a href="#features" className="transition hover:text-text">Features</a>
          <a href="#faq" className="transition hover:text-text">FAQ</a>
          <a href="https://github.com/NetoTTT/YTune/blob/main/LICENSE" className="transition hover:text-text">License</a>
          <a href="https://github.com/NetoTTT/YTune" className="flex items-center gap-1.5 transition hover:text-text"><Github className="h-4 w-4" /> GitHub</a>
        </nav>
      </footer>
    </section>
  );
}
