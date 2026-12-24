// Fake YouTube oEmbed for the e2e run (GET /meta must not depend on reaching YouTube).
// Its own process: run.mjs blocks on spawnSync while the e2e tests run. Only "metaOkSong1" resolves;
// GET /hits lists every `url` the Worker asked for, so run.mjs can check nothing else was fetched.
import { createServer } from "node:http";

const hits = [];
createServer((q, res) => {
  const u = new URL(q.url, "http://x");
  if (u.pathname === "/hits") {
    res.writeHead(200, { "content-type": "application/json" });
    return res.end(JSON.stringify(hits));
  }
  hits.push(u.searchParams.get("url"));
  if (u.pathname === "/oembed" && u.searchParams.get("url") === "https://www.youtube.com/watch?v=metaOkSong1") {
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify({ title: "Fake Song", author_name: "Fake Artist - Topic" }));
  } else {
    res.writeHead(404);
    res.end();
  }
}).listen(Number(process.argv[2]), "127.0.0.1");
