// YTune "listen together" relay (Cloudflare Worker + one Durable Object per room).
//
// It only relays small JSON messages between the people in a room: the host's playback state goes
// to the guests, and each one plays the track on their OWN official YouTube Music player and account
// (history and Recap count for everyone; nothing is streamed through here). See PROTOCOL.md.
//
// Cost (built for the free plan):
// - WebSockets use the Hibernation API: an idle room is not kept in memory.
// - Heartbeats ({"t":"ping"}) are answered by the runtime's auto-response: they never wake the
//   object and are not billed; the host's liveness is read from the auto-response timestamp.
// - No storage writes in the hot path: the shared state lives in the host socket's attachment
//   (kept across hibernation). The only storage use is one alarm per room every ALARM_MS.
import { DurableObject } from "cloudflare:workers";

export interface Env {
  ROOMS: DurableObjectNamespace<Room>;
}

const CODE_CHARS = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"; // no 0/O, 1/I
const CODE_LEN = 6;
const MAX_MEMBERS = 12;
const MAX_MSG = 2048; // bytes
const NAME_MAX = 32;
/** Clients send {"t":"ping"} this often (seconds): answered by the runtime, never wakes the room. */
const HEARTBEAT_S = 20;
/** The room checks its host this often; a host silent for HOST_SILENT_MS is dropped. */
const ALARM_MS = 5 * 60_000;
const HOST_SILENT_MS = 2 * 60_000;
const PING = '{"t":"ping"}';
const PONG = '{"t":"pong"}';

function newCode(): string {
  const b = crypto.getRandomValues(new Uint8Array(CODE_LEN));
  return [...b].map((x) => CODE_CHARS[x % CODE_CHARS.length]).join("");
}

function validCode(c: string): boolean {
  return c.length === CODE_LEN && [...c].every((ch) => CODE_CHARS.includes(ch));
}

/** The playback state the host shares. Anything else in the message is dropped. */
interface State {
  vid: string; // YouTube video id (11 chars)
  pos: number; // seconds into the track when the host sent it
  playing: boolean;
  rt?: number; // relay clock (ms) when it was received: guests extrapolate from it
  title?: string;
  artist?: string;
  thumb?: string;
  dur?: number;
}

function cleanState(v: any): State | null {
  if (!v || typeof v !== "object") return null;
  if (typeof v.vid !== "string" || !/^[A-Za-z0-9_-]{11}$/.test(v.vid)) return null;
  const num = (x: any) => (typeof x === "number" && Number.isFinite(x) ? x : null);
  const pos = num(v.pos);
  if (pos === null || pos < 0 || typeof v.playing !== "boolean") return null;
  const str = (x: any, n: number) => (typeof x === "string" ? x.slice(0, n) : undefined);
  const thumb = typeof v.thumb === "string" && /^https:\/\/[a-z0-9.-]*(ytimg|googleusercontent|ggpht)\.com\//.test(v.thumb) ? v.thumb.slice(0, 300) : undefined;
  const dur = num(v.dur);
  return { vid: v.vid, pos, playing: v.playing, title: str(v.title, 200), artist: str(v.artist, 200), thumb, dur: dur !== null && dur >= 0 ? dur : undefined };
}

function cleanName(n: string | null): string {
  const s = (n ?? "").replace(/[\u0000-\u001f]/g, "").trim().slice(0, NAME_MAX);
  return s || "Guest";
}

/** Per-socket data, kept across hibernation (serializeAttachment, 2 KB max). */
interface Tag {
  id: string;
  name: string;
  host: boolean;
  since: number;
  /** host only: the last shared state */
  state?: State;
}

export class Room extends DurableObject<Env> {
  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair(PING, PONG));
  }

  async fetch(req: Request): Promise<Response> {
    if (req.headers.get("Upgrade") !== "websocket") return new Response("expected a websocket", { status: 426 });
    const url = new URL(req.url);
    const isHost = url.searchParams.get("role") === "host";
    const socks = this.ctx.getWebSockets();
    const host = this.host();
    if (isHost && host) return new Response("room already has a host", { status: 409 });
    if (!isHost && !host) return new Response("no such room", { status: 404 });
    if (socks.length >= MAX_MEMBERS) return new Response("room is full", { status: 403 });
    const [client, server] = Object.values(new WebSocketPair());
    const tag: Tag = { id: crypto.randomUUID().slice(0, 8), name: cleanName(url.searchParams.get("name")), host: isHost, since: Date.now() };
    this.ctx.acceptWebSocket(server);
    server.serializeAttachment(tag);
    server.send(JSON.stringify({ t: "hello", id: tag.id, host: isHost, heartbeat: HEARTBEAT_S, now: Date.now() }));
    const st = host && this.tag(host)?.state;
    if (st) server.send(JSON.stringify({ t: "state", ...st }));
    this.broadcastMembers();
    if (isHost && (await this.ctx.storage.getAlarm()) === null) await this.ctx.storage.setAlarm(Date.now() + ALARM_MS);
    return new Response(null, { status: 101, webSocket: client });
  }

  private tag(ws: WebSocket): Tag | null {
    return (ws.deserializeAttachment() as Tag) ?? null;
  }

  private host(except?: WebSocket): WebSocket | undefined {
    return this.ctx.getWebSockets().find((w) => w !== except && this.tag(w)?.host);
  }

  private broadcast(msg: object, except?: WebSocket) {
    const s = JSON.stringify(msg);
    for (const w of this.ctx.getWebSockets()) {
      if (w !== except) {
        try {
          w.send(s);
        } catch {}
      }
    }
  }

  private broadcastMembers(except?: WebSocket) {
    const list = this.ctx
      .getWebSockets()
      .filter((w) => w !== except)
      .map((w) => this.tag(w))
      .filter((t): t is Tag => !!t)
      .map((t) => ({ id: t.id, name: t.name, host: t.host }));
    this.broadcast({ t: "members", list }, except);
  }

  async webSocketMessage(ws: WebSocket, data: string | ArrayBuffer) {
    const size = typeof data === "string" ? data.length : data.byteLength;
    if (size > MAX_MSG) return ws.close(1009, "message too big");
    let m: any;
    try {
      m = JSON.parse(typeof data === "string" ? data : new TextDecoder().decode(data));
    } catch {
      return;
    }
    const tag = this.tag(ws);
    if (!tag) return;
    switch (m?.t) {
      case "state": {
        if (!tag.host) return; // only the host drives playback
        const st = cleanState(m);
        if (!st) return;
        st.rt = Date.now();
        tag.state = st;
        ws.serializeAttachment(tag); // no storage write
        this.broadcast({ t: "state", ...st }, ws);
        break;
      }
      case "sync":
        // clock sync (once on join): the client estimates relay time = now + rtt/2
        ws.send(JSON.stringify({ t: "sync", at: m.at ?? null, now: Date.now() }));
        break;
      case "suggest": {
        // a guest proposes a track; only the host gets it and decides
        if (tag.host || typeof m.vid !== "string" || !/^[A-Za-z0-9_-]{11}$/.test(m.vid)) return;
        const title = typeof m.title === "string" ? m.title.slice(0, 200) : undefined;
        this.host()?.send(JSON.stringify({ t: "suggest", from: tag.name, vid: m.vid, title }));
        break;
      }
    }
  }

  async webSocketClose(ws: WebSocket) {
    const tag = this.tag(ws);
    try {
      ws.close();
    } catch {}
    if (tag?.host) {
      // no host, no room: guests are told and disconnected
      this.broadcast({ t: "closed", why: "host left" }, ws);
      for (const w of this.ctx.getWebSockets()) {
        if (w !== ws) {
          try {
            w.close(1000, "host left");
          } catch {}
        }
      }
      await this.ctx.storage.deleteAlarm();
      return;
    }
    this.broadcastMembers(ws);
  }

  async webSocketError(ws: WebSocket) {
    await this.webSocketClose(ws);
  }

  /** Every ALARM_MS while a host is in: drops a host whose heartbeats stopped (dead connection). */
  async alarm() {
    const host = this.host();
    if (!host) return;
    const t = this.tag(host);
    const last = this.ctx.getWebSocketAutoResponseTimestamp(host)?.getTime() ?? t?.since ?? 0;
    if (Date.now() - Math.max(last, t?.state?.rt ?? 0) > HOST_SILENT_MS) {
      try {
        host.close(1001, "host silent");
      } catch {}
      await this.webSocketClose(host);
      return;
    }
    await this.ctx.storage.setAlarm(Date.now() + ALARM_MS);
  }
}

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const url = new URL(req.url);
    if (url.pathname === "/" || url.pathname === "/health") return new Response("ytune relay ok\n");
    // POST /room: a fresh code (the host then connects with role=host); no object is touched
    if (url.pathname === "/room" && req.method === "POST") return Response.json({ code: newCode() });
    const m = url.pathname.match(/^\/room\/([A-Z0-9]+)$/);
    if (m) {
      if (!validCode(m[1])) return new Response("bad room code", { status: 400 });
      return env.ROOMS.getByName(m[1]).fetch(req);
    }
    return new Response("not found", { status: 404 });
  },
};
