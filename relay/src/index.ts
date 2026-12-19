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
  /** per-IP limits (wrangler.toml [[ratelimits]]); optional so local tests run without them */
  LIMIT_ROOMS?: RateLimit;
  LIMIT_JOIN?: RateLimit;
}

/** false when this client IP went over `rl` (keys are per IP; a missing binding never limits). */
async function allowed(rl: RateLimit | undefined, req: Request): Promise<boolean> {
  if (!rl) return true;
  const ip = req.headers.get("CF-Connecting-IP") ?? "local";
  try {
    return (await rl.limit({ key: ip })).success;
  } catch {
    return true;
  }
}
const tooMany = () => new Response("too many requests", { status: 429 });

const CODE_CHARS = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"; // no 0/O, 1/I
const CODE_LEN = 6;
const MAX_MEMBERS = 12;
const MAX_MSG = 2048; // bytes
/** The host's `upcoming` list (v3) may be larger than other messages. */
const MAX_HOST_MSG = 16384;
/** Most items of the host's upcoming list: v3 sent the next 20; v4 a window of up to 10 played
 * tracks, the current one (`cur`) and 20 next. */
const MAX_UPCOMING = 31;
/** Attachment budget: the upcoming list goes to storage when the host's tag would exceed it. */
const ATTACH_MAX = 1900;
/** Control ops a DJ may ask the host for (v3). */
const CTL_OPS = ["next", "prev", "play", "pause", "add", "queue_op", "jump", "seek"];
/** A room queue entry id (ours are 8 chars of a UUID). */
const validId = (v: any): v is string => typeof v === "string" && /^[A-Za-z0-9-]{1,16}$/.test(v);
const NAME_MAX = 32;
/** Clients send {"t":"ping"} this often (seconds): answered by the runtime, never wakes the room. */
const HEARTBEAT_S = 20;
/** The room checks its host this often; a host silent for HOST_SILENT_MS is dropped. */
const ALARM_MS = 5 * 60_000;
const HOST_SILENT_MS = 2 * 60_000;
/** A host with a key whose connection drops keeps its room this long, so a network blip does not end it. */
const HOST_GRACE_MS = 2 * 60_000;
const AWAY_KEY = "away";
const HOSTKEY_KEY = "hostkey";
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
/** v5: most liked vids a member shares, and the longest photo URL kept */
const MAX_LIKES = 60;
const PHOTO_MAX = 400;
/** v5: a profile photo on Google's image hosts (https only), else dropped */
function cleanPhoto(p: any): string | undefined {
  if (typeof p !== "string" || p.length > PHOTO_MAX || /[\s\u0000-\u001f]/.test(p)) return undefined;
  let u: URL;
  try {
    u = new URL(p);
  } catch {
    return undefined;
  }
  if (u.protocol !== "https:" || u.username || u.password || u.port) return undefined;
  const h = u.hostname;
  return [".googleusercontent.com", ".ggpht.com"].some((d) => h.endsWith(d) && h.length > d.length) ? p : undefined;
}
/** v5: the vids of a `likes` message, valid, each once, capped */
function cleanLikes(v: any): string[] {
  const out: string[] = [];
  for (const x of Array.isArray(v) ? v.slice(0, MAX_LIKES * 2) : []) {
    if (out.length >= MAX_LIKES) break;
    if (validVid(x) && !out.includes(x)) out.push(x);
  }
  return out;
}
const cleanThumb = (t: any) =>
  typeof t === "string" && /^https:\/\/[a-z0-9.-]*(ytimg|googleusercontent|ggpht)\.com\//.test(t) ? t.slice(0, 300) : undefined;

/** The `upcoming` message: `cur` / `at` only when the host sent a v4 window. */
function upMsg(list: object[], cur?: number, at?: number): object {
  return cur === undefined ? { t: "upcoming", list } : { t: "upcoming", list, cur, at: at ?? 0 };
}

/** Track metadata shared by state, send and queue entries. */
function cleanTrack(v: any): { vid: string; title?: string; artist?: string; thumb?: string; dur?: number } | null {
  if (!v || typeof v !== "object" || !validVid(v.vid)) return null;
  const dur = num(v.dur);
  return { vid: v.vid, title: str(v.title, 200), artist: str(v.artist, 200), thumb: cleanThumb(v.thumb), dur: dur !== null && dur >= 0 ? dur : undefined };
}

/** v5: who added a host queue item (`by` member id, `from` name), kept only when well formed. */
function cleanSender(v: any): { by?: string; from?: string } {
  if (!v || typeof v.by !== "string" || !/^[A-Za-z0-9-]{1,16}$/.test(v.by)) return {};
  const from = typeof v.from === "string" ? v.from.slice(0, 32) : "";
  return from ? { by: v.by, from } : { by: v.by };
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

/** v6: the YTune apps a member may say it runs (anything else is dropped) */
const APPS = ["lite", "tui", "android"];

/** Per-socket data, kept across hibernation (serializeAttachment, 2 KB max). */
interface Tag {
  id: string;
  name: string;
  host: boolean;
  since: number;
  /** host only: its reconnect key; a replaced host's socket closes without ending the room */
  key?: string;
  replaced?: boolean;
  /** host only: the last shared state */
  state?: State;
  /** host only: room settings (v2) */
  room?: Settings;
  /** host only: its upcoming list (v3), when it fits the attachment */
  up?: object[];
  /** host only (v4): the window's current index in `up` and the host queue index of `up[0]` */
  upCur?: number;
  upAt?: number;
  /** guest only: temporary DJ granted by the host (v3), for this connection only */
  dj?: boolean;
  /** v5: the room songs this member liked, and its profile photo */
  likes?: string[];
  photo?: string;
  /** v6: which YTune the member runs (`lite`, `tui`, `android`), from the `app` query parameter */
  app?: string;
}

/** A tag that still fits the attachment: as a last resort its likes are cut (v5). */
function fitted(tag: Tag): Tag {
  while (JSON.stringify(tag).length > ATTACH_MAX && tag.likes && tag.likes.length) {
    tag.likes = tag.likes.slice(0, Math.floor(tag.likes.length / 2));
  }
  if (tag.likes && !tag.likes.length) delete tag.likes;
  return tag;
}

interface Lists {
  queue: Entry[];
  sugg: Entry[];
  /** the host's upcoming list (v3) when it does not fit the attachment, with its v4 `cur` / `at` */
  up?: object[];
  upCur?: number;
  upAt?: number;
}

export class Room extends DurableObject<Env> {
  /** in-memory copy of the stored lists; null until loaded after a (re)start or hibernation */
  private lists: Lists | null = null;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair(PING, PONG));
  }

  async fetch(req: Request): Promise<Response> {
    if (req.headers.get("Upgrade") !== "websocket") return new Response("expected a websocket", { status: 426 });
    const url = new URL(req.url);
    const isHost = url.searchParams.get("role") === "host";
    const socks = this.ctx.getWebSockets();
    let host = this.host();
    const key = url.searchParams.get("key");
    const goodKey = typeof key === "string" && /^[A-Za-z0-9]{16,40}$/.test(key) ? key : undefined;
    const storedKey = await this.ctx.storage.get<string>(HOSTKEY_KEY);
    const away = await this.ctx.storage.get<number>(AWAY_KEY);
    const ownKey = !!goodKey && goodKey === storedKey;
    let resumed = false;
    if (isHost && host) {
      // the same host coming back while its old socket still looks open: the old one is replaced
      if (!ownKey) return new Response("room already has a host", { status: 409 });
      const old = host;
      const ot = this.tag(old);
      if (ot) old.serializeAttachment({ ...ot, host: false, replaced: true });
      try {
        old.close(1000, "replaced");
      } catch {}
      host = undefined;
      resumed = true;
    } else if (isHost && away !== undefined) {
      // the room is waiting for its host: only that host may take it back
      if (!ownKey) return new Response("room already has a host", { status: 409 });
      resumed = true;
    }
    if (!isHost && !host && away === undefined) return new Response("no such room", { status: 404 });
    if (socks.length >= MAX_MEMBERS) return new Response("room is full", { status: 403 });
    const [client, server] = Object.values(new WebSocketPair());
    const tag: Tag = { id: crypto.randomUUID().slice(0, 8), name: cleanName(url.searchParams.get("name")), host: isHost, since: Date.now() };
    if (isHost && goodKey) tag.key = goodKey;
    const app = url.searchParams.get("app");
    if (app && APPS.includes(app)) tag.app = app;
    this.ctx.acceptWebSocket(server);
    server.serializeAttachment(tag);
    server.send(JSON.stringify({ t: "hello", v: 6, id: tag.id, host: isHost, heartbeat: HEARTBEAT_S, now: Date.now() }));
    const ht = host && this.tag(host);
    if (ht && ht.state) server.send(JSON.stringify({ t: "state", ...ht.state }));
    if (isHost && resumed) {
      // the host is back: the room goes on with its lists
      await this.ctx.storage.delete(AWAY_KEY);
      const l = await this.load();
      server.send(JSON.stringify({ t: "queue", list: l.queue }));
      server.send(JSON.stringify({ t: "suggestions", list: l.sugg }));
      this.broadcast({ t: "host_back" }, server);
    } else if (isHost) {
      // a new host starts a fresh room: drop anything left over from a previous host
      this.lists = { queue: [], sugg: [] };
      await this.ctx.storage.delete([STORE_KEY, AWAY_KEY]);
      if (goodKey) await this.ctx.storage.put(HOSTKEY_KEY, goodKey);
      else await this.ctx.storage.delete(HOSTKEY_KEY);
    } else {
      server.send(JSON.stringify({ t: "room", ...((ht && ht.room) || DEFAULT_SETTINGS) }));
      const l = await this.load();
      server.send(JSON.stringify({ t: "queue", list: l.queue }));
      server.send(JSON.stringify({ t: "suggestions", list: l.sugg }));
      server.send(JSON.stringify(ht && ht.up ? upMsg(ht.up, ht.upCur, ht.upAt) : upMsg(l.up || [], l.upCur, l.upAt)));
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
    if (!this.lists) this.lists = (await this.ctx.storage.get<Lists>(STORE_KEY)) ?? { queue: [], sugg: [] };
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
    // the host and a DJ (v3) may always send; a DJ has no pending cap either
    const trusted = tag.host || !!tag.dj;
    if (!s.accept_sends && !trusted) return refuse("sends off");
    const e: Entry = { id: crypto.randomUUID().slice(0, 8), ...tr, from: tag.name, by: tag.id };
    const l = await this.load();
    if (s.mode === "requests") {
      if (l.queue.length >= MAX_QUEUE) return refuse("queue full");
      if (!trusted && l.queue.filter((x) => x.by === tag.id).length >= MAX_PENDING_PER_MEMBER) return refuse("too many pending");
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
      .map((t) => {
        const o: any = { id: t.id, name: t.name, host: t.host };
        if (t.dj) o.dj = true;
        if (t.photo) o.photo = t.photo;
        if (t.app) o.app = t.app;
        if (t.likes && t.likes.length) o.likes = t.likes;
        return o;
      });
    this.broadcast({ t: "members", list }, except);
  }

  /** v5: a member's likes among the room's songs and its photo, kept on its socket and shared
   *  with the members list. A host whose upcoming list no longer fits moves it to storage. */
  private async likes(ws: WebSocket, tag: Tag, m: any) {
    const likes = cleanLikes(m.vids);
    const photo = cleanPhoto(m.photo);
    if (JSON.stringify(likes) === JSON.stringify(tag.likes ?? []) && photo === tag.photo) return;
    const next: Tag = { ...tag, likes };
    if (!likes.length) delete next.likes;
    if (photo) next.photo = photo;
    else delete next.photo;
    if (JSON.stringify(next).length > ATTACH_MAX && next.up) {
      const l = await this.load();
      l.up = next.up;
      if (next.upCur === undefined) {
        delete l.upCur;
        delete l.upAt;
      } else {
        l.upCur = next.upCur;
        l.upAt = next.upAt;
      }
      delete next.up;
      delete next.upCur;
      delete next.upAt;
      await this.ctx.storage.put(STORE_KEY, l);
    }
    ws.serializeAttachment(fitted(next));
    this.broadcastMembers();
  }

  /** Host (v3): its upcoming list changed. Kept in the attachment when it fits, else stored. */
  private async upcoming(ws: WebSocket, tag: Tag, m: any) {
    const raw: any[] = (Array.isArray(m.list) ? m.list : []).slice(0, MAX_UPCOMING);
    const list = raw
      .map((r: any) => {
        const x = cleanTrack(r);
        return x && { ...x, title: x.title?.slice(0, 100), artist: x.artist?.slice(0, 100), ...cleanSender(r) };
      })
      .filter((x: any): x is NonNullable<typeof x> => !!x);
    // v4 window: the current index (kept only when every item was valid, so it still points at
    // the same track) and the host queue index of the first item
    const c = num(m.cur);
    const a = num(m.at);
    const upCur = c !== null && Number.isInteger(c) && c >= 0 && c < list.length && list.length === raw.length ? c : undefined;
    const upAt = upCur !== undefined && a !== null && Number.isInteger(a) && a >= 0 ? a : upCur !== undefined ? 0 : undefined;
    const l = await this.load();
    const prev = tag.up ? upMsg(tag.up, tag.upCur, tag.upAt) : upMsg(l.up ?? [], l.upCur, l.upAt);
    const next = upMsg(list, upCur, upAt);
    if (JSON.stringify(prev) === JSON.stringify(next)) return;
    const withUp: Tag = { ...tag, up: list, upCur, upAt };
    if (upCur === undefined) {
      delete withUp.upCur;
      delete withUp.upAt;
    }
    if (JSON.stringify(withUp).length <= ATTACH_MAX) {
      ws.serializeAttachment(withUp);
      if (l.up) {
        delete l.up;
        delete l.upCur;
        delete l.upAt;
        await this.ctx.storage.put(STORE_KEY, l);
      }
    } else {
      delete tag.up;
      delete tag.upCur;
      delete tag.upAt;
      ws.serializeAttachment(tag);
      l.up = list;
      if (upCur === undefined) {
        delete l.upCur;
        delete l.upAt;
      } else {
        l.upCur = upCur;
        l.upAt = upAt;
      }
      await this.ctx.storage.put(STORE_KEY, l);
    }
    this.broadcast(next, ws);
  }

  async webSocketMessage(ws: WebSocket, data: string | ArrayBuffer) {
    const size = typeof data === "string" ? data.length : data.byteLength;
    const tag = this.tag(ws);
    if (!tag) return;
    if (size > (tag.host ? MAX_HOST_MSG : MAX_MSG)) return ws.close(1009, "message too big");
    let m: any;
    try {
      m = JSON.parse(typeof data === "string" ? data : new TextDecoder().decode(data));
    } catch {
      return;
    }
    // only `upcoming` may use the host's larger limit
    if (size > MAX_MSG && m?.t !== "upcoming") return ws.close(1009, "message too big");
    switch (m?.t) {
      case "upcoming":
        if (!tag.host) return;
        await this.upcoming(ws, tag, m);
        break;
      case "likes":
        // v5: any member, its own likes among the room's songs (and its photo)
        await this.likes(ws, tag, m);
        break;
      case "role": {
        // v3: the host grants or revokes the temporary DJ role (never persisted)
        if (!tag.host || typeof m.dj !== "boolean") return;
        const w = this.ctx.getWebSockets().find((x) => this.tag(x)?.id === m.id);
        const t = w && this.tag(w);
        if (!w || !t || t.host || !!t.dj === m.dj) return;
        if (m.dj) t.dj = true;
        else delete t.dj;
        w.serializeAttachment(t);
        this.broadcastMembers();
        break;
      }
      case "ctl": {
        // v3: a DJ asks the host to act; the host's service validates and executes it
        if (tag.host) return;
        if (!tag.dj) return ws.send(JSON.stringify({ t: "refused", what: "ctl", why: "not dj" }));
        if (!CTL_OPS.includes(m.op)) return;
        const out: any = { t: "ctl", op: m.op, from: tag.name, by: tag.id };
        if (m.op === "add") {
          const tr = cleanTrack(m);
          if (!tr) return;
          Object.assign(out, tr);
          // "play next" on the host's own queue (an older host adds it at the end)
          if (m.next === true) out.next = true;
        } else if (m.op === "queue_op") {
          if (!["remove", "move", "clear"].includes(m.qop)) return;
          out.qop = m.qop;
          if (typeof m.id === "string") out.id = m.id.slice(0, 16);
          const to = num(m.to);
          if (to !== null) out.to = to;
        } else if (m.op === "seek") {
          // v6: go to `pos` seconds of the host's track
          const pos = num(m.pos);
          if (pos === null || pos < 0) return;
          out.pos = Math.min(pos, 86400);
        } else if (m.op === "jump") {
          // v4: play that track of the host's queue (or that room queue entry) now
          if (!validVid(m.vid)) return;
          out.vid = m.vid;
          if (m.id !== undefined) {
            if (!validId(m.id)) return;
            out.id = m.id;
          }
        }
        this.host()?.send(JSON.stringify(out));
        break;
      }
      case "state": {
        if (!tag.host) return; // only the host drives playback
        const st = cleanState(m);
        if (!st) return;
        st.rt = Date.now();
        tag.state = st;
        ws.serializeAttachment(fitted(tag)); // no storage write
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
        ws.serializeAttachment(fitted(tag)); // no storage write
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
    if (tag?.replaced) return;
    if (tag?.host && tag.key && !this.host(ws)) {
      // a host with a key may come back: the room waits HOST_GRACE_MS for it
      await this.ctx.storage.put(AWAY_KEY, Date.now());
      this.broadcast({ t: "host_away" }, ws);
      await this.ctx.storage.setAlarm(Date.now() + HOST_GRACE_MS);
      this.broadcastMembers(ws);
      return;
    }
    if (tag?.host) await this.endRoom(ws);
    else this.broadcastMembers(ws);
  }

  /** No host, no room: guests are told and disconnected, the stored room is dropped. */
  private async endRoom(ws?: WebSocket) {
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
    await this.ctx.storage.delete([STORE_KEY, AWAY_KEY, HOSTKEY_KEY]);
  }

  async webSocketError(ws: WebSocket) {
    await this.webSocketClose(ws);
  }

  /** Every ALARM_MS while a host is in: drops a host whose heartbeats stopped (dead connection). */
  async alarm() {
    const host = this.host();
    if (!host) {
      const away = await this.ctx.storage.get<number>(AWAY_KEY);
      if (away === undefined) return;
      if (Date.now() - away >= HOST_GRACE_MS) await this.endRoom();
      else await this.ctx.storage.setAlarm(away + HOST_GRACE_MS);
      return;
    }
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
    if (url.pathname === "/room" && req.method === "POST") {
      if (!(await allowed(env.LIMIT_ROOMS, req))) return tooMany();
      return Response.json({ code: newCode() });
    }
    const m = url.pathname.match(/^\/room\/([A-Z0-9]+)$/);
    if (m) {
      if (!validCode(m[1])) return new Response("bad room code", { status: 400 });
      if (!(await allowed(env.LIMIT_JOIN, req))) return tooMany();
      return env.ROOMS.getByName(m[1]).fetch(req);
    }
    return new Response("not found", { status: 404 });
  },
};
