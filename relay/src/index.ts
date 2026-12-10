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
// - No storage writes in the hot path: the shared state and room settings live in the host
//   socket's attachment (kept across hibernation). The shared room queue and the suggestions list
//   (v2) can exceed the 2 KB attachment, so they are kept in memory and written to storage (one
//   key) ONLY when they change (a send, a host edit): never per state message or heartbeat. They
//   are read back once after the object wakes from hibernation. Besides that, one alarm per room
//   every ALARM_MS.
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

const num = (x: any) => (typeof x === "number" && Number.isFinite(x) ? x : null);
const str = (x: any, n: number) => (typeof x === "string" ? x.slice(0, n) : undefined);
const validVid = (v: any): v is string => typeof v === "string" && /^[A-Za-z0-9_-]{11}$/.test(v);
const cleanThumb = (t: any) =>
  typeof t === "string" && /^https:\/\/[a-z0-9.-]*(ytimg|googleusercontent|ggpht)\.com\//.test(t) ? t.slice(0, 300) : undefined;

/** Track metadata shared by state, send and queue entries. */
function cleanTrack(v: any): { vid: string; title?: string; artist?: string; thumb?: string; dur?: number } | null {
  if (!v || typeof v !== "object" || !validVid(v.vid)) return null;
  const dur = num(v.dur);
  return { vid: v.vid, title: str(v.title, 200), artist: str(v.artist, 200), thumb: cleanThumb(v.thumb), dur: dur !== null && dur >= 0 ? dur : undefined };
}

function cleanState(v: any): State | null {
  const t = cleanTrack(v);
  if (!t) return null;
  const pos = num(v.pos);
  if (pos === null || pos < 0 || typeof v.playing !== "boolean") return null;
  return { vid: t.vid, pos, playing: v.playing, title: t.title, artist: t.artist, thumb: t.thumb, dur: t.dur };
}

/** Room settings (v2), set by the host. */
interface Settings {
  /** "host": the host plays their own queue, members suggest. "requests": only sent songs play. */
  mode: "host" | "requests";
  /** members may send songs (suggestions in "host" mode, queue entries in "requests" mode) */
  accept_sends: boolean;
  /** "host" mode: suggestions go straight to the host's queue (no accept step) */
  auto_play: boolean;
}
const DEFAULT_SETTINGS: Settings = { mode: "host", accept_sends: true, auto_play: false };

/** An entry of the shared room queue or of the suggestions list. */
interface Entry {
  id: string;
  vid: string;
  title?: string;
  artist?: string;
  thumb?: string;
  dur?: number;
  /** sender display name */
  from: string;
  /** sender member id */
  by: string;
}
const MAX_QUEUE = 100;
const MAX_SUGG = 50;
const MAX_PENDING_PER_MEMBER = 10;
const STORE_KEY = "lists";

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
  /** host only: room settings (v2) */
  room?: Settings;
}

export class Room extends DurableObject<Env> {
  /** in-memory copy of the stored lists; null until loaded after a (re)start or hibernation */
  private lists: { queue: Entry[]; sugg: Entry[] } | null = null;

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
    const ht = host && this.tag(host);
    if (ht && ht.state) server.send(JSON.stringify({ t: "state", ...ht.state }));
    if (isHost) {
      // a new host starts a fresh room: drop anything left over from a previous host
      this.lists = { queue: [], sugg: [] };
      await this.ctx.storage.delete(STORE_KEY);
    } else {
      server.send(JSON.stringify({ t: "room", ...((ht && ht.room) || DEFAULT_SETTINGS) }));
      const l = await this.load();
      server.send(JSON.stringify({ t: "queue", list: l.queue }));
      server.send(JSON.stringify({ t: "suggestions", list: l.sugg }));
    }
    this.broadcastMembers();
    if (isHost && (await this.ctx.storage.getAlarm()) === null) await this.ctx.storage.setAlarm(Date.now() + ALARM_MS);
    return new Response(null, { status: 101, webSocket: client });
  }

  private tag(ws: WebSocket): Tag | null {
    return (ws.deserializeAttachment() as Tag) ?? null;
  }

  private settings(): Settings {
    const h = this.host();
    return (h && this.tag(h)?.room) || DEFAULT_SETTINGS;
  }

  private async load() {
    if (!this.lists) this.lists = (await this.ctx.storage.get<{ queue: Entry[]; sugg: Entry[] }>(STORE_KEY)) ?? { queue: [], sugg: [] };
    return this.lists;
  }

  /** Persist and broadcast one list after a change (the only storage writes besides the alarm). */
  private async changed(which: "queue" | "sugg") {
    const l = await this.load();
    await this.ctx.storage.put(STORE_KEY, l);
    this.broadcast(which === "queue" ? { t: "queue", list: l.queue } : { t: "suggestions", list: l.sugg });
  }

  /** A member (or the host) sends a track: routed by the room mode. */
  private async send(ws: WebSocket, tag: Tag, m: any) {
    const s = this.settings();
    const tr = cleanTrack(m);
    if (!tr) return;
    const refuse = (why: string) => ws.send(JSON.stringify({ t: "refused", what: "send", why }));
    if (!s.accept_sends && !tag.host) return refuse("sends off");
    const e: Entry = { id: crypto.randomUUID().slice(0, 8), ...tr, from: tag.name, by: tag.id };
    const l = await this.load();
    if (s.mode === "requests") {
      if (l.queue.length >= MAX_QUEUE) return refuse("queue full");
      if (!tag.host && l.queue.filter((x) => x.by === tag.id).length >= MAX_PENDING_PER_MEMBER) return refuse("too many pending");
      l.queue.push(e); // arrival order
      await this.changed("queue");
      return;
    }
    // "host" mode: the host plays their own queue; a send is a suggestion
    if (tag.host) return refuse("host mode");
    if (s.auto_play) {
      // straight to the host, who adds it to their queue
      this.host()?.send(JSON.stringify({ t: "suggest", auto: true, ...e }));
      return;
    }
    if (l.sugg.length >= MAX_SUGG) return refuse("suggestions full");
    if (l.sugg.filter((x) => x.by === tag.id).length >= MAX_PENDING_PER_MEMBER) return refuse("too many pending");
    l.sugg.push(e);
    this.host()?.send(JSON.stringify({ t: "suggest", ...e })); // v1 hosts keep working
    await this.changed("sugg");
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
      case "suggest": // v1: same as send (only a guest, only vid/title)
        if (tag.host) return;
        await this.send(ws, tag, { vid: m.vid, title: m.title });
        break;
      case "send":
        await this.send(ws, tag, m);
        break;
      case "room": {
        if (!tag.host) return;
        const cur = tag.room ?? DEFAULT_SETTINGS;
        const room: Settings = {
          mode: m.mode === "requests" || m.mode === "host" ? m.mode : cur.mode,
          accept_sends: typeof m.accept_sends === "boolean" ? m.accept_sends : cur.accept_sends,
          auto_play: typeof m.auto_play === "boolean" ? m.auto_play : cur.auto_play,
        };
        if (tag.room && JSON.stringify(tag.room) === JSON.stringify(room)) return;
        tag.room = room;
        ws.serializeAttachment(tag); // no storage write
        this.broadcast({ t: "room", ...room });
        break;
      }
      case "queue_op": {
        if (!tag.host) return;
        const l = await this.load();
        const q = l.queue;
        const i = q.findIndex((x) => x.id === m.id);
        switch (m.op) {
          case "remove":
            if (i < 0) return;
            q.splice(i, 1);
            break;
          case "move": {
            const to = num(m.to);
            if (i < 0 || to === null) return;
            const [e] = q.splice(i, 1);
            q.splice(Math.max(0, Math.min(q.length, Math.trunc(to))), 0, e);
            break;
          }
          case "clear":
            if (!q.length) return;
            q.length = 0;
            break;
          case "pop": // the host took the head to play (id optional: guards against a stale head)
            if (!q.length || (m.id !== undefined && q[0].id !== m.id)) return;
            q.shift();
            break;
          default:
            return;
        }
        await this.changed("queue");
        break;
      }
      case "sugg_op": {
        // host accepts (adds it to their own queue on their side) or dismisses a suggestion
        if (!tag.host) return;
        const l = await this.load();
        if (m.op === "clear") {
          if (!l.sugg.length) return;
          l.sugg.length = 0;
        } else if (m.op === "accept" || m.op === "dismiss") {
          const i = l.sugg.findIndex((x) => x.id === m.id);
          if (i < 0) return;
          l.sugg.splice(i, 1);
        } else return;
        await this.changed("sugg");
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
      this.lists = null;
      await this.ctx.storage.delete(STORE_KEY);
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
