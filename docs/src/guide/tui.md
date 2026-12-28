# YTune TUI

YouTube Music in the terminal. A background service owns playback, so music keeps playing after
you close the terminal; the terminal UI and the quick commands are its clients.

## Quick commands

| Command | What it does |
| --- | --- |
| `ytune` | Opens the terminal UI (starts the service if needed). Closing it never stops the music. |
| `ytune on [--at-login]` / `ytune off` | Starts / stops the background service. `off` frees the player's memory. |
| `ytune play "<search>"` | Plays the first song found, followed by its radio. |
| `ytune play` / `pause` / `toggle` / `stop` | Transport. `stop` pauses and goes back to the start. |
| `ytune next` / `prev` | Next / previous track (`prev` restarts the track after 3 s). |
| `ytune like` / `dislike` | Rates the playing track (needs a signed-in session). |
| `ytune vol <0-100\|+N\|-N>` / `ytune seek <sec\|m:ss\|+N\|-N>` | Volume and seek. |
| `ytune status [--json]` / `ytune queue [--json]` | What is playing, the queue. |
| `ytune open <ytune:// link>` | Plays a shared link. |
| `ytune login` | Opens the Google sign-in window. |
| `ytune update` | Installs the newer release. |
| `ytune discord status` / `ytune discord link <code>` | Discord bot link (see [Discord](social.md#discord-bot-and-web-profiles)). |
| `ytune ext` | Extensions (alpha). |
| `ytune --check-icons` / `--install-icons` / `--uninstall-icons` | The icon font. |
| `ytune --standalone` | The UI with its own in-process player, for debugging. |

Exit codes: 0 ok, 1 error, 2 usage, 3 service not running.

## Screens

Press the number to switch: **1** Home, **2** Search, **3** Library (playlists, liked songs,
albums, artists, Local), **4** Queue, **5** Lyrics, **6** Now Playing. Album, artist and playlist
pages open from any list. `:settings` opens Settings; `?` shows every key. The mouse works too:
click rows, pills, the progress bar and the volume.

On the Search screen, a pasted YouTube or YouTube Music link (video, playlist, artist or album)
or a `ytune://` link plays or opens on Enter instead of being searched.

## Default keys

| Keys | Action | Name |
| --- | --- | --- |
| `j`, `Down` | Move down | `down` |
| `k`, `Up` | Move up | `up` |
| `h`, `Backspace`, `Esc` | Back | `back` |
| `Left` | Left | `left` |
| `l`, `Enter` | Open / play | `open` |
| `Right` | Right | `right` |
| `g g`, `Home` | Top | `top` |
| `G`, `End` | Bottom | `bottom` |
| `Ctrl+D` | Half page down | `half_down` |
| `Ctrl+U` | Half page up | `half_up` |
| `PgDn` | Page down | `page_down` |
| `PgUp` | Page up | `page_up` |
| `1` | Home | `screen:home` |
| `2` | Search | `screen:search` |
| `3` | Library | `screen:library` |
| `4` | Queue | `screen:queue` |
| `5` | Lyrics | `screen:lyrics` |
| `6` | Now Playing | `screen:playing` |
| `Tab` | Next focus area | `focus` |
| `Shift+Tab` | Previous focus area | `focus_prev` |
| `]` | Next filter | `filter_next` |
| `[` | Previous filter | `filter_prev` |
| `L` | Toggle lyrics | `toggle_lyrics` |
| `b` | Browse | `browse` |
| `o` | Now Playing | `now_playing` |
| `/` | Search | `search` |
| `:` | Command palette | `palette` |
| `?` | Help | `help` |
| `Space` | Play / pause | `toggle` |
| `n`, `>` | Next track | `next` |
| `p`, `<` | Previous track | `prev` |
| `.` | Seek forward | `seek_fwd` |
| `,` | Seek back | `seek_back` |
| `+`, `=` | Volume up | `vol_up` |
| `-` | Volume down | `vol_down` |
| `V` | Type the volume | `vol_edit` |
| `m` | Mute | `mute` |
| `s` | Shuffle | `shuffle` |
| `r` | Repeat (off, all, one) | `repeat` |
| `f` | Like | `like` |
| `F` | Dislike | `dislike` |
| `R` | Radio from the selection | `radio` |
| `a` | Add to the queue | `enqueue` |
| `N` | Play next | `play_next` |
| `d`, `Delete` | Remove from the queue | `remove` |
| `J` | Move down in the queue | `move_down` |
| `K` | Move up in the queue | `move_up` |
| `S` | Skip the ad (only once YouTube offers Skip) | `skip_ad` |
| `t` | Send the selection to the listen-together room | `send_to_room` |
| `y` | Copy the playing song's link | `copy_link` |
| `Ctrl+B` | Toggle the sidebar | `toggle_sidebar` |
| `Ctrl+L` | Redraw | `redraw` |
| `q`, `Ctrl+C` | Quit the UI (the music keeps playing) | `quit` |

Screens add their own keys, shown in the help (`?`) and in the footer. For example on the queue
`S` or `:save` saves the played part of the queue to a playlist, and Ctrl+F searches inside
playlists and the Local tab.

## Command palette

`:` opens the palette. It matches commands as you type (subsequence match, best first).

| Command | Does |
| --- | --- |
| `play <query\|url\|id>` | Plays a song, a link or the first search result |
| `search [songs\|videos\|albums\|artists\|playlists] <query>` | Search |
| `radio [id]` | Radio of the selection or an id |
| `like`, `unlike`, `dislike` | Rate the playing song |
| `vol <0-100\|+n\|-n>`, `seek <1:23\|+10\|-10>` | Volume, seek |
| `next`, `prev`, `pause`, `resume` | Transport |
| `shuffle`, `repeat [off\|all\|one]` | Modes |
| `queue clear` | Clears the queue (keeps the playing song) |
| `save` | Saves the queue (up to the playing song) to a playlist |
| `theme cover\|fixed\|mono`, `lang auto\|pt\|en\|es\|de\|fr\|it`, `covers auto\|halfblocks\|off` | Look |
| `login`, `logout`, `settings` | Account and settings |
| `skip` | Presses YouTube's Skip (only when offered) |
| `together [create\|join CODE\|leave]`, `send [id]` | Listen together |
| `listenbrainz <token>` | Connects ListenBrainz |
| `news`, `update`, `reload`, `icons`, `help`, `quit` | Misc |

The **Name** column of the key table is what `[keys]` in `tui.toml` uses.

## Configuration: `tui.toml`

The file is created with comments on first run. It lives in `%APPDATA%\io.github.netottt.ytune-lite\tui.toml`
on Windows and `~/.config/ytune/tui.toml` on Linux (`YTUNE_TUI_CONFIG` points somewhere else).
Delete it to get the defaults back. Most options are also in Settings.

| Option | Default | Meaning |
| --- | --- | --- |
| `theme` | `"cover"` | `cover` follows the cover art; `fixed` uses the Mono palette or `[colors]` |
| `background` | `"theme"` | `terminal` keeps your terminal background (transparency) |
| `covers` | `"auto"` | `auto`, `halfblocks` or `off` |
| `language` | `"auto"` | `auto`, `pt`, `en`, `es`, `de`, `fr`, `it` |
| `icons` | `"auto"` | `auto`, `lite`, `unicode`, `ascii` (see [Icons](#icons)) |
| `auto_skip_ads` | `true` | Presses YouTube's own Skip once offered (never blocks ads) |
| `ad_notice` | `false` | Shows the ad chip instead of skipping (excludes `auto_skip_ads`) |
| `discord_presence` | `true` | The song on your Discord profile |
| `discord_bar` | `"full"` | `full`, `elapsed` or `none` |
| `discord_badge` | `[0, 0]` | Liked badge: `[0 heart \| 1 star, 0 = color of the music \| 1..75 a gradient]` |
| `media_controls` | `true` | Media keys and the system media panel / MPRIS |
| `prefer_video` | `false` | Play the music video instead of the song when both exist |
| `scrobble` | `false` | Send what you listen to ListenBrainz |
| `room_likes` | `true` | Listen together: the room sees which of its songs you liked |
| `ai_scan` | `false` | Alpha: check each track for YouTube's "made with AI" label |
| `skip_ai` | `false` | Skip tracks labelled "made with AI" (needs `ai_scan`) |
| `lyrics_fallback` | `true` | Lyrics from LRCLIB when YouTube Music has none |
| `local_share` | `true` | Tagged local songs go to Discord, ListenBrainz and the bot history |
| `local_art` | `true` | Online covers for local songs without one |
| `idle_minutes` | `10` | Service: free the hidden player after this many idle minutes (0 = never) |
| `volume`, `shuffle`, `repeat`, `sidebar` | `80`, `false`, `0`, `true` | Saved state (`repeat`: 0 off, 1 all, 2 one) |
| `local_dirs` | `[]` | Your music folders, e.g. `["~/Music"]` |
| `song_shelves` | `"first"` | Home song shelves as cards: `first`, `grid_all` or `off` |

`[colors]` (with `theme = "fixed"`) takes `accent`, `fg`, `dim` and `bg` as `"#rrggbb"`.

`[keys]` changes key bindings. A value is an action name (as in the table above, e.g. `next`,
`copy_link`), `"command:<palette command>"` or `"none"` to remove a default:

```toml
[keys]
"ctrl+n" = "next"
"x" = "command:vol 50"
"q" = "none"
```

## Icons

The TUI draws its icons in one of three tiers, chosen by `icons`:

- `lite`: the **YTune TUI Icons** font, with rounded pills and brush symbols. Install it with
  `ytune-tui --install-icons`. On Windows this also creates a Windows Terminal "YTune" profile that
  uses the font (`--wt-all-profiles` adds the font to every profile, keeping a backup of
  `settings.json`). On Linux the font goes to `~/.local/share/fonts/` and fontconfig uses it as a
  fallback in any terminal (restart the terminal once).
- `unicode`: standard Unicode symbols.
- `ascii`: plain characters, for very limited terminals.

`auto` picks `lite` when the font is installed and the terminal uses it (Windows: inside the
"YTune" profile), else `unicode`. `ytune-tui --check-icons` reports what is installed and used,
profile by profile, and prints the fix. Covers are drawn with Sixel, Kitty or iTerm2 graphics when
the terminal supports them, else with half blocks.
