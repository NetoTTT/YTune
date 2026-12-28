# Listen together, Discord and ListenBrainz

## Listen together

One person opens a room and the others follow the host's music, each on their own YouTube Music
player and account.

- **Create:** YTune Lite: the Listen together panel, **Create room**. TUI: `:together create`.
  The room has a 6-letter code to share.
- **Join:** type the code in the panel (Lite) or `:together join CODE` (TUI). On Android, install
  YTune Together and join with the code: it plays the room's songs through the YouTube Music app.
- **Suggest songs:** guests send a song to the room (Lite: click a song while in a room; TUI: `t`
  on the selection or `:send`). The host accepts suggestions; DJs can control playback.
- **Leave:** **Leave the room**, or `:together leave`.
- With `room_likes` (TUI) / **Show my likes in the room** (Lite) the room sees which of its songs
  you liked. The members list shows which YTune each person uses.

Listen together needs the YTune background service.

## Discord presence

When the Discord desktop app runs, YTune shows the song on your Discord profile: title, artist,
cover and a link. The time bar can be full, elapsed only or none, and a liked badge (heart or star,
in the music's colors or a gradient) marks liked songs. Turn it off in Settings (Lite) or with
`discord_presence = false` (TUI). Songs without a cover show the YTune logo.

## Discord bot and web profiles

YTune on Discord is a free bot for your server
([add it](https://discord.com/oauth2/authorize?client_id=1513965769199980634)).

1. Run `/link` in Discord.
2. Paste the code in **Settings › Integrations** (Lite) or run `ytune discord link <code>` (TUI).

From then on what you play is sent in small batches. Commands:

| Command | Does |
| --- | --- |
| `/recent` | Your latest songs as a card |
| `/privacy` | Makes your profile public or private (private by default) |
| `/edit` | Opens your web profile editor |
| `/profile` | Shares a link to your profile, with its own preview card |
| `/unlink`, `/delete` | Unlink the account, delete your data |

The **web profile** is a page on the YTune site with colors per card, banners, stickers, a pinned
song, a mixtape and a cover spotlight, in 8 languages.

The **recovery code** (Settings › Integrations, with show, copy and "New code"; in the TUI
`ytune discord status`) brings your history along when you link a new Discord account.

## ListenBrainz

YTune can scrobble what you listen to [ListenBrainz](https://listenbrainz.org).

1. Copy your user token from listenbrainz.org (Settings, "User token").
2. Paste it in **Settings › Integrations** (Lite), or run `:listenbrainz <token>` in the TUI.
3. Turn on **Scrobble what you listen to** (Lite) or `scrobble = true` (TUI).

The login is kept in the shared data folder, so both apps use it. Submissions that fail are queued
and sent again.
