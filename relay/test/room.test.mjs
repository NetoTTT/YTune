// End-to-end test against a running relay (npm run dev in another terminal, or RELAY_URL).
// Node 22+ (global WebSocket).
const BASE = process.env.RELAY_URL ?? "http://127.0.0.1:8787";
const WS = BASE.replace(/^http/, "ws");
let failed = 0;
const ok = (c, msg) => {
  console.log(`${c ? "ok  " : "FAIL"} ${msg}`);
  if (!c) failed++;
};

function connect(code, role, name) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(`${WS}/room/${code}?role=${role}&name=${encodeURIComponent(name)}`);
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

host.ws.close();
await wait(400);
ok(guest.msgs.some((m) => m.t === "closed"), "guests told the room closed when the host left");
guest.ws.close();

console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
