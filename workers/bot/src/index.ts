// YTune Discord bot: HTTP interactions endpoint + listen sync API for the app.
// The app only talks to this Worker; it never touches Discord itself.
import { CHOICE, CMD, DESC, cmd, langOf, loc, t, type Lang } from "./i18n";
import { ADDED_COLUMNS, SCHEMA } from "./schema";
import { blockedField } from "./moderation";
import {
  DAY, EDIT_CODE_RE, dayOf, formatLinkCode, hexToBytes, minuteOf, newEditCode, newLinkCode, newRecoveryCode, normalizeCode,
  META_TTL, VID_RE, LOCAL_RE, isLocal, aggregate, longestStreak, mergeAgg, monthKeyOfDay, oembedUrl, parseAgg, validTz, type Agg, pack, parseOembed, settingsVids, sha256hex, signSession, signToken, slideExp, toBytes, unpack, verifySession, verifyToken, type Packed, localDayOf,
} from "./lib";

export interface Env {
  DB: D1Database;
  DISCORD_APP_ID: string;
  DISCORD_PUBLIC_KEY: string;
  DISCORD_BOT_TOKEN?: string;
  ADMIN_KEY?: string;
  SYNC_KEY: string;
  /** Optional override of the profile page base (e.g. a local dev server while testing /edit). */
  PROFILE_URL?: string;
  LIMIT_SYNC?: RateLimit;
  LIMIT_API?: RateLimit;
  /** Test-only override of the oEmbed base (e2e cannot reach YouTube). */
  OEMBED_URL?: string;
}

const MAX_BODY = 8 * 1024;
const MAX_LISTENS = 50;
const DAILY_CAP = 1500;
const BACKOFF_S = 3600;
const LINK_TTL = 600;
const SLACK_S = 900;
const EDIT_TTL = 600;
const MAX_SETTINGS = 2048;
const PROFILE_URL = "https://netottt.github.io/YTune/profile/";
const SHARE_URL = "https://ytune-bot.foque222.workers.dev/p/";

const now = () => Math.floor(Date.now() / 1000);
const json = (data: unknown, status = 200) =>
  new Response(JSON.stringify(data), { status, headers: { "content-type": "application/json" } });
const err = (status: number, error: string) => json({ ok: false, error }, status);

/** Reads the body up to `max` bytes; null when larger. */
async function readLimited(req: Request, max: number): Promise<string | null> {
  const cl = Number(req.headers.get("content-length") ?? "0");
  if (cl > max) return null;
  const buf = await req.arrayBuffer();
  if (buf.byteLength > max) return null;
  return new TextDecoder().decode(buf);
}

function parseJson(s: string): any {
  try {
    return JSON.parse(s);
  } catch {
    return null;
  }
}

interface UserRow {
  id: number;
  discord_id: string;
  name: string | null;
  public: number;
  ver: number;
  last_seq: number;
  last_sync: number;
  day: number;
  day_count: number;
  tz?: string | null;
}

// ---------------------------------------------------------------- /sync

interface Listen {
  v: string;
  t: string;
  a: string;
  d: number;
  ts: number;
}

function cleanListen(x: any, t: number): Listen | null {
  if (!x || typeof x !== "object") return null;
  if (typeof x.v !== "string" || !(VID_RE.test(x.v) || LOCAL_RE.test(x.v))) return null;
  if (!Number.isFinite(x.ts) || x.ts < t - 3 * DAY || x.ts > t + 300) return null;
  const d = Number.isFinite(x.d) ? Math.max(0, Math.min(Math.floor(x.d), 6 * 3600)) : 0;
  const str = (s: unknown) => (typeof s === "string" ? s.slice(0, 200) : "");
  // a local song is only its tags: without a title and an artist there is nothing to show
  if (LOCAL_RE.test(x.v) && (!str(x.t).trim() || !str(x.a).trim())) return null;
  return { v: x.v, t: str(x.t), a: str(x.a), d, ts: Math.floor(x.ts) };
}

async function sync(req: Request, env: Env): Promise<Response> {
  // Cheap rejects before touching D1.
  const text = await readLimited(req, MAX_BODY);
  if (text === null) return err(413, "too_large");
  const auth = req.headers.get("authorization") ?? "";
  const tok = await verifyToken(env.SYNC_KEY, auth.startsWith("Bearer ") ? auth.slice(7) : "");
  if (!tok) return err(401, "bad_token");
  const body = parseJson(text);
  if (!body || !Number.isSafeInteger(body.seq) || body.seq < 1 || !Array.isArray(body.listens)) return err(400, "bad_body");
  if (body.listens.length > MAX_LISTENS) return err(413, "too_many");

  const user = await env.DB.prepare("SELECT * FROM users WHERE id = ?").bind(tok.u).first<UserRow>();
  if (!user || user.ver !== tok.v) return err(401, "revoked");
  if (body.seq <= user.last_seq) return json({ ok: true, dup: true, accepted: 0, backoff_s: BACKOFF_S });

  const t = now();
  const today = dayOf(t);
  let count = user.day === today ? user.day_count : 0;
  // Played time cannot exceed wall time since the last sync (plus slack).
  let budget = user.last_sync > 0 ? t - user.last_sync + SLACK_S : Infinity;
  const listens: Listen[] = [];
  for (const raw of body.listens) {
    const l = cleanListen(raw, t);
    if (!l || l.d > budget || count >= DAILY_CAP) continue;
    budget -= l.d;
    count++;
    listens.push(l);
  }
  listens.sort((a, b) => a.ts - b.ts);

  const db = env.DB;
  // the owner's time zone (favorite hour), kept when missing or unknown
  const tz = validTz(body.tz) ? body.tz : user.tz ?? null;
  const finish = db
    .prepare("UPDATE users SET last_seq = ?, last_sync = ?, day = ?, day_count = ?, tz = ? WHERE id = ? AND last_seq < ?")
    .bind(body.seq, t, today, count, tz, user.id, body.seq);
  if (listens.length === 0) {
    await finish.run();
    return json({ ok: true, accepted: 0, backoff_s: BACKOFF_S });
  }

  // Round trip 1: catalog upsert + id lookup.
  const uniq = new Map<string, Listen>();
  for (const l of listens) uniq.set(l.v, l);
  const vids = [...uniq.keys()];
  const ins = db.prepare("INSERT OR IGNORE INTO tracks (vid, title, artist, dur) VALUES (?, ?, ?, ?)");
  const stmts = vids.map((v) => {
    const l = uniq.get(v)!;
    return ins.bind(v, l.t || null, l.a || null, l.d || null);
  });
  stmts.push(db.prepare(`SELECT id, vid FROM tracks WHERE vid IN (${vids.map(() => "?").join(",")})`).bind(...vids));
  const res = await db.batch<{ id: number; vid: string }>(stmts);
  const ids = new Map<string, number>();
  for (const r of res[res.length - 1].results) ids.set(r.vid, r.id);

  // Round trip 2: append per day row (usually one) + user bookkeeping.
  const perDay = new Map<number, Packed[]>();
  for (const l of listens) {
    const id = ids.get(l.v);
    if (id === undefined || id > 0xffffff) continue;
    const d = dayOf(l.ts);
    if (!perDay.has(d)) perDay.set(d, []);
    perDay.get(d)!.push({ track: id, minute: minuteOf(l.ts) });
  }
  const up = db.prepare(
    "INSERT INTO days (user_id, day, data, n) VALUES (?, ?, ?, ?) " +
      "ON CONFLICT(user_id, day) DO UPDATE SET data = CAST(data || excluded.data AS BLOB), n = n + excluded.n",
  );
  const writes = [...perDay].map(([d, items]) => up.bind(user.id, d, pack(items), items.length));
  // A late batch for a closed month: drop its rollup, the next profile view rebuilds it.
  const curMonth = monthKeyOfDay(today);
  const stale = new Set([...perDay.keys()].map(monthKeyOfDay).filter((m) => m < curMonth));
  for (const m of stale) writes.push(db.prepare("DELETE FROM months WHERE user_id = ? AND month = ?").bind(user.id, m));
  writes.push(finish);
  await db.batch(writes);
  return json({ ok: true, accepted: listens.length, backoff_s: BACKOFF_S });
}

// ---------------------------------------------------------------- /link

async function link(req: Request, env: Env): Promise<Response> {
  const text = await readLimited(req, 2048);
  if (text === null) return err(413, "too_large");
  const body = parseJson(text);
  const code = normalizeCode(body?.code);
  if (code.length !== 6) return err(400, "bad_code");
  const db = env.DB;
  const t = now();

  const row = await db.prepare("DELETE FROM link_codes WHERE code = ? RETURNING discord_id, name, exp").bind(code)
    .first<{ discord_id: string; name: string | null; exp: number }>();
  if (!row) return err(404, "unknown_code");
  if (row.exp < t) return err(410, "expired_code");

  // Account transfer source: a still-valid old token, or the recovery code.
  let src: UserRow | null = null;
  if (typeof body.old_token === "string") {
    const tok = await verifyToken(env.SYNC_KEY, body.old_token);
    if (tok) {
      const u = await db.prepare("SELECT * FROM users WHERE id = ?").bind(tok.u).first<UserRow>();
      if (u && u.ver === tok.v) src = u;
    }
  }
  if (!src && typeof body.recovery === "string" && body.recovery.length <= 40) {
    const h = await sha256hex(normalizeCode(body.recovery));
    src = await db.prepare("SELECT * FROM users WHERE recovery_hash = ?").bind(h).first<UserRow>();
  }

  if (src && src.discord_id !== row.discord_id) {
    const other = await db.prepare("SELECT id, EXISTS(SELECT 1 FROM days WHERE user_id = users.id) AS hist FROM users WHERE discord_id = ?")
      .bind(row.discord_id).first<{ id: number; hist: number }>();
    if (other?.hist) return err(409, "target_has_history");
    const stmts = [];
    if (other) {
      stmts.push(db.prepare("DELETE FROM months WHERE user_id = ?").bind(other.id));
      stmts.push(db.prepare("DELETE FROM users WHERE id = ?").bind(other.id));
    }
    // ver bump: tokens bound to the old Discord account stop working.
    stmts.push(db.prepare("UPDATE users SET discord_id = ?, name = ?, ver = ver + 1 WHERE id = ? RETURNING ver").bind(row.discord_id, row.name, src.id));
    const res = await db.batch<{ ver: number }>(stmts);
    const ver = res[res.length - 1].results[0].ver;
    const token = await signToken(env.SYNC_KEY, { u: src.id, v: ver, iat: t });
    return json({ token, discord_id: row.discord_id, name: row.name, transferred: true });
  }

  const existing = await db.prepare("SELECT id, ver FROM users WHERE discord_id = ?").bind(row.discord_id)
    .first<{ id: number; ver: number }>();
  if (existing) {
    if (row.name) await db.prepare("UPDATE users SET name = ? WHERE id = ?").bind(row.name, existing.id).run();
    const token = await signToken(env.SYNC_KEY, { u: existing.id, v: existing.ver, iat: t });
    return json({ token, discord_id: row.discord_id, name: row.name });
  }
  const recovery = newRecoveryCode();
  const created = await db
    .prepare("INSERT INTO users (discord_id, name, recovery_hash, created) VALUES (?, ?, ?, ?) RETURNING id, ver")
    .bind(row.discord_id, row.name, await sha256hex(normalizeCode(recovery)), t)
    .first<{ id: number; ver: number }>();
  if (!created) return err(500, "db");
  const token = await signToken(env.SYNC_KEY, { u: created.id, v: created.ver, iat: t });
  return json({ token, recovery_code: recovery, discord_id: row.discord_id, name: row.name });
}

// ---------------------------------------------------------------- POST /recovery (app Settings)
// A new recovery code for the account behind the sync token; the old code stops working.

async function recoveryNew(req: Request, env: Env): Promise<Response> {
  const auth = req.headers.get("authorization") ?? "";
  const tok = await verifyToken(env.SYNC_KEY, auth.startsWith("Bearer ") ? auth.slice(7) : "");
  if (!tok) return err(401, "bad_token");
  const code = newRecoveryCode();
  const r = await env.DB.prepare("UPDATE users SET recovery_hash = ? WHERE id = ? AND ver = ?")
    .bind(await sha256hex(normalizeCode(code)), tok.u, tok.v).run();
  if (!r.meta.changes) return err(401, "revoked");
  return json({ ok: true, recovery_code: code });
}

// ---------------------------------------------------------------- Discord

async function verifyDiscord(req: Request, env: Env, body: string): Promise<boolean> {
  const sig = req.headers.get("x-signature-ed25519");
  const ts = req.headers.get("x-signature-timestamp");
  if (!sig || !ts || !/^[0-9a-f]{128}$/i.test(sig)) return false;
  try {
    const key = await crypto.subtle.importKey("raw", hexToBytes(env.DISCORD_PUBLIC_KEY), { name: "Ed25519" }, false, ["verify"]);
    return await crypto.subtle.verify("Ed25519", key, hexToBytes(sig), new TextEncoder().encode(ts + body));
  } catch {
    return false;
  }
}

const EPHEMERAL = 64;
const reply = (content: string, ephemeral = true, embeds?: unknown[]) =>
  json({ type: 4, data: { content, embeds, flags: ephemeral ? EPHEMERAL : 0, allowed_mentions: { parse: [] } } });

// Shorten long titles so each listen stays on one or two lines in the embed.
// Display-width aware: CJK/fullwidth characters take about two Latin columns in Discord.
const wide = (c: string) => { const p = c.codePointAt(0) ?? 0; return p >= 0x2e80 && p <= 0xffdc ? 2 : 1; };
const clip = (s: string, n: number) => {
  let w = 0, out = "";
  for (const c of s) {
    w += wide(c);
    if (w > n) return out.trimEnd() + "…";
    out += c;
  }
  return out;
};

function opt(data: any, name: string): any {
  return (data?.options ?? []).find((o: any) => o.name === name)?.value;
}

const FOOTER_ICON = "https://netottt.github.io/YTune/art/ytune-sing-256.png";
const ytm = (vid?: string) => `https://music.youtube.com/watch?v=${vid ?? ""}`;
const fmtMin = (sec: number) => (sec >= 3600 ? `${Math.floor(sec / 3600)} h ${Math.round((sec % 3600) / 60)} min` : `${Math.round(sec / 60)} min`);

function avatarOf(u: any, id: string): string {
  if (u?.avatar) return `https://cdn.discordapp.com/avatars/${id}/${u.avatar}.png?size=64`;
  return `https://cdn.discordapp.com/embed/avatars/${Number((BigInt(id) >> 22n) % 6n)}.png`;
}

type TrackRow = { id: number; vid: string; title: string | null; artist: string | null; dur: number | null };

async function tracksById(db: D1Database, ids: number[]): Promise<Map<number, TrackRow>> {
  const out = new Map<number, TrackRow>();
  const q: D1PreparedStatement[] = [];
  for (let i = 0; i < ids.length; i += 90) {
    const part = ids.slice(i, i + 90);
    q.push(db.prepare(`SELECT id, vid, title, artist, dur FROM tracks WHERE id IN (${part.map(() => "?").join(",")})`).bind(...part));
  }
  if (q.length) for (const r of await db.batch<TrackRow>(q)) for (const x of r.results) out.set(x.id, x);
  return out;
}

async function recent(env: Env, L: Lang, caller: string, it: any): Promise<Response> {
  const data = it.data;
  const target = String(opt(data, "user") ?? caller);
  const self = target === caller;
  const hidden = opt(data, "hide") === true;
  const db = env.DB;
  const u = await db.prepare("SELECT id, name, public FROM users WHERE discord_id = ?").bind(target)
    .first<{ id: number; name: string | null; public: number }>();
  if (!u) return reply(self ? t(L, "notLinked", cmd(L, "link")) : t(L, "otherNotLinked"));
  if (!self && !u.public) return reply(t(L, "private"));
  const today = dayOf(now());
  const rows = await db.prepare("SELECT day, data FROM days WHERE user_id = ? AND day IN (?, ?) ORDER BY day")
    .bind(u.id, today - 1, today).all<{ day: number; data: unknown }>();
  const all: { track: number; ts: number; day: number }[] = [];
  for (const r of rows.results) for (const p of unpack(toBytes(r.data))) all.push({ track: p.track, ts: r.day * DAY + p.minute * 60, day: r.day });
  const last = all.slice(-6).reverse();
  if (last.length === 0) return reply(t(L, self ? "noneSelf" : "noneOther"), true);
  const todays = all.filter((l) => l.day === today);
  const byId = await tracksById(db, [...new Set([...last, ...todays].map((l) => l.track))]);

  // Today's numbers come from the same day row: no extra reads beyond the track lookup.
  let secs = 0;
  const perArtist = new Map<string, number>();
  for (const l of todays) {
    const x = byId.get(l.track);
    secs += x?.dur ?? 0;
    if (x?.artist) perArtist.set(x.artist, (perArtist.get(x.artist) ?? 0) + 1);
  }
  const topArtist = [...perArtist.entries()].sort((a, b) => b[1] - a[1])[0]?.[0];

  const head = byId.get(last[0].track);
  const before = last.slice(1).map((l) => {
    const x = byId.get(l.track);
    // Title on its own line (fits the embed width next to the time), artist as small grey subtext.
    const title = clip((x?.title || x?.vid || "?").replace(/[\[\]]/g, ""), 30);
    const artist = x?.artist ? `
-# ${clip(x.artist, 40)}` : "";
    return isLocal(x?.vid) ? `<t:${l.ts}:t> **${title}**${artist}` : `<t:${l.ts}:t> **[${title}](${ytm(x?.vid)})**${artist}`;
  });
  const res = data?.resolved?.users?.[target];
  const who = res ?? (self ? (it.member?.user ?? it.user) : null);
  const name = String(who?.global_name ?? who?.username ?? u.name ?? "?");
  const embed: any = {
    author: { name: t(L, "listeningOn", name), icon_url: avatarOf(who, target) },
    title: "▶ " + clip((head?.title || head?.vid || "?"), 60),
    url: isLocal(head?.vid) ? undefined : ytm(head?.vid),
    description: (head?.artist ? clip(head.artist, 60) : "") + (before.length ? `\n\n**${t(L, "before")}**\n` + before.join("\n") : ""),
    color: 0xe8b86b,
    image: head && !isLocal(head.vid) ? { url: `https://i.ytimg.com/vi/${head.vid}/mqdefault.jpg` } : undefined,
    fields: todays.length ? [
      { name: t(L, "today"), value: fmtMin(secs), inline: true },
      { name: t(L, "plays"), value: String(todays.length), inline: true },
      ...(topArtist ? [{ name: t(L, "topArtist"), value: clip(topArtist, 40), inline: true }] : []),
    ] : undefined,
    footer: { text: "YTune · /" + cmd(L, "recent"), icon_url: FOOTER_ICON },
    timestamp: new Date(last[0].ts * 1000).toISOString(),
  };
  return reply("", hidden, [embed]);
}

// ---------------------------------------------------------------- public profile (web page)
// Built from this month's day rows plus one `months` rollup row per closed month of the year.

type ProfileUser = { id: number; discord_id: string; name: string | null; public: number; created: number; ver: number; settings: string | null; avatar: string | null; tz: string | null };
const PROFILE_COLS = "id, discord_id, name, public, created, ver, settings, avatar, tz";
/* Discord CDN avatar from the stored hash (animated hashes start with a_). */
const avatarUrl = (id: string, h: string | null) => h && /^(a_)?[0-9a-f]{32}$/.test(h) ? `https://cdn.discordapp.com/avatars/${id}/${h}.${h.startsWith("a_") ? "gif" : "png"}?size=256` : null;
const profileKey = (id: string) => new Request(`https://ytune-bot/profile/${id}`);
const cacheOf = () => (caches as any).default as Cache;

const isPlainObject = (v: unknown): v is Record<string, unknown> =>
  !!v && typeof v === "object" && !Array.isArray(v) && Object.getPrototypeOf(v) === Object.prototype;

function storedSettings(s: string | null): Record<string, unknown> {
  if (!s) return {};
  const v = parseJson(s);
  return isPlainObject(v) ? v : {};
}

async function buildProfile(db: D1Database, u: ProfileUser, isOwner: boolean): Promise<Record<string, unknown>> {
  const id = u.discord_id;
  const tz = validTz(u.tz) ? u.tz : "UTC";
  const t0 = now(), d = new Date(localDayOf(t0, tz) * DAY * 1000), Y = d.getUTCFullYear(), M = d.getUTCMonth();
  const mk = (m: number) => Y * 100 + m + 1;
  const mStart = (m: number) => dayOf(Date.UTC(Y, m, 1) / 1000);
  const y0 = mStart(0), cur0 = mStart(M);
  // Day rows of this month (plus the last week, for the recent list early in a month) and the
  // rollups of this year's closed months: at most ~38 + 11 rows per uncached view.
  const from = Math.min(cur0, dayOf(t0) - 6) - 1;
  const [dayRes, monRes] = await db.batch<any>([
    db.prepare("SELECT day, data FROM days WHERE user_id = ? AND day >= ? ORDER BY day").bind(u.id, from),
    db.prepare("SELECT month, top FROM months WHERE user_id = ? AND month >= ? AND month < ?").bind(u.id, mk(0), mk(M)),
  ]);
  type Ev = { track: number; ts: number; day: number; minute: number; ld: number };
  const toEv = (rows: { day: number; data: unknown }[]) => {
    const out: Ev[] = [];
    for (const r of rows) for (const p of unpack(toBytes(r.data))) { const ts = r.day * DAY + p.minute * 60; out.push({ track: p.track, ts, day: r.day, minute: p.minute, ld: localDayOf(ts, tz) }); }
    return out;
  };
  const ev = toEv(dayRes.results);
  const stored = new Map<number, Agg>();
  for (const r of monRes.results as { month: number; top: string | null }[]) {
    const g = parseAgg(r.top);
    if (g) stored.set(r.month, g);
  }
  // Closed months with no rollup yet: built once from their day rows and saved.
  const missing = Array.from({ length: M }, (_, m) => m).filter((m) => !stored.has(mk(m)));
  let old: Ev[] = [];
  if (missing.length) {
    const lo = mStart(missing[0]), hi = mStart(missing[missing.length - 1] + 1);
    old = toEv((await db.prepare("SELECT day, data FROM days WHERE user_id = ? AND day >= ? AND day <= ? ORDER BY day").bind(u.id, lo - 1, hi)
      .all<{ day: number; data: unknown }>()).results);
  }
  const byId = await tracksById(db, [...new Set([...ev, ...old].map((e) => e.track))]);
  const info = (k: number) => byId.get(k);
  if (missing.length) {
    const put = db.prepare("INSERT OR REPLACE INTO months (user_id, month, minutes, plays, top) VALUES (?, ?, ?, ?, ?)");
    const writes = missing.map((m) => {
      const g = aggregate(old.filter((e) => e.ld >= mStart(m) && e.ld < mStart(m + 1)), info, tz);
      stored.set(mk(m), g);
      return put.bind(u.id, mk(m), Math.round(g.s / 60), g.n, JSON.stringify(g));
    });
    await db.batch(writes);
  }
  const cur = aggregate(ev.filter((e) => e.ld >= cur0), info, tz);
  const yearAgg = mergeAgg([...stored.values(), cur]);
  // Top tracks of closed months may not be among the ids loaded above.
  const topIds = (g: Agg) => Object.entries(g.p).sort((a, b) => b[1] - a[1]).slice(0, 10).map(([k, n]) => [Number(k), n] as const);
  const yTop = topIds(yearAgg), cTop = topIds(cur);
  const need = [...yTop, ...cTop].map(([k]) => k).filter((k) => !byId.has(k));
  if (need.length) for (const [k, v] of await tracksById(db, [...new Set(need)])) byId.set(k, v);
  const summary = (g: Agg, top: (readonly [number, number])[]) => ({
    minutes: Math.round(g.s / 60), plays: g.n, artists: Object.keys(g.a).length,
    streak: longestStreak(Object.keys(g.dm).map(Number)),
    favHour: g.h.indexOf(Math.max(...g.h)), newTracks: Object.keys(g.p).length,
    top: top.map(([k, n]) => ({ v: byId.get(k)?.vid ?? "", title: byId.get(k)?.title ?? "", artist: byId.get(k)?.artist ?? "", plays: n })),
    topArtists: Object.entries(g.a).sort((a, b) => b[1] - a[1]).slice(0, 5).map(([name, s]) => ({ name, minutes: Math.round(s / 60) })),
  });
  const minutesByDay = Array(366).fill(0), minutesByMonth = Array(12).fill(0);
  for (const [k, v] of Object.entries(yearAgg.dm)) {
    const day = Number(k);
    if (day < y0 || day - y0 >= 366) continue;
    minutesByDay[day - y0] += v;
    minutesByMonth[new Date(day * DAY * 1000).getUTCMonth()] += v;
  }
  const year = summary(yearAgg, yTop);
  const top1 = year.top[0]?.v ?? "";
  const recentL = ev.slice(-42).reverse().map((e) => { const x = byId.get(e.track); return { v: x?.vid ?? "", title: x?.title ?? "", artist: x?.artist ?? "", ts: e.ts }; });
  const saved = storedSettings(u.settings);
  // Songs the settings point at (mixtape, pinned, spotlight, cover) that are not in the lists above: one lookup by vid.
  const known = new Set([...recentL, ...year.top].map((x) => x.v));
  const want = settingsVids(saved).filter((v) => !known.has(v));
  const extra = want.length
    ? (await db.prepare(`SELECT vid, title, artist FROM tracks WHERE vid IN (${want.map(() => "?").join(",")}) AND title IS NOT NULL`).bind(...want)
      .all<{ vid: string; title: string; artist: string | null }>()).results.map((x) => ({ v: x.vid, title: x.title, artist: x.artist ?? "" }))
    : [];
  return {
    discordId: id, name: u.name ?? "", avatarUrl: avatarUrl(id, u.avatar),
    since: new Date(u.created * 1000).toISOString().slice(0, 7), isOwner, public: !!u.public,
    // Saved customization (PUT /profile) over the defaults.
    settings: { accent: "#e8b86b", style: "paper", banner: "waves", frame: "tape", bio: "", pinned: top1,
      defaultView: "card", hidden: [], order: [], stickers: [], mixName: "", mix: [], ...saved },
    month: { key: `${Y}-${String(M + 1).padStart(2, "0")}`, ...summary(cur, cTop) },
    year: { ...year, minutesByMonth, minutesByDay: !isOwner && tlPrivate(u.settings) ? [] : minutesByDay.slice(0, (Y % 4 ? 365 : 366)) },
    all: year,
    recent: recentL,
    tz,
    extra,
    now: t0,
  };
}

async function profile(env: Env, id: string, ctx?: ExecutionContext): Promise<Response> {
  const cors = { "access-control-allow-origin": "*", "content-type": "application/json", "cache-control": "public, max-age=300" };
  if (!/^\d{1,25}$/.test(id)) return new Response('{"error":"bad_id"}', { status: 400, headers: cors });
  const cache = cacheOf();
  const key = profileKey(id);
  const hit = await cache.match(key);
  if (hit) return hit;
  const u = await env.DB.prepare(`SELECT ${PROFILE_COLS} FROM users WHERE discord_id = ?`).bind(id).first<ProfileUser>();
  if (!u) return new Response('{"error":"not_found"}', { status: 404, headers: cors });
  if (!u.public) return new Response('{"error":"private"}', { status: 403, headers: cors });
  const res = new Response(JSON.stringify(await buildProfile(env.DB, u, false)), { headers: cors });
  ctx?.waitUntil(cache.put(key, res.clone()));
  return res;
}

// ---------------------------------------------------------------- one day of history (GET /profile/<id>/day/<n>)
// The timeline asks for a day only when it is opened: one join on the primary keys plus one
// tracks lookup. Closed days never change, so they are cached longer than today.

const DAY_RE = /^\d{1,6}$/;
const dayKey = (id: string, day: number) => new Request(`https://ytune-bot/profile/${id}/day/${day}`);

type DayRow = { day: number; data: unknown };
const zoneOf = (tz: string | null) => (validTz(tz) ? tz : "UTC") as string;

/** Listens of UTC day rows regrouped by the owner's calendar day, for days a..b. */
async function localDays(db: D1Database, rows: DayRow[], tz: string, a: number, b: number) {
  const ev: { track: number; ts: number; ld: number }[] = [];
  for (const r of rows) for (const p of unpack(toBytes(r.data))) {
    const ts = r.day * DAY + p.minute * 60, ld = localDayOf(ts, tz);
    if (ld >= a && ld <= b) ev.push({ track: p.track, ts, ld });
  }
  ev.sort((x, y) => x.ts - y.ts);
  const byId = await tracksById(db, [...new Set(ev.map((e) => e.track))]);
  const out = new Map<number, { day: number; minutes: number; plays: { v: string; title: string; artist: string; ts: number }[] }>();
  for (const e of ev) {
    const x = byId.get(e.track);
    let d = out.get(e.ld);
    if (!d) out.set(e.ld, (d = { day: e.ld, minutes: 0, plays: [] }));
    d.minutes += Math.round((x?.dur ?? 180) / 60);
    d.plays.push({ v: x?.vid ?? "", title: x?.title ?? "", artist: x?.artist ?? "", ts: e.ts });
  }
  return [...out.values()];
}
const rowsAround = (db: D1Database, uid: number, a: number, b: number) =>
  db.prepare("SELECT day, data FROM days WHERE user_id = ? AND day >= ? AND day <= ? ORDER BY day").bind(uid, a - 1, b + 1).all<DayRow>().then((r) => r.results);
const oneDay = async (db: D1Database, uid: number, tz: string, day: number) =>
  (await localDays(db, await rowsAround(db, uid, day, day), tz, day, day))[0] ?? { day, minutes: 0, plays: [] };

async function profileDay(env: Env, id: string, d: string, ctx?: ExecutionContext): Promise<Response> {
  const t0 = now(), today = dayOf(t0);
  const day = Number(d);
  const ttl = day < today ? 3600 : 60;
  const cors = { "access-control-allow-origin": "*", "content-type": "application/json", "cache-control": `public, max-age=${Math.min(ttl, 300)}` };
  if (!/^\d{1,25}$/.test(id) || !DAY_RE.test(d) || day > today + 1) return new Response('{"error":"bad_id"}', { status: 400, headers: cors });
  const cache = cacheOf(), key = dayKey(id, day);
  const hit = await cache.match(key);
  if (hit) return hit;
  const row = await env.DB.prepare("SELECT id, public AS pub, settings, tz FROM users WHERE discord_id = ?")
    .bind(id).first<{ id: number; pub: number; settings: string | null; tz: string | null }>();
  if (!row) return new Response('{"error":"not_found"}', { status: 404, headers: cors });
  if (!row.pub || tlPrivate(row.settings)) return new Response('{"error":"private"}', { status: 403, headers: cors });
  const res = new Response(JSON.stringify(await oneDay(env.DB, row.id, zoneOf(row.tz), day)), { headers: { ...cors, "cache-control": `public, max-age=${ttl}` } });
  ctx?.waitUntil(cache.put(key, res.clone()));
  return new Response(res.body, { headers: cors });
}

const tlPrivate = (settings: string | null) => { const pv = storedSettings(settings).pv; return Array.isArray(pv) && pv.includes("timeline"); };

// ---------------------------------------------------------------- one year of the map (GET /profile/<id>/year/<y>)
// Closed months come from their `months` rollup (built once from day rows when missing); the
// running month is summed from its day rows and never stored.

async function yearMap(db: D1Database, u: { id: number; tz: string | null }, Y: number) {
  const tz = validTz(u.tz) ? u.tz : "UTC";
  const t0 = now(), d = new Date(localDayOf(t0, tz) * DAY * 1000), curY = d.getUTCFullYear(), curM = d.getUTCMonth();
  const mk = (m: number) => Y * 100 + m + 1;
  const mStart = (m: number) => dayOf(Date.UTC(Y, m, 1) / 1000);
  const last = Y < curY ? 11 : curM;
  const closed = Y < curY ? 12 : curM;
  const stored = new Map<number, Agg>();
  for (const r of (await db.prepare("SELECT month, top FROM months WHERE user_id = ? AND month >= ? AND month <= ?").bind(u.id, mk(0), mk(11))
    .all<{ month: number; top: string | null }>()).results) { const g = parseAgg(r.top); if (g) stored.set(r.month, g); }
  const need = Array.from({ length: last + 1 }, (_, m) => m).filter((m) => m >= closed || !stored.has(mk(m)));
  if (need.length) {
    const lo = mStart(need[0]), hi = mStart(need[need.length - 1] + 1);
    const ev: { track: number; day: number; minute: number; ld: number }[] = [];
    for (const r of (await db.prepare("SELECT day, data FROM days WHERE user_id = ? AND day >= ? AND day <= ? ORDER BY day").bind(u.id, lo - 1, hi)
      .all<{ day: number; data: unknown }>()).results) for (const p of unpack(toBytes(r.data))) ev.push({ track: p.track, day: r.day, minute: p.minute, ld: localDayOf(r.day * DAY + p.minute * 60, tz) });
    const byId = await tracksById(db, [...new Set(ev.map((e) => e.track))]);
    const put = db.prepare("INSERT OR REPLACE INTO months (user_id, month, minutes, plays, top) VALUES (?, ?, ?, ?, ?)");
    const writes: D1PreparedStatement[] = [];
    for (const m of need) {
      const g = aggregate(ev.filter((e) => e.ld >= mStart(m) && e.ld < mStart(m + 1)), (k) => byId.get(k), tz);
      stored.set(mk(m), g);
      if (m < closed) writes.push(put.bind(u.id, mk(m), Math.round(g.s / 60), g.n, JSON.stringify(g)));
    }
    if (writes.length) await db.batch(writes);
  }
  const g = mergeAgg([...stored.values()]);
  const y0 = mStart(0), len = Y % 4 ? 365 : 366;
  const minutesByDay = Array(len).fill(0), minutesByMonth = Array(12).fill(0);
  for (const [k, v] of Object.entries(g.dm)) {
    const day = Number(k);
    if (day < y0 || day - y0 >= len) continue;
    minutesByDay[day - y0] += v;
    minutesByMonth[new Date(day * DAY * 1000).getUTCMonth()] += v;
  }
  return { year: Y, minutes: Math.round(g.s / 60), plays: g.n, minutesByDay, minutesByMonth };
}

const yearKey = (id: string, y: number) => new Request(`https://ytune-bot/profile/${id}/year/${y}`);
const badYear = (y: string, created: number) => !/^\d{4}$/.test(y) || Number(y) > new Date(now() * 1000).getUTCFullYear() || Number(y) < new Date(created * 1000).getUTCFullYear();

async function profileYear(env: Env, id: string, y: string, ctx?: ExecutionContext): Promise<Response> {
  const cur = Number(y) === new Date(now() * 1000).getUTCFullYear();
  const cors = { "access-control-allow-origin": "*", "content-type": "application/json", "cache-control": `public, max-age=${cur ? 300 : 3600}` };
  if (!/^\d{1,25}$/.test(id) || !/^\d{4}$/.test(y)) return new Response('{"error":"bad_id"}', { status: 400, headers: cors });
  const cache = cacheOf(), key = yearKey(id, Number(y));
  const hit = await cache.match(key);
  if (hit) return hit;
  const u = await env.DB.prepare("SELECT id, public, settings, tz, created FROM users WHERE discord_id = ?").bind(id)
    .first<{ id: number; public: number; settings: string | null; tz: string | null; created: number }>();
  if (!u) return new Response('{"error":"not_found"}', { status: 404, headers: cors });
  if (!u.public || tlPrivate(u.settings)) return new Response('{"error":"private"}', { status: 403, headers: cors });
  if (badYear(y, u.created)) return new Response('{"error":"bad_year"}', { status: 400, headers: cors });
  const res = new Response(JSON.stringify(await yearMap(env.DB, u, Number(y))), { headers: cors });
  ctx?.waitUntil(cache.put(key, res.clone()));
  return new Response(res.body, { headers: cors });
}

async function profileMeYear(req: Request, env: Env, y: string): Promise<Response> {
  const t = now();
  const tok = await bearerSession(req, env, t);
  if (!tok) return err(401, "bad_session");
  const u = await env.DB.prepare("SELECT id, ver, tz, created FROM users WHERE id = ?").bind(tok.u).first<{ id: number; ver: number; tz: string | null; created: number }>();
  if (!u || u.ver !== tok.v) return err(401, "revoked");
  if (badYear(y, u.created)) return err(400, "bad_year");
  return noStore(await yearMap(env.DB, u, Number(y)));
}

const MAX_SPAN = 31;
const spanKey = (id: string, a: number, b: number) => new Request(`https://ytune-bot/profile/${id}/days/${a}/${b}`);

async function spanPlays(db: D1Database, uid: number, tz: string, a: number, b: number) {
  return { from: a, to: b, days: await localDays(db, await rowsAround(db, uid, a, b), tz, a, b) };
}

function badSpan(a: string, b: string, today: number): boolean {
  if (!DAY_RE.test(a) || !DAY_RE.test(b)) return true;
  const x = Number(a), y = Number(b);
  return y < x || y - x >= MAX_SPAN || y > today + 1;
}

async function profileSpan(env: Env, id: string, a: string, b: string, ctx?: ExecutionContext): Promise<Response> {
  const today = dayOf(now());
  const ttl = Number(b) < today ? 3600 : 60;
  const cors = { "access-control-allow-origin": "*", "content-type": "application/json", "cache-control": `public, max-age=${Math.min(ttl, 300)}` };
  if (!/^\d{1,25}$/.test(id) || badSpan(a, b, today)) return new Response('{"error":"bad_id"}', { status: 400, headers: cors });
  const x = Number(a), y = Number(b);
  const cache = cacheOf(), key = spanKey(id, x, y);
  const hit = await cache.match(key);
  if (hit) return hit;
  const u = await env.DB.prepare("SELECT id, public, settings, tz FROM users WHERE discord_id = ?").bind(id).first<{ id: number; public: number; settings: string | null; tz: string | null }>();
  if (!u) return new Response('{"error":"not_found"}', { status: 404, headers: cors });
  if (!u.public || tlPrivate(u.settings)) return new Response('{"error":"private"}', { status: 403, headers: cors });
  const res = new Response(JSON.stringify(await spanPlays(env.DB, u.id, zoneOf(u.tz), x, y)), { headers: { ...cors, "cache-control": `public, max-age=${ttl}` } });
  ctx?.waitUntil(cache.put(key, res.clone()));
  return new Response(res.body, { headers: cors });
}

async function profileMeSpan(req: Request, env: Env, a: string, b: string): Promise<Response> {
  const t = now();
  if (badSpan(a, b, dayOf(t))) return err(400, "bad_day");
  const tok = await bearerSession(req, env, t);
  if (!tok) return err(401, "bad_session");
  const u = await env.DB.prepare("SELECT id, ver, tz FROM users WHERE id = ?").bind(tok.u).first<{ id: number; ver: number; tz: string | null }>();
  if (!u || u.ver !== tok.v) return err(401, "revoked");
  return noStore(await spanPlays(env.DB, u.id, zoneOf(u.tz), Number(a), Number(b)));
}

async function profileMeDay(req: Request, env: Env, d: string): Promise<Response> {
  const t = now();
  if (!DAY_RE.test(d) || Number(d) > dayOf(t) + 1) return err(400, "bad_day");
  const tok = await bearerSession(req, env, t);
  if (!tok) return err(401, "bad_session");
  const row = await env.DB.prepare("SELECT id, ver, tz FROM users WHERE id = ?").bind(tok.u).first<{ id: number; ver: number; tz: string | null }>();
  if (!row || row.ver !== tok.v) return err(401, "revoked");
  return noStore(await oneDay(env.DB, row.id, zoneOf(row.tz), Number(d)));
}

// ---------------------------------------------------------------- share page (GET /p/<id>)
// Link previews (Discord, chats) read og: tags and do not run scripts, so the static profile page
// cannot have one per profile. This tiny page carries them and sends browsers on to the profile.

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

async function share(env: Env, id: string, ctx?: ExecutionContext): Promise<Response> {
  const ok = /^\d{1,25}$/.test(id);
  const dest = ok ? `${env.PROFILE_URL || PROFILE_URL}?id=${id}` : env.PROFILE_URL || PROFILE_URL;
  let title = "YTune profile", desc = "What I'm listening to on YTune.", image = "https://netottt.github.io/YTune/art/ytune-sing-256.png", big = false;
  if (ok) {
    const r = await profile(env, id, ctx);
    if (r.ok) {
      const p = await r.json<any>();
      if (p.name) title = `${p.name} on YTune`;
      const top = p.month?.top?.[0] ?? p.year?.top?.[0];
      const parts: string[] = [];
      if (p.month?.minutes) parts.push(`${p.month.minutes} min this month`);
      if (top?.title) parts.push(`Top song: ${top.title}${top.artist ? ` by ${top.artist}` : ""}`);
      if (parts.length) desc = parts.join(" · ");
      const v = top?.v || p.recent?.[0]?.v;
      if (v && VID_RE.test(v)) { image = `https://i.ytimg.com/vi/${v}/hqdefault.jpg`; big = true; }
      else if (p.avatarUrl) image = p.avatarUrl;
    }
  }
  const html = `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8">
<title>${esc(title)}</title>
<meta property="og:site_name" content="YTune"><meta property="og:type" content="profile">
<meta property="og:title" content="${esc(title)}"><meta property="og:description" content="${esc(desc)}">
<meta property="og:image" content="${esc(image)}"><meta property="og:url" content="${esc(dest)}">
<meta name="twitter:card" content="${big ? "summary_large_image" : "summary"}">
<meta name="theme-color" content="#e8b86b">
<meta http-equiv="refresh" content="0;url=${esc(dest)}">
</head><body><a href="${esc(dest)}">${esc(title)}</a></body></html>`;
  return new Response(html, { headers: { "content-type": "text/html; charset=utf-8", "cache-control": "public, max-age=300" } });
}

// ---------------------------------------------------------------- song metadata (GET /meta?v=)
// Title/artist for a song added by link: YouTube oEmbed fetched server side, cached 7 days and
// written into the shared `tracks` catalog. Only the strict id is accepted; no other URL is fetched.

const metaKey = (v: string) => new Request(`https://ytune-bot/meta/${v}`);

async function meta(req: Request, env: Env, ctx?: ExecutionContext): Promise<Response> {
  const v = new URL(req.url).searchParams.get("v") ?? "";
  if (!VID_RE.test(v)) return err(400, "bad_id");
  const cache = cacheOf(), key = metaKey(v);
  const hit = await cache.match(key);
  if (hit) return new Response(hit.body, hit);
  let m: { title: string; artist: string } | null = null;
  try {
    const r = await fetch(oembedUrl(v, env.OEMBED_URL || undefined), { headers: { accept: "application/json" }, redirect: "manual" });
    if (r.ok) m = parseOembed(await r.json());
  } catch {}
  if (!m) return err(404, "not_found");
  await env.DB.batch([
    env.DB.prepare("INSERT OR IGNORE INTO tracks (vid, title, artist) VALUES (?, ?, ?)").bind(v, m.title, m.artist || null),
    env.DB.prepare("UPDATE tracks SET title = ?, artist = ? WHERE vid = ? AND title IS NULL").bind(m.title, m.artist || null, v),
  ]);
  const res = new Response(JSON.stringify({ v, ...m }), { headers: { "content-type": "application/json", "cache-control": `public, max-age=${META_TTL}` } });
  const put = cache.put(key, res.clone());
  ctx ? ctx.waitUntil(put) : await put;
  return res;
}

// ---------------------------------------------------------------- profile editing (web page)
// /edit gives a one-time 10-minute link; POST /session trades it for a signed session (2 h sliding,
// 12 h max). Every authenticated call returns a refreshed session in `x-session`.

const ALLOWED_ORIGIN = /^(?:https:\/\/netottt\.github\.io|http:\/\/127\.0\.0\.1(?::\d{1,5})?)$/;

function corsFor(req: Request): Record<string, string> | null {
  const o = req.headers.get("origin");
  return o && ALLOWED_ORIGIN.test(o) ? { "access-control-allow-origin": o, "access-control-expose-headers": "x-session", vary: "Origin" } : null;
}

function preflight(req: Request): Response {
  const c = corsFor(req);
  if (!c) return new Response(null, { status: 403 });
  return new Response(null, { status: 204, headers: { ...c,
    "access-control-allow-methods": "GET, POST, PUT, OPTIONS",
    "access-control-allow-headers": "authorization, content-type",
    "access-control-max-age": "600" } });
}

function withCors(req: Request, res: Response): Response {
  const c = corsFor(req);
  if (!c) return res;
  const out = new Response(res.body, res);
  for (const [k, v] of Object.entries(c)) out.headers.set(k, v);
  return out;
}

const noStore = (data: unknown, status = 200, session?: string) => {
  const r = json(data, status);
  r.headers.set("cache-control", "no-store");
  if (session) r.headers.set("x-session", session);
  return r;
};

async function newSession(env: Env, u: { id: number; ver: number }, iat0: number, t: number): Promise<{ session: string; exp: number }> {
  const exp = slideExp(iat0, t);
  return { session: await signSession(env.SYNC_KEY, { u: u.id, v: u.ver, exp, iat0 }), exp };
}

async function bearerSession(req: Request, env: Env, t: number) {
  const auth = req.headers.get("authorization") ?? "";
  return verifySession(env.SYNC_KEY, auth.startsWith("Bearer ") ? auth.slice(7) : "", t);
}

async function sessionStart(req: Request, env: Env): Promise<Response> {
  const text = await readLimited(req, 512);
  if (text === null) return err(413, "too_large");
  const code = parseJson(text)?.code;
  if (typeof code !== "string" || !EDIT_CODE_RE.test(code)) return err(400, "bad_code");
  const t = now();
  const row = await env.DB.prepare("DELETE FROM edit_links WHERE hash = ? RETURNING user_id, exp").bind(await sha256hex(code))
    .first<{ user_id: number; exp: number }>();
  if (!row) return err(404, "unknown_code");
  if (row.exp < t) return err(410, "expired_code");
  const u = await env.DB.prepare("SELECT id, ver, discord_id FROM users WHERE id = ?").bind(row.user_id)
    .first<{ id: number; ver: number; discord_id: string }>();
  if (!u) return err(404, "unknown_code");
  const s = await newSession(env, u, t, t);
  return noStore({ session: s.session, exp: s.exp, discord_id: u.discord_id }, 200, s.session);
}

async function profileMe(req: Request, env: Env): Promise<Response> {
  const t = now();
  const tok = await bearerSession(req, env, t);
  if (!tok) return err(401, "bad_session");
  const u = await env.DB.prepare(`SELECT ${PROFILE_COLS} FROM users WHERE id = ?`).bind(tok.u).first<ProfileUser>();
  if (!u || u.ver !== tok.v) return err(401, "revoked");
  const s = await newSession(env, u, tok.iat0, t);
  return noStore(await buildProfile(env.DB, u, true), 200, s.session);
}

async function profileSave(req: Request, env: Env, ctx?: ExecutionContext): Promise<Response> {
  // Cheap rejects (size, signature, shape, moderation) before touching D1.
  const text = await readLimited(req, MAX_SETTINGS * 2);
  if (text === null) return err(413, "too_large");
  const t = now();
  const tok = await bearerSession(req, env, t);
  if (!tok) return err(401, "bad_session");
  const body = parseJson(text);
  if (!isPlainObject(body) || !isPlainObject(body.settings)) return err(400, "bad_body");
  if (body.public !== undefined && typeof body.public !== "boolean") return err(400, "bad_body");
  const settings = JSON.stringify(body.settings);
  if (new TextEncoder().encode(settings).length > MAX_SETTINGS) return err(413, "too_large");
  const field = blockedField(body.settings);
  if (field) return json({ ok: false, error: "blocked", field }, 422);

  const u = await env.DB.prepare("SELECT id, ver, discord_id FROM users WHERE id = ?").bind(tok.u)
    .first<{ id: number; ver: number; discord_id: string }>();
  if (!u || u.ver !== tok.v) return err(401, "revoked");
  const pub = body.public === undefined ? null : body.public ? 1 : 0;
  const r = await env.DB.prepare("UPDATE users SET settings = ?, public = COALESCE(?, public) WHERE id = ? AND ver = ?")
    .bind(settings, pub, u.id, u.ver).run();
  if (!r.meta.changes) return err(401, "revoked");
  const purge = cacheOf().delete(profileKey(u.discord_id));
  if (ctx) ctx.waitUntil(purge); else await purge;
  const s = await newSession(env, u, tok.iat0, t);
  return noStore({ ok: true, session: s.session, exp: s.exp }, 200, s.session);
}

async function command(env: Env, it: any): Promise<Response> {
  const L = langOf(it.locale);
  const user = it.member?.user ?? it.user;
  if (!user?.id) return reply(t(L, "unknownUser"));
  const id = String(user.id);
  const name = String(user.global_name ?? user.username ?? "").slice(0, 64) || null;
  const data = it.data;
  const db = env.DB;
  const ts = now();
  const notLinked = () => reply(t(L, "notLinked", cmd(L, "link")));
  // Keep the caller's display name and avatar fresh for the web profile. The WHERE makes this a no-op
  // (0 rows written) unless something actually changed, so it costs no D1 writes on normal commands.
  const av = typeof user.avatar === "string" && /^(a_)?[0-9a-f]{32}$/.test(user.avatar) ? user.avatar : null;
  await db.prepare("UPDATE users SET name = ?1, avatar = ?2 WHERE discord_id = ?3 AND (name IS NOT ?1 OR avatar IS NOT ?2)")
    .bind(name, av, id).run();
  switch (data?.name) {
    case "link": {
      const code = newLinkCode();
      await db.batch([
        db.prepare("DELETE FROM link_codes WHERE exp < ? OR discord_id = ?").bind(ts, id),
        db.prepare("INSERT INTO link_codes (code, discord_id, name, exp) VALUES (?, ?, ?, ?)").bind(code, id, name, ts + LINK_TTL),
      ]);
      return reply(t(L, "code", formatLinkCode(code)));
    }
    case "edit": {
      const u = await db.prepare("SELECT id FROM users WHERE discord_id = ?").bind(id).first<{ id: number }>();
      if (!u) return notLinked();
      const code = newEditCode();
      await db.batch([
        db.prepare("DELETE FROM edit_links WHERE exp < ? OR user_id = ?").bind(ts, u.id),
        db.prepare("INSERT INTO edit_links (hash, user_id, exp) VALUES (?, ?, ?)").bind(await sha256hex(code), u.id, ts + EDIT_TTL),
      ]);
      return reply(t(L, "editLink", `${env.PROFILE_URL || PROFILE_URL}?id=${id}#edit=${code}`));
    }
    case "unlink": {
      if (!opt(data, "confirm")) return reply(t(L, "unlinkNo", cmd(L, "unlink"), cmd(L, "confirm")));
      // ver bump revokes sync tokens and profile edit sessions.
      const [r] = await db.batch([
        db.prepare("UPDATE users SET ver = ver + 1 WHERE discord_id = ?").bind(id),
        db.prepare("DELETE FROM edit_links WHERE user_id = (SELECT id FROM users WHERE discord_id = ?)").bind(id),
      ]);
      if (!r.meta.changes) return notLinked();
      return reply(t(L, "unlinkOk", cmd(L, "link"), cmd(L, "delete")));
    }
    case "recent":
      return recent(env, L, id, it);
    case "profile": {
      const target = String(opt(data, "user") ?? id);
      const self = target === id;
      const u = await db.prepare("SELECT public FROM users WHERE discord_id = ?").bind(target).first<{ public: number }>();
      if (!u) return reply(self ? t(L, "notLinked", cmd(L, "link")) : t(L, "otherNotLinked"));
      if (!u.public) return reply(self ? t(L, "selfPrivate", cmd(L, "privacy")) : t(L, "private"));
      // public reply: Discord unfurls /p/<id> into a card with the profile's own preview
      return reply(`${SHARE_URL}${target}`, false);
    }
    case "privacy": {
      const on = opt(data, "public") === "on";
      const r = await db.prepare("UPDATE users SET public = ? WHERE discord_id = ?").bind(on ? 1 : 0, id).run();
      if (!r.meta.changes) return notLinked();
      return reply(t(L, on ? "pubOn" : "pubOff"));
    }
    case "recovery": {
      const code = newRecoveryCode();
      const r = await db.prepare("UPDATE users SET recovery_hash = ? WHERE discord_id = ?").bind(await sha256hex(normalizeCode(code)), id).run();
      if (!r.meta.changes) return notLinked();
      return reply(t(L, "recovery", code));
    }
    case "delete": {
      if (!opt(data, "confirm")) return reply(t(L, "deleteNo", cmd(L, "delete"), cmd(L, "confirm")));
      const sub = "(SELECT id FROM users WHERE discord_id = ?)";
      const res = await db.batch([
        db.prepare(`DELETE FROM days WHERE user_id = ${sub}`).bind(id),
        db.prepare(`DELETE FROM months WHERE user_id = ${sub}`).bind(id),
        db.prepare(`DELETE FROM edit_links WHERE user_id = ${sub}`).bind(id),
        db.prepare("DELETE FROM users WHERE discord_id = ?").bind(id),
        db.prepare("DELETE FROM link_codes WHERE discord_id = ?").bind(id),
      ]);
      if (!res[3].meta.changes) return reply(t(L, "nothingStored"));
      return reply(t(L, "deleted"));
    }
  }
  return reply(t(L, "unknownCmd"));
}

async function interactions(req: Request, env: Env): Promise<Response> {
  const body = await readLimited(req, 64 * 1024);
  if (body === null) return err(413, "too_large");
  if (!(await verifyDiscord(req, env, body))) return new Response("bad signature", { status: 401 });
  const it = parseJson(body);
  if (!it) return err(400, "bad_body");
  if (it.type === 1) return json({ type: 1 });
  if (it.type === 2) return command(env, it);
  return err(400, "unsupported");
}

// ---------------------------------------------------------------- admin

const CTX = { dm_permission: true, integration_types: [0, 1], contexts: [0, 2, 1] };
type K = keyof typeof CMD;
const named = (k: K, d: keyof typeof DESC = k as keyof typeof DESC) => ({
  name: CMD[k].en, name_localizations: loc(CMD[k]),
  description: DESC[d].en, description_localizations: loc(DESC[d]),
});
const confirmOpt = { type: 5, ...named("confirm"), required: true };
export const COMMANDS = [
  { ...named("link"), ...CTX },
  { ...named("unlink"), options: [confirmOpt], ...CTX },
  { ...named("recent"), options: [{ type: 6, ...named("user"), required: false }, { type: 5, ...named("hide"), required: false }], ...CTX },
  {
    ...named("privacy"),
    options: [{ type: 3, ...named("public"), required: true, choices: [
      { name: CHOICE.yes.en, name_localizations: loc(CHOICE.yes), value: "on" },
      { name: CHOICE.no.en, name_localizations: loc(CHOICE.no), value: "off" },
    ] }],
    ...CTX,
  },
  { ...named("profile"), options: [{ type: 6, ...named("user"), required: false }], ...CTX },
  { ...named("recovery"), ...CTX },
  { ...named("edit"), ...CTX },
  { ...named("delete"), options: [confirmOpt], ...CTX },
];

async function adminOk(req: Request, env: Env): Promise<boolean> {
  const k = req.headers.get("x-admin-key");
  if (!env.ADMIN_KEY || !k) return false;
  // Compare digests in constant time so the key length/prefix does not leak via timing.
  return (await sha256hex(k)) === (await sha256hex(env.ADMIN_KEY));
}

async function admin(path: string, req: Request, env: Env): Promise<Response> {
  if (!(await adminOk(req, env))) return err(403, "forbidden");
  if (path === "/admin/migrate") {
    await env.DB.batch(SCHEMA.map((s) => env.DB.prepare(s)));
    // Columns added after the first deploy: ALTER only when missing, so migrate stays idempotent.
    const added: string[] = [];
    for (const [table, col, def] of ADDED_COLUMNS) {
      const cols = await env.DB.prepare(`SELECT name FROM pragma_table_info('${table}')`).all<{ name: string }>();
      if (cols.results.some((c) => c.name === col)) continue;
      await env.DB.prepare(`ALTER TABLE ${table} ADD COLUMN ${col} ${def}`).run();
      added.push(`${table}.${col}`);
    }
    return json({ ok: true, statements: SCHEMA.length, added });
  }
  if (path === "/admin/register-commands") {
    if (!env.DISCORD_BOT_TOKEN) return err(500, "no_bot_token");
    const r = await fetch(`https://discord.com/api/v10/applications/${env.DISCORD_APP_ID}/commands`, {
      method: "PUT",
      headers: { authorization: `Bot ${env.DISCORD_BOT_TOKEN}`, "content-type": "application/json" },
      body: JSON.stringify(COMMANDS),
    });
    return json({ ok: r.ok, status: r.status, body: await r.text() }, r.ok ? 200 : 502);
  }
  return err(404, "not_found");
}

/** Per-IP limit; fails open if the binding is missing or errors (never blocks on infra trouble). */
async function allowed(rl: RateLimit | undefined, req: Request): Promise<boolean> {
  const ip = req.headers.get("CF-Connecting-IP");
  if (!rl || !ip || ip === "127.0.0.1" || ip === "::1") return true; // local dev and tests are not limited
  try { return (await rl.limit({ key: ip })).success; } catch { return true; }
}

export default {
  async fetch(req: Request, env: Env, ctx?: ExecutionContext): Promise<Response> {
    const path = new URL(req.url).pathname;
    if (req.method === "GET" && path === "/") return new Response("ytune-bot ok");
    if (req.method === "OPTIONS") return preflight(req);
    // Discord interactions are signed and come from Discord's servers: never rate-limit them per IP.
    if (path !== "/interactions" && !path.startsWith("/admin/")) {
      const rl = path === "/sync" || path === "/link" || path === "/recovery" ? env.LIMIT_SYNC : env.LIMIT_API;
      if (!(await allowed(rl, req))) return withCors(req, err(429, "slow_down"));
    }
    try {
      if (req.method === "GET" && path === "/profile/me") return withCors(req, await profileMe(req, env));
      const meYear = /^\/profile\/me\/year\/([^/]+)$/.exec(path);
      if (req.method === "GET" && meYear) return withCors(req, await profileMeYear(req, env, meYear[1]));
      const meSpan = /^\/profile\/me\/days\/([^/]+)\/([^/]+)$/.exec(path);
      if (req.method === "GET" && meSpan) return withCors(req, await profileMeSpan(req, env, meSpan[1], meSpan[2]));
      const meDay = /^\/profile\/me\/day\/([^/]+)$/.exec(path);
      if (req.method === "GET" && meDay) return withCors(req, await profileMeDay(req, env, meDay[1]));
      if (req.method === "PUT" && path === "/profile") return withCors(req, await profileSave(req, env, ctx));
      if (req.method === "GET" && path === "/meta") return withCors(req, await meta(req, env, ctx));
      if (req.method === "POST" && path === "/session") return withCors(req, await sessionStart(req, env));
    } catch (e) {
      console.error(e);
      return withCors(req, err(500, "internal"));
    }
    const pubYear = /^\/profile\/([^/]+)\/year\/([^/]+)$/.exec(path);
    if (req.method === "GET" && pubYear) return await profileYear(env, pubYear[1], pubYear[2], ctx);
    const pubSpan = /^\/profile\/([^/]+)\/days\/([^/]+)\/([^/]+)$/.exec(path);
    if (req.method === "GET" && pubSpan) return await profileSpan(env, pubSpan[1], pubSpan[2], pubSpan[3], ctx);
    const pubDay = /^\/profile\/([^/]+)\/day\/([^/]+)$/.exec(path);
    if (req.method === "GET" && pubDay) return await profileDay(env, pubDay[1], pubDay[2], ctx);
    if (req.method === "GET" && path.startsWith("/profile/")) return await profile(env, path.slice(9), ctx);
    if (req.method === "GET" && path.startsWith("/p/")) return await share(env, path.slice(3).replace(/\/$/, ""), ctx);
    if (req.method !== "POST") return err(405, "method");
    try {
      if (path === "/interactions") return await interactions(req, env);
      if (path === "/sync") return await sync(req, env);
      if (path === "/link") return await link(req, env);
      if (path === "/recovery") return await recoveryNew(req, env);
      if (path.startsWith("/admin/")) return await admin(path, req, env);
    } catch (e) {
      console.error(e);
      return err(500, "internal");
    }
    return err(404, "not_found");
  },
};
