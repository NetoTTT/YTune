export default function Background() {
  return (
    <div className="pointer-events-none fixed inset-0 -z-10 overflow-hidden">
      <div
        className="absolute -left-40 -top-40 h-[520px] w-[520px] rounded-full opacity-30 blur-[120px]"
        style={{ background: "radial-gradient(circle, #a78bfa, transparent 70%)", animation: "drift 18s ease-in-out infinite" }}
      />
      <div
        className="absolute -right-32 top-1/4 h-[480px] w-[480px] rounded-full opacity-20 blur-[120px]"
        style={{ background: "radial-gradient(circle, #60a5fa, transparent 70%)", animation: "drift 22s ease-in-out infinite reverse" }}
      />
      <div
        className="absolute bottom-0 left-1/3 h-[440px] w-[440px] rounded-full opacity-15 blur-[130px]"
        style={{ background: "radial-gradient(circle, #a78bfa, transparent 70%)", animation: "drift 26s ease-in-out infinite" }}
      />
      {/* subtle grid */}
      <div
        className="absolute inset-0 opacity-[0.025]"
        style={{
          backgroundImage:
            "linear-gradient(rgba(255,255,255,1) 1px, transparent 1px), linear-gradient(90deg, rgba(255,255,255,1) 1px, transparent 1px)",
          backgroundSize: "64px 64px",
          maskImage: "radial-gradient(ellipse 80% 60% at 50% 0%, #000 30%, transparent 75%)",
        }}
      />
    </div>
  );
}
