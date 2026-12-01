import { useEffect, useRef, useState } from "react";
import { Github } from "./Icons";

const LINKS = [
  { label: "Features",       href: "#features", id: "features"  },
  { label: "Discord", href: "#discord", id: "discord" },
  { label: "Lightweight", href: "#lightweight", id: "lightweight" },
  { label: "FAQ", href: "#faq", id: "faq" },
];

export default function Nav() {
  const [scrolled, setScrolled]   = useState(false);
  const [active,   setActive]     = useState<string | null>(null);
  const indicatorRef              = useRef<HTMLSpanElement>(null);
  const linkRefs                  = useRef<Record<string, HTMLAnchorElement | null>>({});

  // Scroll detection
  useEffect(() => {
    const onScroll = () => setScrolled(window.scrollY > 32);
    onScroll();
    window.addEventListener("scroll", onScroll, { passive: true });
    return () => window.removeEventListener("scroll", onScroll);
  }, []);

  // Scroll-spy: highlight active section
  useEffect(() => {
    const observers: IntersectionObserver[] = [];
    const counts: Record<string, number> = {};

    LINKS.forEach(({ id }) => {
      const el = document.getElementById(id);
      if (!el) return;
      const obs = new IntersectionObserver(
        ([entry]) => {
          counts[id] = entry.isIntersecting ? 1 : 0;
          const first = LINKS.find((l) => counts[l.id] === 1);
          setActive(first?.id ?? null);
        },
        { threshold: 0.25 }
      );
      obs.observe(el);
      observers.push(obs);
    });

    return () => observers.forEach((o) => o.disconnect());
  }, []);

  // Move indicator pill to active link
  useEffect(() => {
    if (!active) {
      if (indicatorRef.current) indicatorRef.current.style.opacity = "0";
      return;
    }
    const el = linkRefs.current[active];
    const ind = indicatorRef.current;
    if (!el || !ind) return;
    const parentRect = el.parentElement!.getBoundingClientRect();
    const rect = el.getBoundingClientRect();
    ind.style.width   = `${rect.width}px`;
    ind.style.left    = `${rect.left - parentRect.left}px`;
    ind.style.opacity = "1";
  }, [active]);

  return (
    <>
      <style>{`
        .eq-bars {
          display: inline-flex;
          align-items: flex-end;
          gap: 2px;
          height: 14px;
        }
        .eq-bars span {
          display: block;
          width: 3px;
          border-radius: 2px;
          background: linear-gradient(to top, #a78bfa, #60a5fa);
          animation: eq-bounce 1.1s ease-in-out infinite;
          transform-origin: bottom;
        }
        .eq-bars span:nth-child(1) { height: 8px;  animation-delay: 0s; }
        .eq-bars span:nth-child(2) { height: 14px; animation-delay: .18s; }
        .eq-bars span:nth-child(3) { height: 5px;  animation-delay: .36s; }
        @keyframes eq-bounce {
          0%,100% { transform: scaleY(0.4); }
          50%      { transform: scaleY(1.0); }
        }
        .nav-link {
          position: relative;
          padding: 6px 12px;
          font-size: 0.875rem;
          color: #8a8a96;
          transition: color .2s;
          white-space: nowrap;
        }
        .nav-link::after {
          content: '';
          position: absolute;
          bottom: 2px; left: 12px;
          width: calc(100% - 24px);
          height: 1px;
          background: linear-gradient(90deg, #a78bfa, #60a5fa);
          transform: scaleX(0);
          transform-origin: left;
          transition: transform .25s cubic-bezier(.16,1,.3,1);
          border-radius: 99px;
        }
        .nav-link:hover,
        .nav-link.is-active { color: #e8e8ea; }
        .nav-link:hover::after,
        .nav-link.is-active::after { transform: scaleX(1); }

        .nav-indicator {
          position: absolute;
          top: 0; left: 0;
          height: 100%;
          background: rgba(167,139,250,0.07);
          border-radius: 10px;
          transition: left .3s cubic-bezier(.16,1,.3,1), width .3s cubic-bezier(.16,1,.3,1), opacity .2s;
          pointer-events: none;
        }

        .nav-pill {
          transition: background .4s, border-color .4s, box-shadow .4s, backdrop-filter .4s;
        }
        .nav-pill.scrolled {
          background: rgba(14,14,20,0.6);
          backdrop-filter: blur(24px) saturate(150%);
          -webkit-backdrop-filter: blur(24px) saturate(150%);
          box-shadow: 0 1px 0 rgba(167,139,250,0.18) inset,
                      0 16px 48px rgba(0,0,0,0.5);
        }
        .nav-pill.scrolled::before {
          content: '';
          position: absolute;
          inset: 0;
          border-radius: inherit;
          padding: 1px;
          background: linear-gradient(135deg,
            rgba(167,139,250,0.35),
            rgba(96,165,250,0.12),
            rgba(167,139,250,0.04));
          -webkit-mask: linear-gradient(#fff 0 0) content-box, linear-gradient(#fff 0 0);
          -webkit-mask-composite: xor;
          mask-composite: exclude;
          pointer-events: none;
        }

        .dl-btn {
          position: relative;
          display: flex; align-items: center; gap: 6px;
          padding: 7px 16px;
          border-radius: 12px;
          font-size: 0.875rem;
          font-weight: 600;
          color: #0a0a0c;
          background: linear-gradient(135deg, #a78bfa, #60a5fa);
          box-shadow: 0 0 20px rgba(167,139,250,0.28), 0 2px 8px rgba(0,0,0,0.4);
          transition: box-shadow .2s, transform .15s;
          overflow: hidden;
        }
        .dl-btn::after {
          content: '';
          position: absolute;
          inset: 0;
          background: linear-gradient(135deg, rgba(255,255,255,0.18), transparent);
          border-radius: inherit;
          pointer-events: none;
        }
        .dl-btn:hover {
          box-shadow: 0 0 32px rgba(167,139,250,0.45), 0 4px 16px rgba(0,0,0,0.5);
          transform: translateY(-1px);
        }
        .dl-btn:active { transform: translateY(0); }

        .dl-icon {
          width: 13px; height: 13px;
          border: 2px solid currentColor;
          border-radius: 3px;
          position: relative;
        }
        .dl-icon::before {
          content: '';
          position: absolute;
          top: 1px; left: 50%;
          transform: translateX(-50%);
          width: 4px; height: 4px;
          border-right: 2px solid currentColor;
          border-bottom: 2px solid currentColor;
          transform: translateX(-50%) rotate(45deg);
        }
      `}</style>

      <header className="fixed inset-x-0 top-0 z-50 flex justify-center px-4 pt-4">
        <nav aria-label="Main"
          className={`nav-pill relative flex w-full max-w-5xl items-center justify-between rounded-2xl px-4 py-2.5 ${scrolled ? "scrolled" : ""}`}
        >
          {/* Logo */}
          <a href="#top" className="flex items-center gap-2.5 select-none">
            <img src={`${import.meta.env.BASE_URL}icon.png`} alt="" aria-hidden="true" width={28} height={28} className="h-7 w-7" />
            <span
              className="font-display font-bold tracking-tight"
              style={{
                fontSize: "1.1rem",
                background: "linear-gradient(135deg, #e8e8ea 30%, #a78bfa)",
                WebkitBackgroundClip: "text",
                WebkitTextFillColor: "transparent",
                letterSpacing: "-0.03em",
              }}
            >
              YTune
            </span>
          </a>

          {/* Links */}
          <div className="relative hidden items-center md:flex">
            <span ref={indicatorRef} className="nav-indicator" style={{ opacity: 0 }} />
            {LINKS.map((l) => (
              <a
                key={l.href}
                href={l.href}
                ref={(el) => { linkRefs.current[l.id] = el; }}
                className={`nav-link ${active === l.id ? "is-active" : ""}`}
              >
                {l.label}
              </a>
            ))}
          </div>

          {/* Right side */}
          <div className="flex items-center gap-2">
            <a
              href="https://github.com/NetoTTT/YTune"
              target="_blank"
              rel="noopener noreferrer"
              className="hidden items-center gap-2 rounded-xl px-3 py-1.5 text-sm text-muted transition hover:bg-white/5 hover:text-text sm:flex"
            >
              <Github className="h-4 w-4" />
              <span>GitHub</span>
            </a>
            <a href="#download" className="dl-btn">
              <svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true">
                <path d="M6 1v7M3 5.5l3 3 3-3M1 10h10" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round"/>
              </svg>
              Download
            </a>
          </div>
        </nav>
      </header>
    </>
  );
}
