// Hero background: soft cartoon waves in the icon palette (pink → violet → blue), very
// transparent and slow. Each wave is drawn once over (width + one wavelength) and slid left by
// exactly one wavelength with a CSS animation, so the loop is seamless and runs on the compositor.
// Prototype lives in the ytune-icon-anim Remotion project (HeroWaves composition).

const W = 1920;
const H = 1080;
const BAND = 110;

type Wave = {
  y: number;
  amp: number;
  len: number;     // wavelength in viewBox px
  dur: number;     // seconds to travel one wavelength
  reverse: boolean;
  color: string;
  opacity: number;
  blur: number;
  bob: number;     // vertical breathing in px
  bobDur: number;
};

const WAVES: Wave[] = [
  { y: 300, amp: 60, len: 960, dur: 80, reverse: false, color: "#ff7fd2", opacity: 0.11, blur: 18, bob: 14, bobDur: 40 },
  { y: 420, amp: 80, len: 1920, dur: 160, reverse: true, color: "#b07cff", opacity: 0.10, blur: 24, bob: 20, bobDur: 46 },
  { y: 560, amp: 70, len: 640, dur: 53, reverse: false, color: "#8f8bff", opacity: 0.09, blur: 14, bob: 12, bobDur: 38 },
  { y: 700, amp: 90, len: 960, dur: 80, reverse: true, color: "#6fa6ff", opacity: 0.11, blur: 20, bob: 18, bobDur: 44 },
  { y: 840, amp: 60, len: 1920, dur: 160, reverse: false, color: "#ff9be4", opacity: 0.08, blur: 26, bob: 16, bobDur: 50 },
];

const curve = (w: Wave, phase: number, off: number) => {
  const pts: string[] = [];
  for (let x = 0; x <= W + w.len; x += 24) {
    const y = w.y + off + Math.sin((x / w.len) * 2 * Math.PI + phase) * w.amp;
    pts.push(`${x},${y.toFixed(1)}`);
  }
  return pts;
};

const ribbon = (w: Wave) => {
  const top = curve(w, 0, 0);
  const bottom = curve(w, 0.5, BAND).reverse();
  return `M${top[0]} L${top.slice(1).join(" L")} L${bottom.join(" L")} Z`;
};

const crest = (w: Wave) => {
  const top = curve(w, 0, 0);
  return `M${top[0]} L${top.slice(1).join(" L")}`;
};

export default function HeroWaves() {
  return (
    <div
      aria-hidden
      className="pointer-events-none absolute inset-x-0 top-0 -z-10 h-[max(100svh,900px)] overflow-hidden"
      // Fade out at the bottom so the hero blends into the next section instead of ending in a hard edge
      style={{
        maskImage: "linear-gradient(to bottom, transparent 0%, #000 12%, #000 62%, transparent 100%)",
        WebkitMaskImage: "linear-gradient(to bottom, transparent 0%, #000 12%, #000 62%, transparent 100%)",
      }}
    >
      {/* Ambient blush glows */}
      <div className="absolute inset-0" style={{ background:
        "radial-gradient(ellipse 45% 40% at 15% 20%, rgba(255,127,210,0.14), transparent 70%)," +
        "radial-gradient(ellipse 45% 45% at 88% 80%, rgba(111,166,255,0.14), transparent 70%)," +
        "radial-gradient(ellipse 35% 35% at 60% 35%, rgba(176,124,255,0.08), transparent 70%)" }} />

      {WAVES.map((w, i) => {
        const span = W + w.len;
        return (
          <div key={i} className="absolute inset-0" style={{ animation: `wave-bob ${w.bobDur}s ease-in-out infinite`, ["--bob" as string]: `${w.bob}px` }}>
            <div
              className="absolute top-0 h-full"
              style={{
                left: 0,
                aspectRatio: `${span} / ${H}`,
                minWidth: `${(span / W) * 100}%`,
                filter: `blur(${w.blur * 0.6}px)`,
                animation: `wave-slide ${w.dur}s linear infinite${w.reverse ? " reverse" : ""}`,
                ["--shift" as string]: `${(-w.len / span) * 100}%`,
                willChange: "transform",
              }}
            >
              <svg viewBox={`0 0 ${span} ${H}`} preserveAspectRatio="none" className="h-full w-full">
                <defs>
                  <linearGradient id={`hw-g${i}`} x1="0" y1="0" x2="1" y2="0">
                    <stop offset="0" stopColor={w.color} stopOpacity={w.opacity * 0.6} />
                    <stop offset="0.5" stopColor={w.color} stopOpacity={w.opacity} />
                    <stop offset="1" stopColor={w.color} stopOpacity={w.opacity * 0.6} />
                  </linearGradient>
                </defs>
                <path d={ribbon(w)} fill={`url(#hw-g${i})`} />
              </svg>
            </div>
            {/* Crest line kept sharp (outside the blurred layer) */}
            <div
              className="absolute top-0 h-full"
              style={{
                left: 0,
                aspectRatio: `${span} / ${H}`,
                minWidth: `${(span / W) * 100}%`,
                animation: `wave-slide ${w.dur}s linear infinite${w.reverse ? " reverse" : ""}`,
                ["--shift" as string]: `${(-w.len / span) * 100}%`,
                willChange: "transform",
              }}
            >
              <svg viewBox={`0 0 ${span} ${H}`} preserveAspectRatio="none" className="h-full w-full">
                <path d={crest(w)} fill="none" stroke={w.color} strokeOpacity={w.opacity * 1.6}
                  strokeWidth={3} vectorEffect="non-scaling-stroke" strokeLinecap="round" />
              </svg>
            </div>
          </div>
        );
      })}
    </div>
  );
}
