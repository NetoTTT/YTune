// Builds the static site into site/dist: copies the files and writes the app version
// (from src-tauri/tauri.conf.json, bumped on every release) into index.html.
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "dist");
const { version } = JSON.parse(readFileSync(join(here, "../src-tauri/tauri.conf.json"), "utf-8"));

rmSync(out, { recursive: true, force: true });
mkdirSync(out);
for (const p of ["art", "media", "badges", "YTuneBrush.woff2"]) cpSync(join(here, p), join(out, p), { recursive: true });
const html = readFileSync(join(here, "index.html"), "utf-8")
  .replaceAll("__APP_VERSION__", version)
  .replace(/<span class="ver">v[\d.]+<\/span>/g, `<span class="ver">v${version}</span>`);
writeFileSync(join(out, "index.html"), html);
console.log(`site built for v${version}`);
