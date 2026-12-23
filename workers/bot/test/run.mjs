// Test runner: unit tests, then a local `wrangler dev` (fresh local D1, test Ed25519 key in
// the gitignored .dev.vars) and the end-to-end tests against it.
import { spawn, spawnSync, execSync } from "node:child_process";
import { generateKeyPairSync, randomBytes } from "node:crypto";
import { writeFileSync, rmSync } from "node:fs";

const PORT = 8788;
const PERSIST = ".wrangler/test-state";
const run = (f, env = {}) => spawnSync(process.execPath, [f], { stdio: "inherit", env: { ...process.env, ...env } }).status;

if (run("test/unit.test.mjs") !== 0) process.exit(1);

const { publicKey, privateKey } = generateKeyPairSync("ed25519");
const pub = Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url").toString("hex");
const admin = randomBytes(16).toString("hex");
writeFileSync(".dev.vars", `DISCORD_PUBLIC_KEY=${pub}\nSYNC_KEY=${randomBytes(32).toString("hex")}\nADMIN_KEY=${admin}\n`);
writeFileSync("test/.testkey.json", JSON.stringify(privateKey.export({ format: "jwk" })));
rmSync(PERSIST, { recursive: true, force: true });

const dev = spawn("npx", ["wrangler", "dev", "--local", "--port", String(PORT), "--persist-to", PERSIST], { shell: true, stdio: "ignore" });
const stop = () => {
  try {
    if (process.platform === "win32") execSync(`taskkill /pid ${dev.pid} /T /F`, { stdio: "ignore" });
    else dev.kill();
  } catch {}
};
const base = `http://127.0.0.1:${PORT}`;
let up = false;
for (let i = 0; i < 60 && !up; i++) {
  await new Promise((r) => setTimeout(r, 1000));
  up = await fetch(base + "/").then((r) => r.ok, () => false);
}
if (!up) {
  console.log("FAIL wrangler dev did not start");
  stop();
  process.exit(1);
}
const code = run("test/bot.test.mjs", { BOT_URL: base, ADMIN_KEY: admin, PERSIST });
stop();
process.exit(code ?? 1);
