# ytune-bot

Discord bot for YTune on a Cloudflare Worker (HTTP interactions, no gateway) plus the small
JSON API the app uses to upload listens. The app only talks to this Worker; it never reads
Discord files or tokens and never calls the Discord API.

## What it stores (D1)

- `users`: internal id, Discord user id and display name, public flag, token version,
  sync bookkeeping (last seq/time, daily count) and the SHA-256 hash of the recovery code.
  History is keyed by the internal id, so a Discord account can be swapped.
- `tracks`: shared catalog of YouTube video id, title, artist, duration.
- `days`: one row per user per UTC day, 5 bytes per listen (3-byte track id + 2-byte minute of day).
- `months`: reserved for monthly rollups (phase 2).
- `link_codes`: one-time 10-minute codes created by `/vincular`.

`/apagar` deletes the user row, days and months. Nothing else about the user is kept.

## API

- `GET /` health.
- `POST /link` `{code, old_token?, recovery?}` -> `{token, recovery_code?, discord_id, name}`.
  With a valid `old_token` or `recovery` the existing history moves to the new Discord account
  (409 if that account already has history).
- `POST /sync` `Authorization: Bearer <token>`, `{seq, listens:[{v,t,a,d,ts}]}` (max 8 KB, 50 listens)
  -> `{ok, accepted, dup?, backoff_s}`.
- `POST /interactions` Discord endpoint (Ed25519-verified).
- `POST /admin/migrate`, `POST /admin/register-commands` with header `X-Admin-Key`.

## Self-hosting

1. `npm install`
2. `npx wrangler d1 create ytune-bot` and put the id in `wrangler.toml`; set your own
   `DISCORD_APP_ID` / `DISCORD_PUBLIC_KEY` vars.
3. Secrets (never commit them): `npx wrangler secret put DISCORD_BOT_TOKEN`, `ADMIN_KEY`, `SYNC_KEY`
   (a long random string; rotating it logs every app out).
4. `npm run deploy`, then `POST /admin/migrate` and `POST /admin/register-commands` with your admin key.
5. In the Discord developer portal set the Interactions Endpoint URL to `https://<worker>/interactions`.
6. Point the app at it with the `YTUNE_BOT_URL` environment variable.

## Development

`npm test` runs the unit tests, then starts `wrangler dev --local` on port 8788 with a fresh local
D1 and a throwaway Ed25519 key written to `.dev.vars` (gitignored), and runs the end-to-end tests.
`npm run typecheck` runs `tsc`. Node 22.18+ is required (the unit tests import TypeScript directly).

The schema lives in `schema.sql`; `src/schema.ts` holds the same statements for `/admin/migrate`.
