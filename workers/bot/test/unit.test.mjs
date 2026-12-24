// Unit tests for the pure helpers (Node 22.18+ strips the TS types natively).
import { signSession, verifySession, slideExp, newEditCode, EDIT_CODE_RE, SESSION_TTL, SESSION_MAX } from "../src/lib.ts";
import { VID_RE, oembedUrl, parseOembed, settingsVids } from "../src/lib.ts";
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

console.log(failed ? `\n${failed} unit test(s) failed` : "\nunit: all passed");
process.exit(failed ? 1 : 0);
