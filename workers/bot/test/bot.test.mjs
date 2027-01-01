// End-to-end tests against a local `wrangler dev` started by test/run.mjs.
import { createHash, createPrivateKey, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import { execSync } from "node:child_process";

const BASE = process.env.BOT_URL ?? "http://127.0.0.1:8788";
const key = createPrivateKey({ key: JSON.parse(readFileSync("test/.testkey.json", "utf8")), format: "jwk" });
let failed = 0;
const ok = (c, msg) => {
  console.log(`${c ? "ok  " : "FAIL"} ${msg}`);
  if (!c) failed++;
};
const post = (path, body, headers = {}) =>
  fetch(BASE + path, { method: "POST", headers: { "content-type": "application/json", ...headers }, body: typeof body === "string" ? body : JSON.stringify(body) });
const signed = (obj) => {
  const body = JSON.stringify(obj);
  const ts = String(Math.floor(Date.now() / 1000));
  const sig = sign(null, Buffer.from(ts + body), key).toString("hex");
  return post("/interactions", body, { "x-signature-ed25519": sig, "x-signature-timestamp": ts });
};
const cmd = async (uid, name, options, locale = "pt-BR") => (await signed({ type: 2, locale, user: { id: uid, username: "u" + uid }, data: { name, options } })).json();
const sql = (q) => execSync(`npx wrangler d1 execute DB --local --persist-to ${process.env.PERSIST} --command "${q}"`, { stdio: "ignore" });
const now = () => Math.floor(Date.now() / 1000);
const vid = (i) => ("vid" + i).padEnd(11, "x");
const listen = (i, d = 200, ts = now() - 60) => ({ v: vid(i), t: "Song " + i, a: "Artist " + i, d, ts });

ok((await (await fetch(BASE + "/")).text()) === "ytune-bot ok", "health");
ok((await post("/admin/migrate", {}, { "x-admin-key": "nope" })).status === 403, "admin needs key");
ok((await post("/admin/migrate", {}, { "x-admin-key": process.env.ADMIN_KEY })).ok, "migrate");
ok((await post("/admin/migrate", {}, { "x-admin-key": process.env.ADMIN_KEY })).ok, "migrate is idempotent");

// interactions
ok((await post("/interactions", { type: 1 })).status === 401, "interaction without signature rejected");
ok((await post("/interactions", JSON.stringify({ type: 1 }), { "x-signature-ed25519": "ab".repeat(64), "x-signature-timestamp": "1" })).status === 401, "interaction bad signature rejected");
ok((await (await signed({ type: 1 })).json()).type === 1, "PING -> PONG");

// link: create
const getCode = async (uid) => (await cmd(uid, "link")).data.content.match(/\*\*([A-Z0-9]{3}-[A-Z0-9]{3})\*\*/)[1];
const c1 = await getCode("111");
ok(/^[2-9A-HJKMNP-Z]{3}-[2-9A-HJKMNP-Z]{3}$/.test(c1), `/vincular code ${c1}`);
let r = await post("/link", { code: c1 });
const a = await r.json();
ok(r.ok && a.token && a.recovery_code && a.discord_id === "111", "/link creates user + recovery code");
ok((await post("/link", { code: c1 })).status === 404, "/link code is one-time");
r = await post("/link", { code: await getCode("111") });
const a2 = await r.json();
ok(r.ok && a2.token && !a2.recovery_code, "/link existing user: no recovery code");
sql("INSERT INTO link_codes VALUES ('ZZZ222','999',NULL,1)");
ok((await post("/link", { code: "ZZZ-222" })).status === 410, "/link expired code rejected");

// sync rejects
const auth = (t) => ({ authorization: "Bearer " + t });
ok((await post("/sync", { seq: 1, listens: [], pad: "x".repeat(9000) }, auth(a.token))).status === 413, "sync >8KB rejected");
ok((await post("/sync", { seq: 1, listens: Array.from({ length: 51 }, (_, i) => ({ v: vid(i) })) }, auth(a.token))).status === 413, "sync >50 listens rejected");
ok((await post("/sync", { seq: 1, listens: [] }, auth(a.token.slice(0, -3) + "AAA"))).status === 401, "sync bad token rejected");
ok((await post("/sync", { seq: 1, listens: [] })).status === 401, "sync no token rejected");

let s = await (await post("/sync", { seq: 1, listens: [listen(1), listen(2), { v: "bad", d: 1, ts: now() }, listen(3, 100, now() - 5 * 86400), listen(4, 100, now() + 3600)] }, auth(a.token))).json();
ok(s.ok && s.accepted === 2 && s.backoff_s === 3600, `sync accepts valid, drops invalid (accepted=${s.accepted})`);
s = await (await post("/sync", { seq: 1, listens: [listen(5)] }, auth(a.token))).json();
ok(s.ok && s.dup === true, "sync dup seq");
// right after a sync, only ~900s of play time is plausible
s = await (await post("/sync", { seq: 2, listens: [listen(6, 600), listen(7, 600)] }, auth(a.token))).json();
ok(s.accepted === 1, `sync plausibility drops excess play time (accepted=${s.accepted})`);

// recentes
let rr = await cmd("111", "recent");
const emb = rr.data.embeds?.[0];
ok(emb && emb.title.includes("Song 6") && emb.description.includes("Song 1") && emb.image.url.includes(vid(6)) && emb.fields?.length >= 2 && emb.footer.icon_url, "/recent own listens, card layout");
rr = await cmd("222", "recent", [{ name: "user", value: "111" }]);
ok(rr.data.content.includes("privado") && !rr.data.embeds, "/recentes other user private");
await cmd("111", "privacy", [{ name: "public", value: "on" }]);
rr = await cmd("222", "recent", [{ name: "user", value: "111" }]);
ok(rr.data.embeds?.[0]?.title.includes("Song 6"), "/recentes other user public");
// GET /meta: strict id, CORS allowlist, oEmbed -> tracks catalog; profile `extra` carries settings songs.
{
  const O = { origin: "https://netottt.github.io" };
  const bad = await fetch(BASE + "/meta?v=../../evil", { headers: O });
  ok(bad.status === 400 && bad.headers.get("access-control-allow-origin") === O.origin, "/meta bad id 400 with CORS");
  ok((await fetch(BASE + "/meta")).status === 400, "/meta missing id 400");
  ok((await fetch(BASE + "/meta?v=metaOkSong12")).status === 400, "/meta 12-char id 400");
  const m = await fetch(BASE + "/meta?v=metaOkSong1", { headers: { origin: "http://127.0.0.1:5500" } });
  const mj = m.ok ? await m.json() : {};
  ok(m.status === 200 && mj.v === "metaOkSong1" && mj.title === "Fake Song" && mj.artist === "Fake Artist", "/meta oEmbed title/artist, Topic stripped");
  ok(m.headers.get("access-control-allow-origin") === "http://127.0.0.1:5500", "/meta CORS localhost");
  const evil = await fetch(BASE + "/meta?v=metaOkSong1", { headers: { origin: "https://evil.example" } });
  ok(evil.status === 200 && !evil.headers.get("access-control-allow-origin"), "/meta no CORS for foreign origin (cached hit)");
  ok((await fetch(BASE + "/meta?v=metaNoSong1")).status === 404, "/meta 404 when oEmbed fails");
  // a listen in a closed month (track 1 at 10:00 UTC, 3 days before this month): rolled up on the first view
  const d = new Date(), m0 = Math.floor(Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), 1) / 86400000);
  const closed = d.getUTCMonth() > 0;
  if (closed) sql(`INSERT INTO days (user_id, day, data, n) SELECT id, ${m0 - 3}, X'0000010258', 1 FROM users WHERE discord_id = '111'`);
  sql("INSERT OR IGNORE INTO tracks (vid, title, artist) VALUES ('extraSong01', 'Extra Title', 'Extra Artist')");
  sql("UPDATE users SET settings = json_object('mix', json_array('extraSong01', 'metaOkSong1', 'notInDb0001')) WHERE discord_id = '111'");
  const pj = await (await fetch(BASE + "/profile/111")).json();
  const ex = new Map((pj.extra || []).map((x) => [x.v, x]));
  if (closed) {
    const prev = d.getUTCMonth(); // last month's index among minutesByMonth
    ok(pj.year.minutesByMonth[prev - 1] > 0 && pj.year.plays === pj.month.plays + 1, "closed month counted from its rollup");
    let rows = "";
    try { rows = execSync(`npx wrangler d1 execute DB --local --persist-to ${process.env.PERSIST} --json --command "SELECT count(*) AS c FROM months"`, { encoding: "utf8" }); } catch {}
    ok(/"c":\s*([1-9])/.test(rows), "rollup row saved");
  }
  ok(ex.get("extraSong01")?.title === "Extra Title" && ex.get("extraSong01")?.artist === "Extra Artist", "profile extra from tracks table");
  ok(ex.get("metaOkSong1")?.title === "Fake Song" && !ex.has("notInDb0001"), "profile extra includes /meta catalog song, skips unknown");
}
{ const pj = await (await fetch(BASE + "/profile/111")).json();
  const day = Math.floor(pj.recent[0].ts / 86400);
  const dr = await fetch(BASE + `/profile/111/day/${day}`); const dj = dr.ok ? await dr.json() : {};
  ok(dr.status === 200 && dj.day === day && dj.plays.length > 0 && dj.plays.every((x, i, a) => !i || a[i - 1].ts <= x.ts) && dj.minutes > 0, "GET /profile/<id>/day/<n> lists that day in order");
  ok(dj.minutes === pj.year.minutesByDay[day - Math.floor(Date.UTC(new Date(pj.now * 1000).getUTCFullYear(), 0, 1) / 86400000)], "day minutes match the heatmap");
  const de = await (await fetch(BASE + `/profile/111/day/${day - 400}`)).json();
  ok(de.plays.length === 0 && de.minutes === 0, "day with no listens is empty");
  ok((await fetch(BASE + `/profile/222/day/${day}`)).status !== 200, "day of a private or missing profile refused");
  ok((await fetch(BASE + "/profile/111/day/abc")).status === 400 && (await fetch(BASE + `/profile/111/day/${day + 5}`)).status === 400, "bad or future day refused");
  ok((await fetch(BASE + `/profile/me/day/${day}`)).status === 401, "owner day needs a session"); }
{ const pj = await (await fetch(BASE + "/profile/111")).json();
  const day = Math.floor(pj.recent[0].ts / 86400);
  const one = await (await fetch(BASE + `/profile/111/day/${day}`)).json();
  const sj = await (await fetch(BASE + `/profile/111/days/${day - 30}/${day}`)).json();
  ok(sj.days.length > 0 && sj.days.every((d) => d.plays.length > 0) && JSON.stringify(sj.days.find((d) => d.day === day)) === JSON.stringify(one), "GET /profile/<id>/days/<a>/<b> matches single days, skips empty");
  ok((await fetch(BASE + `/profile/111/days/${day - 31}/${day}`)).status === 400 && (await fetch(BASE + `/profile/111/days/${day}/${day - 1}`)).status === 400, "span over 31 days or reversed refused");
  ok((await fetch(BASE + `/profile/222/days/${day - 3}/${day}`)).status !== 200, "span of a private or missing profile refused");
  ok((await fetch(BASE + `/profile/me/days/${day - 3}/${day}`)).status === 401, "owner span needs a session"); }
{ const pj = await (await fetch(BASE + "/profile/111")).json();
  const Y = new Date(pj.now * 1000).getUTCFullYear();
  const yr = await fetch(BASE + `/profile/111/year/${Y}`); const yj = yr.ok ? await yr.json() : {};
  ok(yr.status === 200 && JSON.stringify(yj.minutesByDay) === JSON.stringify(pj.year.minutesByDay), "GET /profile/<id>/year/<y> matches the profile map");
  ok((await fetch(BASE + `/profile/111/year/${Y + 1}`)).status === 400 && (await fetch(BASE + "/profile/111/year/1999")).status === 400, "future or pre-account year refused");
  ok((await fetch(BASE + `/profile/222/year/${Y}`)).status !== 200, "year of a private or missing profile refused");
  ok((await fetch(BASE + `/profile/me/year/${Y}`)).status === 401, "owner year needs a session"); }
{ const pr = await fetch(BASE + "/profile/111"); const pj = pr.ok ? await pr.json() : {}; console.log(pr.status, JSON.stringify(pj).slice(0,300)); ok(pr.status === 200 && pj.month.plays > 0 && pj.recent.length > 0 && pj.year.minutesByDay.length >= 365, "GET /profile public"); ok((await fetch(BASE + "/profile/222")).status !== 200, "GET /profile private or missing"); ok((await fetch(BASE + "/profile/99999999")).status === 404, "GET /profile not found"); }
{
  const h = await (await fetch(BASE + "/p/111")).text();
  ok(h.includes('property="og:title" content="u111 on YTune"') && h.includes("og:image") && h.includes("profile/?id=111"), "/p/<id> share page with og tags");
  const g = await (await fetch(BASE + "/p/222")).text();
  ok(g.includes('content="YTune profile"') && !g.includes("u222"), "/p/<id> private shows generic preview");
  ok((await fetch(BASE + "/p/<script>")).status === 200, "/p/ bad id is harmless");
  let r = await cmd("111", "profile", undefined, "en-US");
  ok(r.data.content.endsWith("/p/111") && r.data.flags === 0, "/profile shares a public link");
  r = await cmd("222", "profile", undefined, "en-US");
  ok(/private|not linked|link/.test(r.data.content) && r.data.flags !== 0, "/profile private or unlinked is ephemeral");
  // POST /recovery: new code from the app's token; the old one stops transferring
  ok((await post("/recovery", {})).status === 401, "/recovery needs the sync token");
  const rc = await (await post("/recovery", {}, auth(a.token))).json();
  ok(/^[2-9A-HJKMNP-Z]{4}-[2-9A-HJKMNP-Z]{4}-[2-9A-HJKMNP-Z]{4}$/.test(rc.recovery_code ?? ""), "/recovery returns a new code");
}
rr = await cmd("333", "recent");
ok(rr.data.content.includes("/vincular"), "/recentes not linked");
ok((await cmd("333", "recent", undefined, "en-US")).data.content.includes("/link"), "/recent replies in English for en-US");
ok((await cmd("333", "recent", undefined, "ja")).data.content.includes("/連携"), "/recent replies in Japanese for ja");

// daily cap: 1500/day (d=0 listens pass the time check)
let total = 3;
for (let seq = 3; seq < 40 && total < 1500; seq++) {
  const res = await (await post("/sync", { seq, listens: Array.from({ length: 50 }, (_, i) => listen(seq * 100 + i, 0)) }, auth(a.token))).json();
  total += res.accepted;
}
s = await (await post("/sync", { seq: 100, listens: [listen(9999, 0)] }, auth(a.token))).json();
ok(total === 1500 && s.accepted === 0, `sync daily cap (total=${total}, after=${s.accepted})`);

// transfer via old_token: user 111's history moves to discord 444
r = await post("/link", { code: await getCode("444"), old_token: a.token });
const t1 = await r.json();
ok(r.ok && t1.discord_id === "444" && t1.token, "/link transfer via old_token");
ok((await post("/sync", { seq: 200, listens: [] }, auth(a.token))).status === 401, "old token revoked after transfer");
rr = await cmd("444", "recent");
ok(rr.data.embeds?.[0]?.title.includes("Song"), "history follows the transfer");
ok((await cmd("111", "recent")).data.content.includes("/vincular"), "old discord account no longer linked");

// transfer onto an account with history -> 409
const cB = await getCode("555");
const b = await (await post("/link", { code: cB })).json();
await post("/sync", { seq: 1, listens: [listen(1)] }, auth(b.token));
ok((await post("/link", { code: await getCode("555"), old_token: t1.token })).status === 409, "transfer onto account with history rejected");

// local songs: kept by their tag hash, never linked to YouTube; untitled ones and bad keys dropped
const loc = (v, t) => ({ v, t, a: "Me", d: 0, ts: now() - 10 });
s = await (await post("/sync", { seq: 2, listens: [loc("~0123456789abcdef", "Local One"), loc("~0123456789abcdee", ""), loc("~bad", "X"), loc("~0123456789ABCDEF", "Y")] }, auth(b.token))).json();
ok(s.accepted === 1, `sync takes a tagged local song only (accepted=${s.accepted})`);
const le = (await cmd("555", "recent")).data.embeds?.[0];
ok(le && le.title.includes("Local One") && !le.url && !le.image && le.description.includes("Song 1"), "/recent local song: no YouTube link or thumbnail");

// recovery code transfer (555 -> 666), then /desvincular, /recuperacao, /apagar
r = await post("/link", { code: await getCode("666"), recovery: b.recovery_code });
const t2 = await r.json();
ok(r.ok && t2.discord_id === "666", "/link transfer via recovery code");
const rec = (await cmd("666", "recovery")).data.content;
ok(/[A-Z0-9]{4}-[A-Z0-9]{4}-[A-Z0-9]{4}/.test(rec) && rec.includes("substitui"), "/recuperacao regenerates");
const r7 = await (await post("/link", { code: await getCode("777"), recovery: b.recovery_code })).json();
ok(r7.discord_id === "777" && r7.recovery_code && !r7.transferred, "old recovery code no longer transfers (plain new link)");
ok((await cmd("666", "unlink", [{ name: "confirm", value: true }])).data.content.includes("desconectado"), "/desvincular");
ok((await post("/sync", { seq: 2, listens: [] }, auth(t2.token))).status === 401, "token revoked after /desvincular");
ok((await cmd("666", "delete", [{ name: "confirm", value: true }])).data.content.includes("apagados"), "/apagar");
ok((await cmd("666", "recent")).data.content.includes("/vincular"), "data gone after /apagar");

console.log(failed ? `\n${failed} e2e test(s) failed` : "\ne2e: all passed");
process.exit(failed ? 1 : 0);
