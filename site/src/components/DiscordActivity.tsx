import { Sparkle } from "./Icons";

export default function DiscordActivity() {
  return (
    <div className="glass-strong gradient-border w-full max-w-[300px] rounded-2xl p-4 shadow-2xl shadow-blue/10">
      <p className="mb-3 text-[11px] font-bold uppercase tracking-wider text-muted">Listening to Music</p>
      <div className="flex gap-3">
        <div className="relative h-16 w-16 shrink-0 overflow-hidden rounded-lg">
          <img src={`${import.meta.env.BASE_URL}waltz-cover.jpg`} alt="Waltz of the Flowers" className="h-full w-full object-cover" />
          <span className="absolute bottom-1 right-1 grid h-4 w-4 place-items-center rounded-full bg-ink/80 text-violet">
            <Sparkle className="h-2.5 w-2.5" />
          </span>
        </div>
        <div className="min-w-0 flex-1">
          <p className="font-display text-sm font-semibold text-text">Waltz of the Flowers</p>
          <p className="text-[12px] text-muted">Tchaikovsky</p>
          <p className="mt-1 text-[11px] text-muted/70">via YTune</p>
        </div>
      </div>
      <span aria-hidden="true" className="mt-3 flex w-full items-center justify-center gap-2 rounded-lg bg-gradient-to-r from-violet to-blue py-2.5 text-[13px] font-semibold text-ink shadow-lg shadow-violet/20 transition hover:brightness-110">
        Open in YouTube Music
      </span>
    </div>
  );
}
