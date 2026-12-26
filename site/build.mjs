// Builds the static site into site/dist: copies the files and writes the versions of both editions into index.html:
// YTune from apps/ytune/Cargo.toml (equal to its newest lite-v* tag) and YTune TUI from apps/ytune-tui/Cargo.toml
// (its newest tui-v* tag). news.json and news/ (the apps' "Novidades" window) are copied as they are. At runtime the page still checks the GitHub release list for anything newer.
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "dist");
// a Cargo.toml that isn't there yet (YTune TUI before it lands on main) falls back to the release lookup on the page
const cargoVersion = p => { try { return readFileSync(join(here, p), "utf-8").match(/^version\s*=\s*"([^"]+)"/m)[1]; } catch { return "0.1.0"; } };
const ytune = cargoVersion("../apps/ytune/Cargo.toml");
const tui = cargoVersion("../apps/ytune-tui/Cargo.toml");
// YTune Together for Android: versionName in its Gradle file (its newest android-v* tag)
const android = (() => { try { return readFileSync(join(here, "../apps/android/app/build.gradle.kts"), "utf-8").match(/versionName\s*=\s*"([^"]+)"/)[1]; } catch { return "0.1.0"; } })();

rmSync(out, { recursive: true, force: true });
mkdirSync(out);
for (const p of ["art", "media", "badges", "YTuneBrush.woff2", "relay.json", "news.json", "news", "changelog.html", "profile", "listen", "privacy", "contributors.json"]) cpSync(join(here, p), join(out, p), { recursive: true });
const html = readFileSync(join(here, "index.html"), "utf-8")
  .replaceAll("__YTUNE_VERSION__", ytune)
  .replaceAll("__TUI_VERSION__", tui)
  .replaceAll("__ANDROID_VERSION__", android)
  .replace(/<span class="ver">YTune<\/span>/g, `<span class="ver">YTune v${ytune}</span>`);
writeFileSync(join(out, "index.html"), html);
// the installer with the latest versions written in (no rate-limited GitHub API call)
writeFileSync(join(out, "install.sh"), readFileSync(join(here, "install.sh"), "utf-8").replaceAll("\r\n", "\n").replaceAll("__TUI_VERSION__", tui).replaceAll("__YTUNE_VERSION__", ytune));
console.log(`site built for YTune v${ytune}, YTune TUI v${tui}, YTune Together v${android}`);

// Crew section stats: commits, merged PRs and first contribution of each person in contributors.json,
// written to dist/contributors-stats.json so visitors never call the GitHub API. Needs GITHUB_TOKEN
// (the Pages workflow passes its own); without it the section shows the list without numbers.
const token = process.env.GITHUB_TOKEN;
if (token) {
  const repo = "NetoTTT/YTune";
  const gh = async path => {
    const r = await fetch(`https://api.github.com/${path}`, { headers: { authorization: `Bearer ${token}`, accept: "application/vnd.github+json", "user-agent": "ytune-site-build" } });
    if (!r.ok) throw new Error(`${path}: ${r.status}`);
    return r.json();
  };
  const stats = {};
  try {
    const people = JSON.parse(readFileSync(join(here, "contributors.json"), "utf-8")).people;
    const commits = new Map((await gh(`repos/${repo}/contributors?per_page=100`)).map(c => [c.login.toLowerCase(), c.contributions]));
    for (const p of people) {
      const q = encodeURIComponent(`repo:${repo} is:pr is:merged author:${p.login}`);
      const prs = await gh(`search/issues?q=${q}&sort=created&order=asc&per_page=1`);
      await new Promise(r => setTimeout(r, 2200)); // search API: 30 requests a minute
      const open = await gh(`search/issues?q=${encodeURIComponent(`repo:${repo} is:pr is:open author:${p.login}`)}&per_page=1`);
      stats[p.login] = { commits: commits.get(p.login.toLowerCase()) ?? 0, prs: prs.total_count, review: open.total_count, since: prs.items[0]?.created_at?.slice(0, 7) ?? null };
      await new Promise(r => setTimeout(r, 2200)); // search API: 30 requests a minute
    }
  } catch (e) {
    console.warn("contributors stats skipped:", e.message);
  }
  writeFileSync(join(out, "contributors-stats.json"), JSON.stringify({ updated: new Date().toISOString().slice(0, 10), stats }));
}
