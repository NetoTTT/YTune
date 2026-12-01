import { Discord, Sparkle, Queue, Bars, Power } from "./Icons";
import type { ReactNode } from "react";

type Feature = { icon: ReactNode; title: string; copy: string };

const features: Feature[] = [
  { icon: <Sparkle className="h-5 w-5" />, title: "The official YouTube Music", copy: "A native window that loads music.youtube.com itself. Your account, library, playlists and Premium work exactly like on the web." },
  { icon: <Queue className="h-5 w-5" />, title: "Tray mini player", copy: "Click the tray icon for a popup with the current song, seekable progress, play/pause, next/previous, shuffle, repeat, like/dislike, volume and the queue." },
  { icon: <Bars className="h-5 w-5" />, title: "Visualizer & themes", copy: "Audio visualizer backgrounds in the popup, with a dynamic theme that follows the album art or a fixed color of your choice." },
  { icon: <Discord className="h-5 w-5" />, title: "Discord Rich Presence", copy: "Optional. Shows the song, artist and cover on your profile, with an “Open in YouTube Music” button." },
  { icon: <Power className="h-5 w-5" />, title: "Stays out of your way", copy: "Minimize to tray, single instance, ytune://open deep links and built-in auto-updates." },
  { icon: <Sparkle className="h-5 w-5" />, title: "Low memory by design", copy: "The visualizer only runs while the popup is open, the popup is destroyed when closed, and the hidden window drops into a low-memory mode." },
];

export default function Features() {
  return (
    <section id="features" className="mx-auto max-w-6xl px-4 py-16 sm:px-6 sm:py-24">
      <div className="reveal mx-auto mb-14 max-w-2xl text-center">
        <p className="mb-3 text-sm font-semibold uppercase tracking-[0.2em] text-violet">Features</p>
        <h2 className="font-display text-4xl font-bold tracking-tight md:text-5xl">Everything a player should have.</h2>
        <p className="mt-4 text-muted">No extra accounts, no servers, no ads of its own. Just YouTube Music with proper desktop integration.</p>
      </div>
      <ul className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
        {features.map((f, i) => (
          <li key={f.title} className="reveal group relative overflow-hidden rounded-2xl border border-white/8 glass-card p-6 transition duration-300 hover:border-violet/30 hover:bg-white/[0.05]" style={{ transitionDelay: `${(i % 3) * 70}ms` }}>
            <div className="absolute -right-12 -top-12 h-32 w-32 rounded-full bg-violet/10 opacity-0 blur-2xl transition duration-500 group-hover:opacity-100" />
            <div aria-hidden="true" className="mb-4 inline-flex h-11 w-11 items-center justify-center rounded-xl bg-gradient-to-br from-violet/20 to-blue/20 text-violet ring-1 ring-white/10">{f.icon}</div>
            <h3 className="font-display text-lg font-semibold text-text">{f.title}</h3>
            <p className="mt-2 text-sm leading-relaxed text-muted">{f.copy}</p>
          </li>
        ))}
      </ul>
    </section>
  );
}
