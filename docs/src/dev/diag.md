# Diagnostic build

A diagnostic build is the normal YTune Lite / YTune TUI compiled with the `diag` cargo feature. It
writes detailed, privacy-redacted activity logs (login and cookie state, InnerTube requests, service
IPC, player link, page loads) so a tester can send a developer one zip that explains a bug such as
"the session drops after a while".

Normal builds carry the same writer and masking pass, but `ev!` compiles to nothing there: the
payload expressions are never evaluated and normal users run no extra code.

Release assets are named `DIAGNOSTIC-DO-NOT-INSTALL-*` and live in separate pre-releases
(`lite-v<ver>-diag`, `tui-v<ver>-diag`) that are never "Latest", never in `lite-updater/latest.json`
and never sent to the APT / pacman / Scoop channels. Only install one when a developer asks.

## Enabling, exporting, disabling

- Installing a diag build turns logging on: the first start creates `<data_dir>/diagnostic.json`
  with `enabled: true` (plus a random per-install salt for hashes, never exported).
- Switch: Settings (Lite: "Opções avançadas" > "Log de diagnóstico"; TUI: Settings rows), or the CLI:
  `ytune-lite diag on|off|status`, `ytune-tui diag on|off|status`. A change applies at the next start.
- Override for one run: `YTUNE_DIAG=0` or `YTUNE_DIAG=1` (beats the file).
- Export: Settings "Exportar log de diagnóstico", or `ytune-lite diag export` /
  `ytune-tui diag export [--out DIR]`. It writes `ytune-diag-<proc>-<YYYYMMDD-HHMM>.zip` to Downloads
  (data folder as fallback) with `logs/`, `legacy/`, redacted `settings/`, `info.json` and
  `redaction-report.txt`. Never read: `account.json`, cookies, the WebView profile, updater keys.
- Leaving diagnostic mode: `diag off`, or install the normal release of the same version (it keeps
  the login and the data folder; its `ev!` calls are compiled out).
- Diag builds do not update themselves: the Lite update check answers "Versão de diagnóstico:
  atualize manualmente", the TUI never offers an update and `ytune-tui update` explains why. Moving a
  tester to a newer diag build is a manual download from the next `*-diag` pre-release.

## Log format

- One file set per process in `<data_dir>/logs`: `<proc>-<pid>.<n>.log`, segments of 4 MiB, the
  older ones gzipped (6 kept), total capped by `max_mb` (default 50) in `diagnostic.json`.
- One JSON object per line, at most 2048 bytes (longer lines are cut and marked). Schema version
  `SCHEMA` (crates/ytune-core/src/diag/mod.rs), written in `diag-start`.
- Common fields: `t` (time), `ev` (event name), `proc`, `pid`, plus the event payload.
- The writer runs on its own thread behind a byte-bounded queue (1 MiB) and a small priority queue
  (256 KiB) for the critical events (`diag-start`, `svc-login-change`, `it-auth-state`,
  `it-auth-mismatch`, `svc-set-cookies`, `panic`). Losses are reported with `diag-lost`.

## Privacy and redaction

Never logged: cookie values, auth headers, SAPISID / SID / HSID / SSID / APISID / `__Secure-*` /
LOGIN_INFO / SIDCC values, tokens, ytcfg secrets (INNERTUBE_API_KEY, raw VISITOR_DATA,
DELEGATED_SESSION_ID, ID_TOKEN), account names, Discord ids, local file paths, search text.

Helpers (crates/ytune-core/src/diag/redact.rs): `h8` (salted 8-char hash), `token` (length +
hash), `cookie_summary` (names present and counts only), `path` (no user folder), `browse_id`
(system ids such as FE*, LM, VLLM, RDCLAK*, MPRE* clear; user playlists and UC channel ids
hashed), `url_lite`, `arg_names`, `hashed_path`.

Masking pass details: the display keys `title`, `name`, `artist(s)`, `author`, `channel`, `owner`,
`subtitle`, `album`, `playlist_title`, `page_title` become `h:<h8>` (artist/author/channel are
included because on user uploads and user playlists they are the account name); only the explicit
`--log` test driver keeps them clear. `file` / `filename` / `file_path` / `local_file` values are
always `[path:<h8>].ext`. Paths under the data folder or home become `%DATA%` / `~` (matched
case-insensitively for Windows paths); any other absolute path (`C:\`, `\server`, `/a/b`)
becomes `[path:<h8>].ext`. Toasts log the msgid and length, never the rendered text. Every line also goes through
`mask_value` / `mask_str` (denied keys and secret-looking strings), and the export masks plain
`.log` files again.

## Sampling

Decided before any payload is built (`diag_every!` / `Sampler`, a per-call-site atomic timestamp,
no lock): service `time` / `now` / `queue` broadcasts and polling IPC commands once a minute per
kind; TUI `tui-remote` for `time` / `now` / `queue` the same; `Dedup` drops repeats of an unchanged
state. Heartbeats: 5 min (Lite, TUI), 10 min (service).

## Event catalog

One row per event, with the emitting file (no line numbers, they rot). `tools/check_diag.py` diffs
this table against the source in both directions.

| Event | File | Fields |
|---|---|---|
| `diag-start` | crates/ytune-core/src/log.rs | proc, version, flavor, os/arch, pid, schema, flag source |
| `diag-lost` | crates/ytune-core/src/log.rs | lines dropped while the queue was full |
| `diag-heartbeat` | apps/ytune/src/app/diag.rs, apps/ytune-tui/src/diag.rs, crates/ytune-service/src/queue_session.rs | uptime, per-process snapshot, dropped/suppressed counters |
| `diag-switch` | apps/ytune/src/app/prefs.rs, apps/ytune-tui/src/app/settings.rs | on |
| `diag-export` | crates/ytune-core/src/diag/export.rs | proc (logged and flushed before zipping) |
| `diag-export-done` | crates/ytune-core/src/diag/export.rs | files, bytes, mask count |
| `update-check` | crates/ytune-core/src/updater.rs | feed host, status, versions, newer, err |
| `update-install` | crates/ytune-core/src/updater.rs | stage, bytes, signature ok, result |
| `it-req` | crates/ytune-core/src/innertube/diagx.rs | req_id, parent, endpoint, kind, client, auth mode, cookie count, jar_gen, status, ms, bytes, err kind, loggedIn |
| `it-auth-state` | crates/ytune-core/src/innertube/diagx.rs | auth cookie names present, auth header built, sapisid h8, jar_gen (on change) |
| `it-auth-mismatch` | crates/ytune-core/src/innertube/diagx.rs | req_id, endpoint, status, logged_in (auth sent but not logged in, or 401/403) |
| `it-empty` | crates/ytune-core/src/innertube/diagx.rs | kind, browse id (hashed when user-owned), shelves, items, top-level keys |
| `it-account` | crates/ytune-core/src/innertube/diagx.rs | ok, status, loggedIn, header found, name present/len, ms |
| `it-cfg-change` | crates/ytune-core/src/innertube/diagx.rs | field, old/new (visitor data hashed), source |
| `it-continuation` | crates/ytune-core/src/innertube/diagx.rs | endpoint, page, token len+hash, items, has_next, stop reason |
| `svc-spawn` | crates/ytune-service/src/client.rs | who spawned the service, result |
| `svc-sub` | crates/ytune-service/src/server.rs | subscriber connect/disconnect, counts |
| `svc-ipc` | crates/ytune-service/src/server.rs | cmd, allow-listed scalar args, ok, ms (polling commands sampled) |
| `svc-handover` | crates/ytune-service/src/queue_session.rs | old/new host, reason |
| `svc-login-change` | crates/ytune-service/src/queue_session.rs | logged before/after, source |
| `svc-set-cookies` | crates/ytune-service/src/queue_session.rs | sender, cookie summary, changed |
| `svc-get-cookies` | crates/ytune-service/src/queue_session.rs | requester, cookie summary |
| `svc-cookies-read` | crates/ytune-service/src/queue_session.rs | source, cookie summary |
| `svc-fetch` | crates/ytune-service/src/queue_session.rs | Fetch kind, gen, ok, counts, ms |
| `svc-player` | crates/ytune-service/src/queue_session.rs | player state transitions |
| `lite-cookies-apply` | apps/ytune/src/app/diag.rs | caller, cookie summary |
| `lite-cookie-refresh` | apps/ytune/src/app/diag.rs | trigger (yt-ready), summary |
| `lite-probe` | apps/ytune/src/app/diag.rs | logged-in probe result |
| `lite-account` | apps/ytune/src/app/diag.rs | ok, name present |
| `lite-service-session` | apps/ytune/src/app/diag.rs | session fields that changed |
| `lite-service-ev` | apps/ytune/src/app/diag.rs | allow-listed mirror of service events |
| `lite-page` | apps/ytune/src/app/diag.rs | page/library/home load, req_id, counts |
| `lite-link` | apps/ytune/src/app/diag.rs | spawn, hello, gone, relink, fallback |
| `lite-webview` | apps/ytune/src/app/diag.rs | process-failed, recover |
| `lite-bridge-error` | apps/ytune/src/app/diag.rs | ev, is_want, code, has_id |
| `lite-update` | apps/ytune/src/app/diag.rs | stage, redacted path |
| `tui-mode` | apps/ytune-tui/src/diag.rs | mode (local / remote / headless) |
| `tui-remote` | apps/ytune-tui/src/diag.rs | service event name, allow-listed payload (time/now/queue sampled) |
| `tui-cookies-apply` | apps/ytune-tui/src/diag.rs | source, summary, guard skip, service tag |
| `tui-cookies-reask` | apps/ytune-tui/src/diag.rs | since_last_s, logged |
| `tui-set-cookies` | apps/ytune-tui/src/diag.rs | cookie summary sent to the service |
| `tui-ytcfg` | apps/ytune-tui/src/diag.rs | client_version present, visitor present |
| `tui-fetch` | apps/ytune-tui/src/diag.rs | Req kind, req_id, ok, counts |
| `tui-account` | apps/ytune-tui/src/diag.rs | ok, name present |
| `tui-navplaylists` | apps/ytune-tui/src/diag.rs | ok, count |
| `tui-library` | apps/ytune-tui/src/diag.rs | tab, ok, count |
| `tui-page-retry` | apps/ytune-tui/src/diag.rs | seq, what, retry_in_ms |
| `tui-screen` | apps/ytune-tui/src/diag.rs | from, to |
| `tui-toast` | apps/ytune-tui/src/diag.rs | msgid, len (never the text) |

## Coverage

Every background request kind and which event logs it. A new variant must be added here.

- TUI `Req` (apps/ytune-tui/src/app/mod.rs), all through `tui-fetch` (InnerTube calls inside add
  `it-req` with the same req_id): `Req::Home`, `Req::Search` (no query text), `Req::Suggest` (no
  query text), `Req::Page`, `Req::Library` (+ `tui-library`), `Req::Radio`, `Req::List`,
  `Req::More`, `Req::ListMore`, `Req::Lyrics`, `Req::Rating`, `Req::Rate`, `Req::Account`
  (+ `tui-account`), `Req::NavPlaylists` (+ `tui-navplaylists`), `Req::PlayQuery` (no query text).
- Service `Fetch` (crates/ytune-service/src/queue_session.rs), all through `svc-fetch`:
  `Fetch::Radio`, `Fetch::List`, `Fetch::Query` (no query text), `Fetch::More`, `Fetch::Rate`,
  `Fetch::Rating`, `Fetch::Account`, `Fetch::Badge` (no URL), `Fetch::PickList`, `Fetch::Liked`,
  `Fetch::Ai`, `Fetch::SaveOptions`, `Fetch::Save` (counts only, no titles).
- Service IPC commands and events: all through the `svc-ipc` / `tui-remote` / `lite-service-ev`
  choke points; only allow-listed argument names are logged.

## Checklist for new features

1. New InnerTube endpoint: go through `call_q` or a helper that starts `diagx::Req`; never build
   ureq requests ad hoc (check_diag fails on an agent call without `diagx::Req::start`).
2. New IPC command, Remote event or Fetch / Req kind: covered by the choke points; add safe argument
   names to the allow-list and the variant to "Coverage" above.
3. New state touching login, cookies, player or link: add an on-change event and a catalog row.
4. New user data in a payload: pick a redaction helper (`h8`, `token`, `cookie_summary`, `path`,
   `browse_id`, counts). Never log the value itself.
5. New hot event: add a sampling rule (`diag_every!` before building the payload).
6. Expensive payload work belongs inside `ev!(...)`, so normal builds never run it.
7. Run `python tools/check_diag.py` and `cargo check --features diag`.

PR checkbox: "Diagnostics: events added/updated in docs/DIAG.md".

## Building

- Local type check: `cargo check -p ytune-core -p ytune-service -p ytune-tui -p ytune-lite --features diag`
  (and without `--features diag`; both must compile).
- Lint: `python tools/check_diag.py` (event catalog, coverage, InnerTube wrapper, raw risky fields;
  mark a provably safe line with `// diag-ok: <reason>`).
- Release: pushing `lite-v<ver>` / `tui-v<ver>` runs `publish-lite.yml` / `publish-tui.yml`; each has a
  `diag` matrix leg that builds the same commit with `--features diag` and publishes
  `lite-v<ver>-diag` / `tui-v<ver>-diag` as pre-releases (`--prerelease --latest=false`). The diag
  legs skip signing, `latest.json`, `lite-updater`, the .deb of the TUI and the channel dispatches.
- Dry run: `gh workflow run publish-lite.yml --ref <branch> -f dry_run=true` (same for
  `publish-tui.yml`) builds both flavors and uploads them as workflow artifacts only.

## Reading logs

```sh
zcat -f logs/*.log* | jq -c 'select(.ev=="it-auth-mismatch" or .ev=="svc-login-change")'
zcat -f logs/*.log* | jq -c 'select(.ev=="it-req") | [.t,.endpoint,.status,.loggedIn,.cookie_count]'
zcat -f logs/*.log* | jq -r '.ev' | sort | uniq -c | sort -rn
```
