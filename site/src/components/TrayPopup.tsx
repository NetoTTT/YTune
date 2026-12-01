import { useCallback, useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";

const H_LARGE  = 420;
const H_MEDIUM = 310;
const H_SMALL  = 240;
const H_MIN    = 210;
const H_MAX    = 520;

const TRACKS = [
  {
    src:     `${import.meta.env.BASE_URL}waltz.mp3`,
    cover:   `${import.meta.env.BASE_URL}waltz-cover.jpg`,
    title:   "Waltz of the Flowers",
    artist:  "Tchaikovsky • The Nutcracker • 1892",
    bg:      "linear-gradient(170deg,#2a2d1e 0%,#3a4e2a 20%,#526640 40%,#6a7850 58%,#7e8299 80%,#9498b0 100%)",
    overlay: "radial-gradient(ellipse at 38% 38%,rgba(216,208,200,.28) 0%,transparent 48%)",
  },
  {
    src:     `${import.meta.env.BASE_URL}sleeping-beauty.mp3`,
    cover:   `${import.meta.env.BASE_URL}sleeping-beauty-cover.jpg`,
    title:   "Sleeping Beauty Waltz",
    artist:  "Tchaikovsky • Sleeping Beauty • 1890",
    bg:      "linear-gradient(170deg,#0e0c09 0%,#1c1812 18%,#2a2018 36%,#3d2e1c 55%,#8a6035 78%,#c0b49a 100%)",
    overlay: "radial-gradient(ellipse at 62% 30%,rgba(192,180,154,.22) 0%,transparent 45%)",
  },
] as const;

function fmt(s: number) {
  const m = Math.floor(s / 60);
  return `${m}:${Math.floor(s % 60).toString().padStart(2, "0")}`;
}

function layout(h: number): "large" | "medium" | "small" {
  if (h >= H_MEDIUM + 40) return "large";
  if (h >= H_SMALL  + 20) return "medium";
  return "small";
}

function Visualizer({ playing }: { playing: boolean }) {
  const bars = [35,60,80,100,70,90,45,75,55,85,40,70,60,95,50,80,35,65,75,45];
  return (
    <div style={{ display:"flex", height:18, alignItems:"flex-end", gap:1.5 }}>
      {bars.map((v, i) => (
        <span key={i} style={{
          display:"block", width:2.5, borderRadius:2,
          background:"rgba(255,255,255,.42)",
          height:`${v}%`, transformOrigin:"bottom",
          transform: playing ? undefined : "scaleY(.2)",
          transition:"transform .35s",
          animation: playing
            ? `eq ${.5+(i%5)*.14}s ease-in-out ${i*.04}s infinite alternate`
            : "none",
        }} />
      ))}
    </div>
  );
}

const Btn = ({ d, onClick, size=15, opacity=.55 }: { d:string; onClick?:()=>void; size?:number; opacity?:number }) => (
  <button onClick={onClick} style={{ padding:6, color:`rgba(255,255,255,${opacity})`, background:"none", border:"none", cursor:"pointer" }}>
    <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor"><path d={d}/></svg>
  </button>
);

const IconBtn = ({ children }: { children: ReactNode }) => (
  <button style={{ padding:4, color:"rgba(255,255,255,.38)", background:"none", border:"none", cursor:"pointer", display:"flex" }}>
    {children}
  </button>
);

export default function TrayPopup() {
  const [trackIdx, setTrackIdx] = useState(0);
  const [playing,  setPlaying]  = useState(false);
  const [pos,      setPos]      = useState(0);
  const [duration, setDuration] = useState(0);
  const [height,   setHeight]   = useState(H_LARGE);
  const [dragging, setDragging] = useState(false);

  const audioRef  = useRef<HTMLAudioElement|null>(null);
  const cycleRef  = useRef<ReturnType<typeof setInterval>|null>(null);
  const dragRef   = useRef<{ startY: number; startH: number }|null>(null);
  const stepsRef  = useRef([H_LARGE, H_MEDIUM, H_SMALL]);
  const stepIdx   = useRef(0);
  const playingRef = useRef(playing);
  playingRef.current = playing;

  const track = TRACKS[trackIdx];

  // audio element — created once
  useEffect(() => {
    const audio = new Audio(TRACKS[0].src);
    audio.preload = "metadata";
    audioRef.current = audio;
    audio.addEventListener("loadedmetadata", () => setDuration(audio.duration));
    audio.addEventListener("timeupdate",     () => setPos(audio.currentTime));
    audio.addEventListener("ended",          () => setPlaying(false));
    return () => { audio.pause(); audio.src = ""; };
  }, []);

  // switch track: reload src, preserve playing state
  useEffect(() => {
    const audio = audioRef.current;
    if (!audio) return;
    const wasPlaying = playingRef.current;
    audio.pause();
    audio.src = TRACKS[trackIdx].src;
    audio.load();
    setPos(0);
    setDuration(0);
    if (wasPlaying) {
      audio.play().catch(() => setPlaying(false));
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [trackIdx]);

  // sync play/pause state → audio
  useEffect(() => {
    const audio = audioRef.current;
    if (!audio) return;
    if (playing) audio.play().catch(() => setPlaying(false));
    else         audio.pause();
  }, [playing]);

  // auto-cycle layouts every 3 s (pauses while user is dragging)
  useEffect(() => {
    cycleRef.current = setInterval(() => {
      if (dragRef.current) return;
      stepIdx.current = (stepIdx.current + 1) % stepsRef.current.length;
      setHeight(stepsRef.current[stepIdx.current]);
    }, 3000);
    return () => { if (cycleRef.current) clearInterval(cycleRef.current); };
  }, []);

  // drag-to-resize
  const onDragStart = useCallback((e: React.MouseEvent) => {
    e.preventDefault();
    dragRef.current = { startY: e.clientY, startH: height };
    setDragging(true);

    const onMove = (ev: MouseEvent) => {
      if (!dragRef.current) return;
      const delta = ev.clientY - dragRef.current.startY;
      const next  = Math.min(H_MAX, Math.max(H_MIN, dragRef.current.startH + delta));
      setHeight(next);
    };
    const onUp = () => {
      dragRef.current = null;
      setDragging(false);
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup",   onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup",   onUp);
  }, [height]);

  const skipTrack = useCallback((dir: 1 | -1) => {
    setTrackIdx(i => (i + dir + TRACKS.length) % TRACKS.length);
  }, []);

  const lyt   = layout(height);
  const pct   = duration > 0 ? (pos / duration) * 100 : 0;
  const artSz = lyt === "medium" ? 80 : 54;

  // ── sub-sections ──────────────────────────────────────────────────────────

  const Header = () => (
    <div style={{ display:"flex", alignItems:"center", justifyContent:"space-between", padding:"8px 10px 5px" }}>
      <span style={{
        fontFamily:"var(--font-display,system-ui)", fontWeight:700, fontSize:13, letterSpacing:".18em",
        background:"linear-gradient(135deg,#e8e8ea 40%,#a78bfa)",
        WebkitBackgroundClip:"text", WebkitTextFillColor:"transparent",
      }}>YTUNE</span>
      <div style={{ display:"flex" }}>
        {[
          "M12 12c2.7 0 4.8-2.1 4.8-4.8S14.7 2.4 12 2.4 7.2 4.5 7.2 7.2 9.3 12 12 12zm0 2.4c-3.2 0-9.6 1.6-9.6 4.8v2.4h19.2v-2.4c0-3.2-6.4-4.8-9.6-4.8z",
          "M3.9 12c0-1.7 1.4-3.1 3.1-3.1h4V7H7C4.2 7 2 9.2 2 12s2.2 5 5 5h4v-1.9H7c-1.7 0-3.1-1.4-3.1-3.1zM8 13h8v-2H8v2zm9-6h-4v1.9h4c1.7 0 3.1 1.4 3.1 3.1s-1.4 3.1-3.1 3.1h-4V17h4c2.8 0 5-2.2 5-5s-2.2-5-5-5z",
          "M19.14 12.94c.04-.3.06-.61.06-.94s-.02-.64-.07-.94l2.03-1.58a.49.49 0 0 0 .12-.61l-1.92-3.32a.49.49 0 0 0-.59-.22l-2.39.96c-.5-.38-1.03-.7-1.62-.94l-.36-2.54a.484.484 0 0 0-.48-.41h-3.84c-.24 0-.43.17-.47.41l-.36 2.54c-.59.24-1.13.57-1.62.94l-2.39-.96a.47.47 0 0 0-.59.22L2.74 8.87a.49.49 0 0 0 .12.61l2.03 1.58c-.05.3-.07.62-.07.94s.02.64.07.94l-2.03 1.58a.49.49 0 0 0-.12.61l1.92 3.32c.12.22.37.29.59.22l2.39-.96c.5.38 1.03.7 1.62.94l.36 2.54c.05.24.24.41.48.41h3.84c.24 0 .44-.17.47-.41l.36-2.54c.59-.24 1.13-.56 1.62-.94l2.39.96c.22.08.47 0 .59-.22l1.92-3.32a.49.49 0 0 0-.12-.61l-2.01-1.58zM12 15.6c-1.98 0-3.6-1.62-3.6-3.6s1.62-3.6 3.6-3.6 3.6 1.62 3.6 3.6-1.62 3.6-3.6 3.6z",
          "M19 19H5V5h7V3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7h-2v7zM14 3v2h3.59l-9.83 9.83 1.41 1.41L19 6.41V10h2V3h-7z",
        ].map((d,i) => (
          <IconBtn key={i}>
            <svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor"><path d={d}/></svg>
          </IconBtn>
        ))}
      </div>
    </div>
  );

  return (
    <div style={{ display:"flex", flexDirection:"column", alignItems:"center" }}>

      {/* ── Popup shell ── */}
      <div style={{
        width: 310, height, borderRadius:16, overflow:"hidden",
        border:"1px solid rgba(255,255,255,.1)",
        boxShadow:"0 24px 80px rgba(0,0,0,.65)",
        position:"relative",
        transition: dragging ? "none" : "height .28s cubic-bezier(.16,1,.3,1)",
        fontFamily:"var(--font-sans,system-ui)",
        userSelect:"none",
      }}>
        {/* art-extracted background — transitions with track */}
        <div style={{ position:"absolute",inset:0,background:track.bg,zIndex:0,transition:"background .6s ease" }}/>
        <div style={{ position:"absolute",inset:0,background:track.overlay,zIndex:0 }}/>
        <div style={{ position:"absolute",inset:0,background:"rgba(10,7,3,.52)",zIndex:0 }}/>

        {/* scrollable content */}
        <div style={{ position:"relative",zIndex:1,height:"100%",display:"flex",flexDirection:"column",overflow:"hidden" }}>
          <Header/>

          {/* ── Art section: switches layout based on height ── */}
          <div style={{ flex:1, overflow:"hidden", display:"flex", flexDirection:"column" }}>
            {lyt === "large" ? (
              /* full-width art */
              <div style={{ margin:"0 10px 10px",borderRadius:10,overflow:"hidden",position:"relative",flex:1,minHeight:0 }}>
                <img src={track.cover} alt="cover" style={{ width:"100%",height:"100%",objectFit:"cover",objectPosition:"top",display:"block" }}/>
                <div style={{ position:"absolute",inset:0,background:"linear-gradient(to top,rgba(20,16,10,.92) 0%,transparent 55%)" }}/>
                <div style={{ position:"absolute",bottom:0,left:0,right:0,padding:"0 12px 14px" }}>
                  <p style={{ fontSize:16,fontWeight:600,color:"#fff",margin:0,overflow:"hidden",textOverflow:"ellipsis",whiteSpace:"nowrap" }}>
                    {track.title}
                  </p>
                  <p style={{ fontSize:11,color:"rgba(255,255,255,.5)",margin:"3px 0 0" }}>
                    {track.artist}
                  </p>
                </div>
              </div>
            ) : (
              /* side-by-side art */
              <div style={{ display:"flex",alignItems:"center",gap:10,padding:"0 10px 10px" }}>
                <img
                  src={track.cover}
                  alt="cover"
                  style={{ width:artSz,height:artSz,borderRadius:8,flexShrink:0,objectFit:"cover",objectPosition:"top",display:"block" }}
                />
                <div style={{ flex:1,minWidth:0 }}>
                  <p style={{ fontSize:lyt==="medium"?14:13,fontWeight:600,color:"#fff",margin:0,overflow:"hidden",textOverflow:"ellipsis",whiteSpace:"nowrap" }}>
                    {track.title}
                  </p>
                  <p style={{ fontSize:11,color:"rgba(255,255,255,.45)",margin:"3px 0 0",overflow:"hidden",textOverflow:"ellipsis",whiteSpace:"nowrap" }}>
                    {track.artist}
                  </p>
                </div>
              </div>
            )}
          </div>

          {/* ── Progress ── */}
          <div style={{ padding:"0 12px 4px" }}>
            <div
              style={{ position:"relative",height:3,borderRadius:99,background:"rgba(255,255,255,.15)",cursor:"pointer" }}
              onClick={e => {
                const r = e.currentTarget.getBoundingClientRect();
                const t = ((e.clientX - r.left) / r.width) * duration;
                if (audioRef.current) audioRef.current.currentTime = t;
                setPos(t);
              }}
            >
              <div style={{ height:"100%",width:`${pct}%`,borderRadius:99,background:"rgba(255,255,255,.72)",transition:"width 1s linear" }}/>
              <span style={{ position:"absolute",top:"50%",left:`calc(${pct}% - 6px)`,transform:"translateY(-50%)",
                width:12,height:12,borderRadius:"50%",background:"#fff",display:"block",
                boxShadow:"0 0 4px rgba(0,0,0,.4)",transition:"left 1s linear" }}/>
            </div>
            <div style={{ display:"flex",justifyContent:"space-between",fontSize:10,color:"rgba(255,255,255,.32)",marginTop:5 }}>
              <span>{fmt(pos)}</span><span>{fmt(duration)}</span>
            </div>
          </div>

          {/* ── Controls ── */}
          <div style={{ display:"flex",alignItems:"center",justifyContent:"space-between",padding:"2px 6px" }}>
            {/* shuffle */}
            <Btn d="M10.59 9.17 5.41 4 4 5.41l5.17 5.17 1.42-1.41zM14.5 4l2.04 2.04L4 18.59 5.41 20 17.96 7.46 20 9.5V4h-5.5zm.33 9.41-1.41 1.41 3.13 3.13L14.5 20H20v-5.5l-2.04 2.04-3.13-3.13z" opacity={.3}/>
            {/* prev track */}
            <Btn d="M6 6h2v12H6zm3.5 6 8.5 6V6z" onClick={() => skipTrack(-1)}/>
            {/* play/pause */}
            <button onClick={() => setPlaying(v=>!v)} style={{
              width:38,height:38,borderRadius:"50%",display:"flex",alignItems:"center",justifyContent:"center",
              background:"rgba(255,255,255,.14)",border:"1px solid rgba(255,255,255,.18)",
              color:"#fff",cursor:"pointer",flexShrink:0
            }}>
              {playing
                ? <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor"><path d="M6 5h4v14H6zM14 5h4v14h-4z"/></svg>
                : <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor"><path d="M8 5v14l11-7z"/></svg>
              }
            </button>
            {/* next track */}
            <Btn d="M16 6h2v12h-2zM6 18l8.5-6L6 6z" onClick={() => skipTrack(1)}/>
            {/* repeat */}
            <Btn d="M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4z" opacity={.3}/>
          </div>

          {/* ── Like / dislike + visualizer ── */}
          <div style={{ display:"flex",alignItems:"center",justifyContent:"space-between",padding:"2px 10px 10px" }}>
            <div style={{ display:"flex",gap:4 }}>
              <Btn size={15} opacity={.3} d="M1 21h4V9H1v12zm22-11c0-1.1-.9-2-2-2h-6.31l.95-4.57.03-.32c0-.41-.17-.79-.44-1.06L14.17 1 7.59 7.59C7.22 7.95 7 8.45 7 9v10c0 1.1.9 2 2 2h9c.83 0 1.54-.5 1.84-1.22l3.02-7.05c.09-.23.14-.47.14-.73v-2z"/>
              <Btn size={15} opacity={.3} d="M15 3H6c-.83 0-1.54.5-1.84 1.22l-3.02 7.05c-.09.23-.14.47-.14.73v2c0 1.1.9 2 2 2h6.31l-.95 4.57-.03.32c0 .41.17.79.44 1.06L9.83 23l6.59-6.59c.36-.36.58-.86.58-1.41V5c0-1.1-.9-2-2-2zm4 0v12h4V3h-4z"/>
            </div>
            <Visualizer playing={playing}/>
          </div>
        </div>
      </div>

      {/* ── Drag handle ── */}
      <div
        onMouseDown={onDragStart}
        style={{
          width:40, height:10, marginTop:4, cursor:"ns-resize",
          display:"flex", alignItems:"center", justifyContent:"center",
        }}
        title="Drag to resize"
      >
        <div style={{ width:32,height:3,borderRadius:99,background:"rgba(255,255,255,.18)" }}/>
      </div>
    </div>
  );
}
