// End-to-end test against a running relay (npm run dev in another terminal, or RELAY_URL).
// Node 22+ (global WebSocket).
const BASE = process.env.RELAY_URL ?? "http://127.0.0.1:8787";
const WS = BASE.replace(/^http/, "ws");
let failed = 0;
const ok = (c, msg) => {
  console.log(`${c ? "ok  " : "FAIL"} ${msg}`);
  if (!c) failed++;
};

function connect(code, role, name, key) {
  return new Promise((resolve, reject) => {
    const k = key ? `&key=${key}` : "";
    const ws = new WebSocket(`${WS}/room/${code}?role=${role}&name=${encodeURIComponent(name)}${k}`);
    const msgs = [];
    ws.onmessage = (e) => msgs.push(JSON.parse(e.data));
    ws.onopen = () => resolve({ ws, msgs });
    ws.onerror = () => reject(new Error(`${role} could not connect`));
  });
}
/** true when the relay accepts the socket, false when it refuses it */
function opens(code, role) {
  return new Promise((resolve) => {
    const ws = new WebSocket(`${WS}/room/${code}?role=${role}&name=x`);
    ws.onopen = () => {
      ws.close();
      resolve(true);
    };
    ws.onerror = () => resolve(false);
  });
}
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const last = (msgs, t) => [...msgs].reverse().find((m) => m.t === t);

const health = await fetch(BASE + "/health");
ok(health.ok, "health");

const { code } = await (await fetch(BASE + "/room", { method: "POST" })).json();
ok(/^[A-Z2-9]{6}$/.test(code), `room code ${code}`);

// a guest cannot open a room that does not exist
ok(!(await opens(code, "guest")), "guest on a room that does not exist is refused");

const host = await connect(code, "host", "Neto");
await wait(200);
ok(last(host.msgs, "hello")?.host === true, "host hello");
ok(last(host.msgs, "hello")?.v === 6, "hello v6");

const st = { t: "state", vid: "dQw4w9WgXcQ", pos: 42.5, playing: true, title: "Song", artist: "Artist", evil: "<script>" };
host.ws.send(JSON.stringify(st));
await wait(200);

const guest = await connect(code, "guest", "Ana");
await wait(300);
const g = last(guest.msgs, "state");
ok(g?.vid === st.vid && g?.pos === 42.5 && g?.playing === true && typeof g?.rt === "number", "guest gets the current state on join, stamped with relay time");
ok(g && !("evil" in g), "unknown fields are dropped");
ok(last(guest.msgs, "members")?.list?.length === 2, "members list has host and guest");

// a guest cannot drive playback
guest.ws.send(JSON.stringify({ ...st, vid: "aaaaaaaaaaa" }));
await wait(200);
ok(!host.msgs.some((m) => m.t === "state" && m.vid === "aaaaaaaaaaa"), "guest state is ignored");

// a second host is refused while one is connected
ok(!(await opens(code, "host")), "a second host is refused");

// host changes track: guest follows
host.ws.send(JSON.stringify({ t: "state", vid: "9bZkp7q19f0", pos: 0, playing: true }));
await wait(300);
ok(last(guest.msgs, "state")?.vid === "9bZkp7q19f0", "guest follows a track change");

// suggestion goes to the host only
guest.ws.send(JSON.stringify({ t: "suggest", vid: "kJQP7kiw5Fk", title: "Despacito" }));
await wait(300);
ok(last(host.msgs, "suggest")?.from === "Ana", "host receives the guest's suggestion");

// clock sync
guest.ws.send(JSON.stringify({ t: "sync", at: 123 }));
await wait(200);
ok(last(guest.msgs, "sync")?.at === 123 && typeof last(guest.msgs, "sync")?.now === "number", "sync echoes the client's time with relay time");

// heartbeat answered by the runtime (auto-response)
guest.ws.send('{"t":"ping"}');
await wait(200);
ok(guest.msgs.some((m) => m.t === "pong"), "ping gets an automatic pong");

// ---- v2: room settings, shared queue, suggestions list ----
ok(last(guest.msgs, "room")?.mode === "host" && last(guest.msgs, "room")?.accept_sends === true, "guest gets the default room settings on join");
ok(Array.isArray(last(guest.msgs, "queue")?.list), "guest gets the room queue on join");
ok(last(guest.msgs, "suggestions")?.list?.some((e) => e.vid === "kJQP7kiw5Fk" && e.from === "Ana"), "suggestions list is visible to everyone, with sender");

// guest cannot change settings
guest.ws.send(JSON.stringify({ t: "room", mode: "requests" }));
await wait(200);
ok(!guest.msgs.some((m) => m.t === "room" && m.mode === "requests"), "guest cannot change room settings");

// host dismisses the suggestion
const sid = last(host.msgs, "suggest")?.id;
host.ws.send(JSON.stringify({ t: "sugg_op", op: "dismiss", id: sid }));
await wait(200);
ok(last(guest.msgs, "suggestions")?.list?.length === 0, "host dismisses a suggestion, everyone sees it");

// auto_play: suggestion goes straight to the host, not listed
host.ws.send(JSON.stringify({ t: "room", auto_play: true }));
await wait(200);
ok(last(guest.msgs, "room")?.auto_play === true, "settings broadcast to everyone");
guest.ws.send(JSON.stringify({ t: "send", vid: "OPf0YbXqDm0", title: "Uptown" }));
await wait(200);
ok(last(host.msgs, "suggest")?.auto === true && last(host.msgs, "suggest")?.vid === "OPf0YbXqDm0", "auto_play suggestion reaches the host marked auto");

// sends off: refused
host.ws.send(JSON.stringify({ t: "room", mode: "requests", accept_sends: false, auto_play: false }));
await wait(200);
guest.ws.send(JSON.stringify({ t: "send", vid: "aaaaaaaaaaa" }));
await wait(200);
ok(last(guest.msgs, "refused")?.why === "sends off", "send refused when the room does not accept sends");
ok(!(last(guest.msgs, "queue")?.list ?? []).length, "queue unchanged after a refused send");

// requests mode: arrival order, from host and guests
host.ws.send(JSON.stringify({ t: "room", accept_sends: true }));
await wait(200);
guest.ws.send(JSON.stringify({ t: "send", vid: "AAAAAAAAAA1", title: "one", thumb: "https://evil.example.com/x.jpg" }));
await wait(150);
host.ws.send(JSON.stringify({ t: "send", vid: "AAAAAAAAAA2", title: "two", thumb: "https://i.ytimg.com/vi/x/a.jpg" }));
await wait(150);
guest.ws.send(JSON.stringify({ t: "send", vid: "AAAAAAAAAA3", title: "three" }));
await wait(300);
let q = last(guest.msgs, "queue")?.list ?? [];
ok(q.map((e) => e.vid).join() === "AAAAAAAAAA1,AAAAAAAAAA2,AAAAAAAAAA3", "requests queue keeps arrival order");
ok(q[0]?.from === "Ana" && q[1]?.from === "Neto", "queue entries carry the sender name");
ok(q[0] && !("thumb" in q[0]) && q[1]?.thumb?.startsWith("https://i.ytimg.com/"), "thumb host allowlist applies to sends");
ok(JSON.stringify(last(host.msgs, "queue")?.list) === JSON.stringify(q), "queue broadcast to the host too");

// only the host edits the queue
guest.ws.send(JSON.stringify({ t: "queue_op", op: "clear" }));
await wait(200);
ok((last(guest.msgs, "queue")?.list ?? []).length === 3, "guest cannot edit the queue");
host.ws.send(JSON.stringify({ t: "queue_op", op: "move", id: q[2].id, to: 0 }));
await wait(200);
q = last(guest.msgs, "queue").list;
ok(q.map((e) => e.vid).join() === "AAAAAAAAAA3,AAAAAAAAAA1,AAAAAAAAAA2", "host moves an entry");
host.ws.send(JSON.stringify({ t: "queue_op", op: "pop", id: q[0].id }));
await wait(200);
host.ws.send(JSON.stringify({ t: "queue_op", op: "remove", id: q[2].id }));
await wait(200);
ok(last(guest.msgs, "queue").list.map((e) => e.vid).join() === "AAAAAAAAAA1", "host pops the head and removes an entry");

// a new guest gets the queue and the settings on join
const guest2 = await connect(code, "guest", "Bia");
await wait(300);
ok(last(guest2.msgs, "queue")?.list?.[0]?.vid === "AAAAAAAAAA1", "queue survives a guest join and is sent on join");
ok(last(guest2.msgs, "room")?.mode === "requests", "new guest gets the current settings");

// per-member pending cap
for (let i = 0; i < 12; i++) guest2.ws.send(JSON.stringify({ t: "send", vid: "BBBBBBBBBB" + (i % 10) }));
await wait(500);
ok(last(guest2.msgs, "queue").list.filter((e) => e.from === "Bia").length === 10, "at most 10 pending entries per member");
ok(last(guest2.msgs, "refused")?.why === "too many pending", "extra sends refused");
guest2.ws.close();
await wait(200);

// ---- v3: host's upcoming list, temporary DJ, control messages ----
const small = [1, 2, 3].map((i) => ({ vid: "UUUUUUUUUU" + i, title: "Up " + i, artist: "A", dur: 180 }));
host.ws.send(JSON.stringify({ t: "upcoming", list: small }));
await wait(250);
ok(last(guest.msgs, "upcoming")?.list?.map((e) => e.vid).join() === small.map((e) => e.vid).join(), "upcoming broadcast to guests");
const before = guest.msgs.filter((m) => m.t === "upcoming").length;
host.ws.send(JSON.stringify({ t: "upcoming", list: small }));
await wait(200);
ok(guest.msgs.filter((m) => m.t === "upcoming").length === before, "an unchanged upcoming list is not broadcast again");
ok(!("cur" in last(guest.msgs, "upcoming")), "a v3 list carries no cur");
// a long list (beyond the 2 KB attachment): stored, still sent on join; capped at 31 (v4 window)
const big = Array.from({ length: 35 }, (_, i) => ({ vid: "VVVVVVVVV" + String(i).padStart(2, "0"), title: "x".repeat(150), artist: "y".repeat(50), thumb: "https://i.ytimg.com/vi/abc/hqdefault.jpg", dur: 200 }));
host.ws.send(JSON.stringify({ t: "upcoming", list: big }));
await wait(300);
ok(last(guest.msgs, "upcoming")?.list?.length === 31, "upcoming capped at 31 items, larger than 2 KB from the host");
ok(last(guest.msgs, "upcoming")?.list?.[0]?.title?.length === 100, "upcoming titles trimmed");
const dj = await connect(code, "guest", "Caio");
await wait(300);
ok(last(dj.msgs, "upcoming")?.list?.length === 31, "upcoming sent on join (stored list)");
// v4 window: cur / at kept (stored with a big list, then in the attachment with a small one)
host.ws.send(JSON.stringify({ t: "upcoming", list: big.slice(0, 31), cur: 10, at: 4 }));
await wait(300);
ok(last(guest.msgs, "upcoming")?.cur === 10 && last(guest.msgs, "upcoming")?.at === 4, "window cur / at broadcast");
const w1 = await connect(code, "guest", "Eva");
await wait(300);
ok(last(w1.msgs, "upcoming")?.cur === 10 && last(w1.msgs, "upcoming")?.at === 4, "window cur / at sent on join (stored)");
w1.ws.close();
host.ws.send(JSON.stringify({ t: "upcoming", list: small, cur: 1, at: 7 }));
await wait(250);
ok(last(guest.msgs, "upcoming")?.cur === 1 && last(guest.msgs, "upcoming")?.at === 7, "a cur change alone is broadcast");
// v5: who added a host queue item survives in the window; a malformed sender is dropped
host.ws.send(JSON.stringify({ t: "upcoming", list: [{ ...small[0], by: "abc-123", from: "Z".repeat(40) }, { ...small[1], by: "bad id!", from: "X" }, small[2]], cur: 1, at: 7 }));
await wait(250);
{
  const l = last(guest.msgs, "upcoming")?.list ?? [];
  ok(l[0]?.by === "abc-123" && l[0]?.from?.length === 32, "upcoming keeps a valid by / from (name trimmed)");
  ok(!("by" in (l[1] ?? {})) && !("from" in (l[1] ?? {})), "upcoming drops an invalid sender");
}
const w2 = await connect(code, "guest", "Fabi");
await wait(300);
ok(last(w2.msgs, "upcoming")?.cur === 1 && last(w2.msgs, "upcoming")?.list?.length === 3, "window sent on join (attachment)");
w2.ws.close();
host.ws.send(JSON.stringify({ t: "upcoming", list: small, cur: 9, at: -1 }));
await wait(250);
ok(!("cur" in last(guest.msgs, "upcoming")), "a cur out of the list is dropped");
host.ws.send(JSON.stringify({ t: "upcoming", list: small }));
await wait(200);
const late = await connect(code, "guest", "Duda");
await wait(300);
ok(last(late.msgs, "upcoming")?.list?.length === 3, "upcoming sent on join (attachment)");
late.ws.close();
// a guest's upcoming is ignored
dj.ws.send(JSON.stringify({ t: "upcoming", list: [] }));
await wait(200);
ok(last(guest.msgs, "upcoming")?.list?.length === 3, "only the host shares an upcoming list");

const djId = last(dj.msgs, "hello").id;
dj.ws.send(JSON.stringify({ t: "ctl", op: "next" }));
await wait(200);
ok(!host.msgs.some((m) => m.t === "ctl"), "ctl from a non-DJ is not forwarded");
ok(last(dj.msgs, "refused")?.what === "ctl", "non-DJ ctl refused");
guest.ws.send(JSON.stringify({ t: "role", id: djId, dj: true }));
await wait(200);
ok(!last(dj.msgs, "members").list.some((m) => m.dj), "only the host grants DJ");
host.ws.send(JSON.stringify({ t: "role", id: djId, dj: true }));
await wait(250);
ok(last(guest.msgs, "members")?.list?.find((m) => m.id === djId)?.dj === true, "members list marks the DJ");
dj.ws.send(JSON.stringify({ t: "ctl", op: "next" }));
dj.ws.send(JSON.stringify({ t: "ctl", op: "add", vid: "DDDDDDDDDD1", title: "Dj song", evil: 1, next: true }));
dj.ws.send(JSON.stringify({ t: "ctl", op: "queue_op", qop: "move", id: "abc", to: 2 }));
dj.ws.send(JSON.stringify({ t: "ctl", op: "rm -rf" }));
dj.ws.send(JSON.stringify({ t: "ctl", op: "jump", vid: "UUUUUUUUUU2", evil: 1 }));
dj.ws.send(JSON.stringify({ t: "ctl", op: "jump", vid: "UUUUUUUUUU3", id: "ab12cd34" }));
dj.ws.send(JSON.stringify({ t: "ctl", op: "jump", vid: "short" }));
dj.ws.send(JSON.stringify({ t: "ctl", op: "jump", vid: "UUUUUUUUUU3", id: "<bad id>" }));
dj.ws.send(JSON.stringify({ t: "ctl", op: "seek", pos: 95.5 }));
dj.ws.send(JSON.stringify({ t: "ctl", op: "seek", pos: -3 }));
dj.ws.send(JSON.stringify({ t: "ctl", op: "seek", pos: "10" }));
await wait(300);
const ctl = host.msgs.filter((m) => m.t === "ctl");
ok(ctl.map((m) => m.op).join() === "next,add,queue_op,jump,jump,seek", "DJ ctl forwarded to the host (unknown ops, bad jumps and bad seeks dropped)");
ok(ctl.find((m) => m.op === "seek")?.pos === 95.5, "v6: a DJ seek carries its position");
ok(ctl[3]?.vid === "UUUUUUUUUU2" && !("id" in ctl[3]) && !("evil" in ctl[3]), "ctl jump carries the vid");
ok(ctl[4]?.id === "ab12cd34" && ctl[4]?.by === djId, "ctl jump carries the entry id");
ok(ctl[0]?.by === djId && ctl[0]?.from === "Caio", "ctl carries the sender");
ok(ctl[1]?.vid === "DDDDDDDDDD1" && !("evil" in ctl[1]), "ctl add is a cleaned track");
ok(ctl[1]?.next === true, "ctl add carries play next");
ok(ctl[2]?.qop === "move" && ctl[2]?.to === 2, "ctl queue_op carries the queue op");
ok(!guest.msgs.some((m) => m.t === "ctl"), "ctl goes to the host only");
// a DJ sends past "sends off" in requests mode
host.ws.send(JSON.stringify({ t: "room", accept_sends: false }));
await wait(200);
dj.ws.send(JSON.stringify({ t: "send", vid: "DDDDDDDDDD2" }));
await wait(250);
ok(last(guest.msgs, "queue")?.list?.some((e) => e.vid === "DDDDDDDDDD2"), "a DJ adds to the room queue even with sends off");
host.ws.send(JSON.stringify({ t: "role", id: djId, dj: false }));
await wait(200);
ok(!last(dj.msgs, "members").list.some((m) => m.dj), "host revokes DJ");
dj.ws.send(JSON.stringify({ t: "ctl", op: "pause" }));
await wait(200);
dj.ws.send(JSON.stringify({ t: "ctl", op: "jump", vid: "UUUUUUUUUU2" }));
await wait(200);
ok(host.msgs.filter((m) => m.t === "ctl").length === 5, "revoked DJ ctl (jump too) not forwarded");
// granted again, then leaves: gone with the connection
host.ws.send(JSON.stringify({ t: "role", id: djId, dj: true }));
await wait(200);
dj.ws.close();
await wait(300);
ok(!last(guest.msgs, "members").list.some((m) => m.dj || m.id === djId), "DJ role ends when the member leaves");
const dj2 = await connect(code, "guest", "Caio");
await wait(300);
ok(!last(dj2.msgs, "members").list.some((m) => m.dj), "rejoining does not bring the DJ role back");
dj2.ws.close();

host.ws.close();
await wait(400);
ok(guest.msgs.some((m) => m.t === "closed"), "guests told the room closed when the host left");
guest.ws.close();

// v5: a host with a key that drops keeps its room for a while and gets it back
{
  const KEY = "abcdef0123456789abcdef0123456789";
  const { code: c2 } = await (await fetch(BASE + "/room", { method: "POST" })).json();
  const h1 = await connect(c2, "host", "Neto", KEY);
  await wait(200);
  h1.ws.send(JSON.stringify({ t: "send", vid: "dQw4w9WgXcQ", title: "Kept" }));
  const g2 = await connect(c2, "guest", "Ana");
  await wait(300);
  h1.ws.close();
  await wait(400);
  ok(g2.msgs.some((m) => m.t === "host_away") && !g2.msgs.some((m) => m.t === "closed"), "a keyed host dropping does not end the room");
  ok(!(await opens(c2, "host")), "another host cannot take a waiting room");
  const h2 = await connect(c2, "host", "Neto", KEY);
  await wait(400);
  ok(g2.msgs.some((m) => m.t === "host_back"), "guests told the host is back");
  ok(Array.isArray(last(h2.msgs, "queue")?.list), "the returning host gets the room lists");
  // the same host reconnecting over its own still-open socket replaces it
  const h3 = await connect(c2, "host", "Neto", KEY);
  await wait(400);
  ok(!g2.msgs.some((m) => m.t === "closed") && g2.ws.readyState === 1, "a host replacing its own socket keeps the room");
  h3.ws.close();
  h2.ws.close();
  g2.ws.close();
}

// v6: members say which YTune they run (one account may be on several apps at once)
{
  const { code: c4 } = await (await fetch(BASE + "/room", { method: "POST" })).json();
  const open = (role, name, app) => new Promise((res) => {
    const ws = new WebSocket(`${WS}/room/${c4}?role=${role}&name=${name}&app=${app}`);
    const msgs = [];
    ws.addEventListener("message", (e) => msgs.push(JSON.parse(e.data)));
    ws.addEventListener("open", () => res({ ws, msgs }));
  });
  const h = await open("host", "Neto", "lite");
  const a = await open("guest", "Neto", "android");
  const x = await open("guest", "Eve", "hacker");
  await wait(300);
  const list = last(h.msgs, "members")?.list ?? [];
  ok(list.find((m) => m.host)?.app === "lite" && list.find((m) => !m.host && m.name === "Neto")?.app === "android", "members carry the app");
  ok(list.find((m) => m.name === "Eve") && !("app" in list.find((m) => m.name === "Eve")), "an unknown app is dropped");
  for (const c of [h, a, x]) c.ws.close();
}

// v5: members share which of the room's songs they liked, and their photo
{
  const { code: c3 } = await (await fetch(BASE + "/room", { method: "POST" })).json();
  const h = await connect(c3, "host", "Neto");
  const g = await connect(c3, "guest", "Ana");
  await wait(300);
  // a big upcoming list first: the likes still fit (the list moves to storage)
  const up = Array.from({ length: 20 }, (_, i) => ({ vid: `u${String(i).padStart(10, "0")}`, title: "T".repeat(60), artist: "A".repeat(40) }));
  h.ws.send(JSON.stringify({ t: "upcoming", list: up }));
  await wait(200);
  const vids = Array.from({ length: 70 }, (_, i) => `v${String(i).padStart(10, "0")}`);
  h.ws.send(JSON.stringify({ t: "likes", vids: ["dQw4w9WgXcQ", "dQw4w9WgXcQ", "bad", 5, ...vids], photo: "https://lh3.googleusercontent.com/a/abc=s88-c" }));
  await wait(300);
  const me = (msgs, name) => last(msgs, "members")?.list?.find((m) => m.name === name);
  const hl = me(g.msgs, "Neto");
  ok(hl?.likes?.[0] === "dQw4w9WgXcQ" && hl.likes.length === 60 && !hl.likes.includes("bad"), "likes broadcast: valid, deduped, capped at 60");
  ok(hl?.photo === "https://lh3.googleusercontent.com/a/abc=s88-c", "a Google photo is kept");
  g.ws.send(JSON.stringify({ t: "likes", vids: ["9bZkp7q19f0"], photo: "https://evil.example.com/a.png" }));
  await wait(300);
  const gl = me(h.msgs, "Ana");
  ok(gl?.likes?.[0] === "9bZkp7q19f0" && !("photo" in gl), "a photo off Google's hosts is dropped");
  g.ws.send(JSON.stringify({ t: "likes", vids: [], photo: "http://lh3.googleusercontent.com/a/x" }));
  await wait(300);
  const gc = me(h.msgs, "Ana");
  ok(gc && !("likes" in gc) && !("photo" in gc), "an empty list clears the likes; http photos are dropped");
  // the host's list survived the move and still reaches a new guest
  const g3 = await connect(c3, "guest", "Bia");
  await wait(300);
  ok(last(g3.msgs, "upcoming")?.list?.length === 20 && me(g3.msgs, "Neto")?.likes?.length === 60, "a joining guest gets the upcoming list and the likes");
  h.ws.close();
  g.ws.close();
  g3.ws.close();
}

console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
