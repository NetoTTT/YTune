// Background for everything below the hero: music glyphs drifting in zero gravity over slow
// colour blushes. Near the end of the page the glyphs drift into a big "lens" — a heavily
// blurred, glowing zone with no visible edges — so they seem to melt together there.
// Glyphs: Lucide icons. Prototype lives in the ytune-icon-anim Remotion project (FloatBg composition).
// Pure CSS transforms (compositor only); disabled by prefers-reduced-motion in index.css.

import { Music, Music2, Music4, Disc3, Headphones, AudioWaveform, AudioLines, Play, Radio, Mic, type LucideIcon } from "lucide-react";

const COLORS = ["#ff7fd2", "#b07cff", "#8f8bff", "#6fa6ff", "#ff9be4"];

// Deterministic pseudo-random so the layout is stable between renders.
const rnd = (i: number, k: number) => {
  const x = Math.sin(i * 127.1 + k * 311.7) * 43758.5453;
  return x - Math.floor(x);
};

// Music glyphs from Lucide (ISC license, https://lucide.dev).
const GLYPHS: LucideIcon[] = [Music, Music2, Music4, Disc3, Headphones, AudioWaveform, AudioLines, Play, Radio, Mic];

const COUNT = 48;
const ITEMS = Array.from({ length: COUNT }, (_, i) => {
  const dur = 70 + rnd(i, 1) * 90; // seconds to cross the screen
  return {
    kind: i % 10,
    color: COLORS[i % COLORS.length],
    top: (i / COUNT) * 100 + rnd(i, 2) * (100 / COUNT), // spread evenly down the page
    size: 36 + rnd(i, 3) * 64,
    opacity: 0.16 + rnd(i, 4) * 0.16,
    blur: rnd(i, 5) < 0.35 ? 3 + rnd(i, 6) * 4 : 0,
    dur,
    delay: -rnd(i, 7) * dur, // start mid-flight so the screen is populated on load
    reverse: rnd(i, 8) < 0.5,
    bob: 20 + rnd(i, 9) * 50,
    bobDur: 9 + rnd(i, 10) * 10,
    spinDur: 30 + rnd(i, 11) * 50,
    spinRev: rnd(i, 12) < 0.5,
  };
});

export default function FloatingGlyphs() {
  return (
    <div
      aria-hidden
      className="pointer-events-none absolute inset-0 -z-10 overflow-hidden"
      style={{
        // fade in under the hero so there is no visible start
        maskImage: "linear-gradient(to bottom, transparent 0, #000 320px, #000 100%)",
        WebkitMaskImage: "linear-gradient(to bottom, transparent 0, #000 320px, #000 100%)",
      }}
    >
      {/* Colour blushes */}
      <div className="absolute -left-40 top-[8%] h-[640px] w-[640px] rounded-full opacity-60 blur-[60px]"
        style={{ background: "radial-gradient(circle, rgba(255,127,210,0.18), transparent 70%)", animation: "drift 34s ease-in-out infinite" }} />
      <div className="absolute -right-40 top-[34%] h-[720px] w-[720px] rounded-full opacity-60 blur-[60px]"
        style={{ background: "radial-gradient(circle, rgba(111,166,255,0.18), transparent 70%)", animation: "drift 40s ease-in-out infinite reverse" }} />
      <div className="absolute left-1/4 top-[58%] h-[600px] w-[600px] rounded-full opacity-60 blur-[60px]"
        style={{ background: "radial-gradient(circle, rgba(176,124,255,0.16), transparent 70%)", animation: "drift 46s ease-in-out infinite" }} />

      {/* Zero-gravity glyphs */}
      {ITEMS.map((it, i) => (
        <div key={i} className={`absolute left-0 w-full ${i % 3 ? "max-sm:hidden" : ""}`} style={{ top: `${it.top}%` }}>
          <div style={{
            animation: `glyph-cross ${it.dur}s linear ${it.delay}s infinite${it.reverse ? " reverse" : ""}`,
            willChange: "transform",
          }}>
            <div style={{ ["--bob" as string]: `${it.bob}px`, animation: `wave-bob ${it.bobDur}s ease-in-out ${it.delay}s infinite` }}>
              {(() => {
                const G = GLYPHS[it.kind];
                return (
                  <G size={it.size} color={it.color} strokeWidth={1.6} style={{
                    opacity: it.opacity,
                    filter: it.blur ? `blur(${it.blur}px)` : undefined,
                    animation: `glyph-spin ${it.spinDur}s linear infinite${it.spinRev ? " reverse" : ""}`,
                  }} />
                );
              })()}
            </div>
          </div>
        </div>
      ))}

      {/* The lens: a huge blurred glow at the end of the page. Everything drifting behind it is
          smeared together; its radial mask leaves no visible start or end. */}
      <div
        className="lens absolute left-1/2 bottom-0 h-[1100px] w-[160%] -translate-x-1/2"
        style={{
          background:
            "radial-gradient(ellipse 40% 45% at 30% 60%, rgba(255,127,210,0.20), transparent 70%)," +
            "radial-gradient(ellipse 40% 45% at 70% 55%, rgba(111,166,255,0.22), transparent 70%)," +
            "radial-gradient(ellipse 55% 50% at 50% 65%, rgba(176,124,255,0.18), transparent 75%)",
          backdropFilter: "blur(48px) saturate(160%)",
          WebkitBackdropFilter: "blur(48px) saturate(160%)",
          maskImage: "radial-gradient(ellipse 50% 50% at 50% 62%, #000 30%, transparent 100%)",
          WebkitMaskImage: "radial-gradient(ellipse 50% 50% at 50% 62%, #000 30%, transparent 100%)",
          animation: "lens-breathe 18s ease-in-out infinite",
        }}
      />
    </div>
  );
}
