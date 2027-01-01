// Unit tests for the pure helpers (Node 22.18+ strips the TS types natively).
import { signSession, verifySession, slideExp, newEditCode, EDIT_CODE_RE, SESSION_TTL, SESSION_MAX } from "../src/lib.ts";
import { VID_RE, LOCAL_RE, isLocal, oembedUrl, parseOembed, settingsVids } from "../src/lib.ts";
import { validTz, tzOffsetMin, aggregate, mergeAgg, parseAgg, monthKeyOfDay, longestStreak, localDayOf } from "../src/lib.ts";
import { isBlocked, blockedField } from "../src/moderation.ts";
import { signToken, verifyToken, pack, unpack, toBytes, newRecoveryCode, newLinkCode, formatLinkCode, normalizeCode, dayOf, minuteOf } from "../src/lib.ts";

let failed = 0;
const ok = (c, msg) => {
  console.log(`${c ? "ok  " : "FAIL"} ${msg}`);
  if (!c) failed++;
};

const tok = await signToken("k1", { u: 42, v: 3, iat: 1000 });
const p = await verifyToken("k1", tok);
ok(p && p.u === 42 && p.v === 3 && p.iat === 1000, "token round trip");
ok((await verifyToken("k2", tok)) === null, "token wrong key rejected");
const [body, sig] = tok.split(".");
const forged = Buffer.from(JSON.stringify({ u: 1, v: 3, iat: 1000 })).toString("base64url");
ok((await verifyToken("k1", `${forged}.${sig}`)) === null, "token tampered payload rejected");
ok((await verifyToken("k1", `${body}.${sig.slice(0, -2)}AA`)) === null, "token tampered signature rejected");
ok((await verifyToken("k1", "garbage")) === null && (await verifyToken("k1", "a.b.c")) === null, "token bad shape rejected");

const items = [{ track: 1, minute: 0 }, { track: 0xabcdef, minute: 1439 }, { track: 65536, minute: 720 }];
const packed = pack(items);
ok(packed.length === 15, "pack 5 bytes per listen");
ok(packed[0] === 0 && packed[2] === 1 && packed[5] === 0xab && packed[8] === 0x05 && packed[9] === 0x9f, "pack big-endian layout");
ok(JSON.stringify(unpack(packed)) === JSON.stringify(items), "unpack round trip");
ok(JSON.stringify(unpack(toBytes([...packed]))) === JSON.stringify(items), "unpack from D1 number[]");
const cat = new Uint8Array([...pack(items.slice(0, 1)), ...pack(items.slice(1))]);
ok(JSON.stringify(unpack(cat)) === JSON.stringify(items), "appended rows unpack in order");

ok(/^[2-9A-HJKMNP-Z]{4}-[2-9A-HJKMNP-Z]{4}-[2-9A-HJKMNP-Z]{4}$/.test(newRecoveryCode()), "recovery code format");
const lc = newLinkCode();
ok(/^[2-9A-HJKMNP-Z]{6}$/.test(lc) && formatLinkCode(lc)[3] === "-", "link code format");
ok(normalizeCode(" k7p-29q ") === "K7P29Q", "code normalize");
ok(dayOf(86400 * 5 + 61) === 5 && minuteOf(86400 * 5 + 61) === 1 && minuteOf(86400 * 6 - 1) === 1439, "day/minute math");

ok(VID_RE.test("dQw4w9WgXcQ") && !VID_RE.test("dQw4w9WgXc") && !VID_RE.test("../evil/xyz") && !VID_RE.test("dQw4w9WgXcQ&"), "VID_RE strict 11 chars");
ok(oembedUrl("dQw4w9WgXcQ") === "https://www.youtube.com/oembed?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3DdQw4w9WgXcQ&format=json", "oembedUrl only youtube watch");
ok(JSON.stringify(parseOembed({ title: " T ", author_name: "Band - Topic" })) === '{"title":"T","artist":"Band"}', "parseOembed strips Topic");
ok(parseOembed({ author_name: "x" }) === null && parseOembed(null) === null && parseOembed("x") === null, "parseOembed rejects bad bodies");
ok(JSON.stringify(settingsVids({ mix: ["aaaaaaaaaaa", "bad", "aaaaaaaaaaa"], pinned: "bbbbbbbbbbb", spot: 5, mixImg: "ccccccccccc" })) === '["aaaaaaaaaaa","bbbbbbbbbbb","ccccccccccc"]', "settingsVids dedup + valid only");

// time zones and month rollups
ok(validTz("America/Sao_Paulo") && validTz("UTC") && !validTz("Mars/Base") && !validTz("") && !validTz(5) && !validTz("a".repeat(65)), "validTz");
const jan = Date.UTC(2026, 0, 15, 12) / 1000, jul = Date.UTC(2026, 6, 15, 12) / 1000;
ok(tzOffsetMin("America/Sao_Paulo", jan) === -180 && tzOffsetMin("Asia/Tokyo", jan) === 540 && tzOffsetMin("Asia/Kolkata", jan) === 330, "tzOffsetMin fixed zones");
ok(tzOffsetMin("Europe/Berlin", jan) === 60 && tzOffsetMin("Europe/Berlin", jul) === 120, "tzOffsetMin follows DST");
const d0 = dayOf(jan);
const info = (k) => (k === 1 ? { dur: 240, artist: "A" } : { dur: 120, artist: "B" });
// 02:30 UTC = 23:30 the day before in Sao Paulo
const g = aggregate([{ track: 1, day: d0, minute: 150 }, { track: 2, day: d0, minute: 150 }, { track: 1, day: d0 + 1, minute: 600 }], info, "America/Sao_Paulo");
ok(g.n === 3 && g.s === 600 && g.p[1] === 2 && g.a.A === 480 && g.h[23] === 2 && g.h[7] === 1 && g.dm[d0 - 1] === 6 && !g.dm[d0] && g.dm[d0 + 1] === 4, "aggregate in owner's zone");
const m = mergeAgg([g, g]);
ok(m.n === 6 && m.p[1] === 4 && m.h[23] === 4 && m.dm[d0 - 1] === 12, "mergeAgg");
ok(JSON.stringify(parseAgg(JSON.stringify(g))) === JSON.stringify(g) && parseAgg("{}") === null && parseAgg("x") === null && parseAgg(null) === null, "parseAgg round trip and rejects");
ok(parseAgg(JSON.stringify({ ...g, v: undefined })) === null, "rollup of the older format is rebuilt");
ok(localDayOf(d0 * 86400 + 150 * 60, "America/Sao_Paulo") === d0 - 1 && localDayOf(d0 * 86400 + 150 * 60, "UTC") === d0 && localDayOf(d0 * 86400 + 23 * 3600, "Asia/Tokyo") === d0 + 1, "localDayOf");
ok(monthKeyOfDay(d0) === 202601 && monthKeyOfDay(dayOf(Date.UTC(2026, 11, 31) / 1000)) === 202612, "monthKeyOfDay");
ok(longestStreak([5, 6, 7, 9, 10, 6]) === 3 && longestStreak([]) === 0, "longestStreak");
ok(LOCAL_RE.test("~0123456789abcdef") && isLocal("~0123456789abcdef") && !isLocal("~0123456789ABCDEF") && !isLocal("dQw4w9WgXcQ") && !isLocal(undefined) && !VID_RE.test("~0123456789abcdef"), "local song keys");
ok(settingsVids({ pinned: "~0123456789abcdef", mix: ["~0123456789abcdef", "dQw4w9WgXcQ"] }).join() === "dQw4w9WgXcQ", "settings never point at local songs");

console.log(failed ? `\n${failed} unit test(s) failed` : "\nunit: all passed");
process.exit(failed ? 1 : 0);
