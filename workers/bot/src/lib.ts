// Pure helpers (no Worker bindings, no imports) so Node can unit-test them directly.

const enc = new TextEncoder();
const dec = new TextDecoder();

export function b64urlEncode(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function b64urlDecode(s: string): Uint8Array | null {
  if (!/^[A-Za-z0-9_-]*$/.test(s)) return null;
  try {
    const bin = atob(s.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((s.length + 3) % 4));
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  } catch {
    return null;
  }
}

export function hexToBytes(hex: string): Uint8Array {
  const out = new Uint8Array(hex.length >> 1);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
}

export async function sha256hex(s: string): Promise<string> {
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", enc.encode(s)));
  return [...d].map((b) => b.toString(16).padStart(2, "0")).join("");
}

async function hmac(key: string, data: string): Promise<Uint8Array> {
  const k = await crypto.subtle.importKey("raw", enc.encode(key), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return new Uint8Array(await crypto.subtle.sign("HMAC", k, enc.encode(data)));
}

function sameBytes(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let d = 0;
  for (let i = 0; i < a.length; i++) d |= a[i] ^ b[i];
  return d === 0;
}

export interface TokenPayload {
  u: number;
  v: number;
  iat: number;
}

export async function signToken(key: string, p: TokenPayload): Promise<string> {
  const body = b64urlEncode(enc.encode(JSON.stringify({ u: p.u, v: p.v, iat: p.iat })));
  return body + "." + b64urlEncode(await hmac(key, body));
}

/** Checks shape and signature only; the caller must compare `v` with users.ver. */
export async function verifyToken(key: string, token: string): Promise<TokenPayload | null> {
  if (typeof token !== "string" || token.length > 300) return null;
  const parts = token.split(".");
  if (parts.length !== 2) return null;
  const sig = b64urlDecode(parts[1]);
  if (!sig || !sameBytes(sig, await hmac(key, parts[0]))) return null;
  const raw = b64urlDecode(parts[0]);
  if (!raw) return null;
  try {
    const p = JSON.parse(dec.decode(raw));
    if (!Number.isSafeInteger(p.u) || !Number.isSafeInteger(p.v) || !Number.isSafeInteger(p.iat)) return null;
    return { u: p.u, v: p.v, iat: p.iat };
  } catch {
    return null;
  }
}

/** One listen inside a day row: track id (24 bits) + minute of day (0..1439). */
export interface Packed {
  track: number;
  minute: number;
}

export function pack(items: Packed[]): Uint8Array {
  const out = new Uint8Array(items.length * 5);
  items.forEach((it, i) => {
    const o = i * 5;
    out[o] = (it.track >>> 16) & 255;
    out[o + 1] = (it.track >>> 8) & 255;
    out[o + 2] = it.track & 255;
    out[o + 3] = (it.minute >>> 8) & 255;
    out[o + 4] = it.minute & 255;
  });
  return out;
}

export function unpack(data: Uint8Array): Packed[] {
  const out: Packed[] = [];
  for (let o = 0; o + 5 <= data.length; o += 5) {
    out.push({ track: (data[o] << 16) | (data[o + 1] << 8) | data[o + 2], minute: (data[o + 3] << 8) | data[o + 4] });
  }
  return out;
}

/** D1 returns BLOBs as number[] (or ArrayBuffer); normalize. */
export function toBytes(v: unknown): Uint8Array {
  if (v instanceof Uint8Array) return v;
  if (v instanceof ArrayBuffer) return new Uint8Array(v);
  if (Array.isArray(v)) return Uint8Array.from(v as number[]);
  if (typeof v === "string") return Uint8Array.from(v, (c) => c.charCodeAt(0) & 255);
  return new Uint8Array(0);
}

// No 0/O/1/I/L to avoid misreads.
const ALPHABET = "23456789ABCDEFGHJKMNPQRSTUVWXYZ";

export function randomCode(n: number): string {
  const r = crypto.getRandomValues(new Uint8Array(n));
  let s = "";
  for (const b of r) s += ALPHABET[b % ALPHABET.length];
  return s;
}

/** Link code: 6 chars, shown as K7P-29Q. Stored without the dash. */
export function newLinkCode(): string {
  return randomCode(6);
}

export function formatLinkCode(c: string): string {
  return c.slice(0, 3) + "-" + c.slice(3);
}

/** Uppercase, drop separators, map the excluded look-alikes. */
export function normalizeCode(c: unknown): string {
  if (typeof c !== "string") return "";
  return c.toUpperCase().replace(/[^A-Z0-9]/g, "").replace(/O/g, "0").replace(/[IL]/g, "1");
}

export function newRecoveryCode(): string {
  const s = randomCode(12);
  return `${s.slice(0, 4)}-${s.slice(4, 8)}-${s.slice(8)}`;
}

export const DAY = 86400;
export const dayOf = (unix: number): number => Math.floor(unix / DAY);
export const minuteOf = (unix: number): number => Math.floor((unix - dayOf(unix) * DAY) / 60);

// ---------------------------------------------------------------- profile edit sessions
// Signed over "ed." + body, so a sync token never verifies as a session and vice versa.

export interface SessionPayload {
  u: number;
  v: number;
  k: "ed";
  exp: number;
  /** Issue time of the first session in the chain; sliding refresh stops at iat0 + SESSION_MAX. */
  iat0: number;
}

export const SESSION_TTL = 2 * 3600;
export const SESSION_MAX = 12 * 3600;

export async function signSession(key: string, p: Omit<SessionPayload, "k">): Promise<string> {
  const body = b64urlEncode(enc.encode(JSON.stringify({ u: p.u, v: p.v, k: "ed", exp: p.exp, iat0: p.iat0 })));
  return body + "." + b64urlEncode(await hmac(key, "ed." + body));
}

/** Checks shape, signature and expiry; the caller must compare `v` with users.ver. */
export async function verifySession(key: string, token: string, nowS: number): Promise<SessionPayload | null> {
  if (typeof token !== "string" || token.length > 300) return null;
  const parts = token.split(".");
  if (parts.length !== 2) return null;
  const sig = b64urlDecode(parts[1]);
  if (!sig || !sameBytes(sig, await hmac(key, "ed." + parts[0]))) return null;
  const raw = b64urlDecode(parts[0]);
  if (!raw) return null;
  try {
    const p = JSON.parse(dec.decode(raw));
    if (p.k !== "ed" || ![p.u, p.v, p.exp, p.iat0].every(Number.isSafeInteger)) return null;
    if (p.exp <= nowS || p.exp > p.iat0 + SESSION_MAX) return null;
    return { u: p.u, v: p.v, k: "ed", exp: p.exp, iat0: p.iat0 };
  } catch {
    return null;
  }
}

/** Next sliding expiry: now + TTL, capped at iat0 + MAX. */
export const slideExp = (iat0: number, nowS: number): number => Math.min(nowS + SESSION_TTL, iat0 + SESSION_MAX);

/** One-time /edit link code: 24 random bytes (192 bits), 32 URL-safe chars. */
export function newEditCode(): string {
  return b64urlEncode(crypto.getRandomValues(new Uint8Array(24)));
}

export const EDIT_CODE_RE = /^[A-Za-z0-9_-]{32}$/;

// ---------------------------------------------------------------- song metadata (GET /meta, profile `extra`)

/** Strict YouTube video id. */
export const VID_RE = /^[A-Za-z0-9_-]{11}$/;
/** A song from the user's own files: "~" and 16 hex digits of a hash of its tags (artist, title), made
 *  by the app (discord_sync::local_key). Never a path; no YouTube link or thumbnail exists for it. */
export const LOCAL_RE = /^~[0-9a-f]{16}$/;
export const isLocal = (v?: string) => typeof v === "string" && LOCAL_RE.test(v);
export const META_TTL = 7 * DAY;

/** oEmbed endpoint for a validated id (only ever youtube.com unless a test overrides the base). */
export const oembedUrl = (v: string, base = "https://www.youtube.com/oembed") =>
  `${base}?url=${encodeURIComponent(`https://www.youtube.com/watch?v=${v}`)}&format=json`;

/** {title, artist} from an oEmbed body; artist is author_name without the auto-channel " - Topic" suffix. */
export function parseOembed(o: unknown): { title: string; artist: string } | null {
  if (!o || typeof o !== "object") return null;
  const r = o as Record<string, unknown>;
  const title = typeof r.title === "string" ? r.title.trim().slice(0, 200) : "";
  const artist = typeof r.author_name === "string" ? r.author_name.trim().replace(/\s+-\s+Topic$/, "").slice(0, 200) : "";
  return title ? { title, artist } : null;
}

/** Song ids referenced by saved settings (mixtape, pinned, spotlight, mixtape cover), deduped, valid ids only. */
export function settingsVids(s: Record<string, unknown>): string[] {
  const out = new Set<string>();
  const add = (v: unknown) => { if (typeof v === "string" && VID_RE.test(v)) out.add(v); };
  if (Array.isArray(s.mix)) s.mix.slice(0, 20).forEach(add);
  add(s.pinned); add(s.spot); add(s.mixImg);
  return [...out];
}

// ---------------------------------------------------------------- time zones and month rollups
// The app sends its IANA time zone with each sync; the favorite hour is counted in it. The offset
// is taken once per (zone, day) at noon, so DST changes land on the right day without a formatter
// call per listen (the Worker has 10 ms of CPU).

const tzFmt = new Map<string, Intl.DateTimeFormat>();
function fmtOf(tz: string): Intl.DateTimeFormat | null {
  let f = tzFmt.get(tz);
  if (!f) {
    try {
      f = new Intl.DateTimeFormat("en-US", { timeZone: tz, hourCycle: "h23", year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric" });
    } catch {
      return null;
    }
    if (tzFmt.size > 64) tzFmt.clear();
    tzFmt.set(tz, f);
  }
  return f;
}

/** A time zone name the runtime knows (e.g. "America/Sao_Paulo"); anything else is rejected. */
export const validTz = (tz: unknown): tz is string =>
  typeof tz === "string" && tz.length > 0 && tz.length <= 64 && /^[A-Za-z0-9_+\-/]+$/.test(tz) && fmtOf(tz) !== null;

/** Minutes east of UTC for `tz` at `unix`. 0 for an unknown zone. */
export function tzOffsetMin(tz: string, unix: number): number {
  const f = fmtOf(tz);
  if (!f) return 0;
  const p: Record<string, number> = {};
  for (const x of f.formatToParts(new Date(unix * 1000))) if (x.type !== "literal") p[x.type] = Number(x.value);
  const local = Date.UTC(p.year, p.month - 1, p.day, p.hour % 24, p.minute) / 1000;
  return Math.round((local - Math.floor(unix / 60) * 60) / 60);
}

/** One month (or any span) of listening, summed. Stored as JSON in months.top. */
export interface Agg {
  /** seconds listened */ s: number;
  /** plays */ n: number;
  /** plays per track id */ p: Record<string, number>;
  /** seconds per artist */ a: Record<string, number>;
  /** plays per local hour */ h: number[];
  /** minutes per day number of the owner's calendar */ dm: Record<string, number>;
  /** rollup format; older ones are rebuilt */ v?: number;
}

export const AGG_V = 2;

/** Day number of the owner's calendar for a moment (UTC day shifted by the zone offset). */
export function localDayOf(unix: number, tz: string): number {
  return Math.floor((unix + (tz === "UTC" ? 0 : tzOffsetMin(tz, unix)) * 60) / DAY);
}

export const emptyAgg = (): Agg => ({ s: 0, n: 0, p: {}, a: {}, h: Array(24).fill(0), dm: {}, v: AGG_V });

export type TrackInfo = { dur: number | null; artist: string | null };

/** Sums listens ({track, day, minute of the UTC day}) with the owner's time zone for hours. */
export function aggregate(ev: { track: number; day: number; minute: number }[], info: (id: number) => TrackInfo | undefined, tz: string): Agg {
  const g = emptyAgg();
  const off = new Map<number, number>();
  for (const e of ev) {
    const x = info(e.track), dur = x?.dur ?? 180;
    g.s += dur; g.n++;
    g.p[e.track] = (g.p[e.track] ?? 0) + 1;
    if (x?.artist) g.a[x.artist] = (g.a[x.artist] ?? 0) + dur;
    let o = off.get(e.day);
    if (o === undefined) { o = tz === "UTC" ? 0 : tzOffsetMin(tz, e.day * DAY + 43200); off.set(e.day, o); }
    g.h[Math.floor((((e.minute + o) % 1440) + 1440) % 1440 / 60)]++;
    const ld = Math.floor((e.day * 1440 + e.minute + o) / 1440);
    g.dm[ld] = (g.dm[ld] ?? 0) + Math.round(dur / 60);
  }
  return g;
}

export function mergeAgg(list: Agg[]): Agg {
  const g = emptyAgg();
  for (const x of list) {
    g.s += x.s; g.n += x.n;
    for (const k in x.p) g.p[k] = (g.p[k] ?? 0) + x.p[k];
    for (const k in x.a) g.a[k] = (g.a[k] ?? 0) + x.a[k];
    x.h.forEach((v, i) => (g.h[i] += v));
    for (const k in x.dm) g.dm[k] = (g.dm[k] ?? 0) + x.dm[k];
  }
  return g;
}

const isNumMap = (v: unknown) => !!v && typeof v === "object" && !Array.isArray(v) && Object.values(v as object).every((x) => typeof x === "number");

/** A stored rollup, or null when it is missing or malformed (then it is rebuilt). */
export function parseAgg(s: string | null): Agg | null {
  if (!s) return null;
  try {
    const v = JSON.parse(s);
    if (v?.v !== AGG_V || typeof v?.s !== "number" || typeof v?.n !== "number" || !isNumMap(v.p) || !isNumMap(v.a) || !isNumMap(v.dm)
      || !Array.isArray(v.h) || v.h.length !== 24 || !v.h.every((x: unknown) => typeof x === "number")) return null;
    return v as Agg;
  } catch {
    return null;
  }
}

/** Month key YYYYMM (UTC) of a day number. */
export function monthKeyOfDay(day: number): number {
  const d = new Date(day * DAY * 1000);
  return d.getUTCFullYear() * 100 + d.getUTCMonth() + 1;
}

/** Longest run of consecutive days among `days`. */
export function longestStreak(days: number[]): number {
  const s = [...new Set(days)].sort((a, b) => a - b);
  let best = 0, run = 0;
  s.forEach((x, i) => { run = i && x === s[i - 1] + 1 ? run + 1 : 1; best = Math.max(best, run); });
  return best;
}
