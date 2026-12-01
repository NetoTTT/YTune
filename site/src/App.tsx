import { useReveal } from "./hooks/useReveal";
import Background from "./components/Background";
import Nav from "./components/Nav";
import Hero from "./components/Hero";
import Features from "./components/Features";
import { DiscordSection, Lightweight, FAQ } from "./components/Sections";
import Download from "./components/Download";
import FloatingGlyphs from "./components/FloatingGlyphs";

export default function App() {
  useReveal();
  return (
    <div className="grain relative min-h-screen overflow-x-hidden bg-ink text-text">
      <a href="#main" className="sr-only focus:not-sr-only focus:fixed focus:left-4 focus:top-4 focus:z-[60] focus:rounded-lg focus:bg-violet focus:px-3 focus:py-2 focus:text-ink">
        Skip to content
      </a>
      <Background />
      <Nav />
      <main id="main">
        <Hero />
        <div className="relative isolate">
          <FloatingGlyphs />
          <Features />
          <DiscordSection />
          <Lightweight />
          <FAQ />
          <Download />
        </div>
      </main>
    </div>
  );
}
