# Changelog

## YTune Lite 0.3.7 / YTune TUI 0.3.7

### New
- Local music plays Opus files (.opus, and .ogg holding Opus).
- Covers for local songs: the file's own art, then a cover image in the folder, then the YouTube thumbnail when the file's tags hold its YouTube link (yt-dlp downloads), then MusicBrainz and the Cover Art Archive. Songs with no cover at all show the YTune logo. Online lookups can be turned off in Settings.
- Lyrics for local songs: the file's own lyrics, else LRCLIB.
- Local songs on Discord, ListenBrainz and the Discord bot profile, using only their tags (never a file path). A song whose tags hold its YouTube link counts as that video, so it joins your YouTube history and its links work. Songs without a title and artist stay out. Sharing can be turned off in Settings.

### Improved
- "Copy link" on a local song copies its YouTube link when the file has one.
- YTune TUI: `y` copies the playing song's link (also in the command palette as copy_link).
- Cover and lyrics lookups try again when MusicBrainz or LRCLIB are busy.
- Logs no longer include local file names.

## YTune Lite 0.3.6 / YTune TUI 0.3.6

### New
- Local music in YTune Lite and YTune TUI: Library has a "Local" tab with the songs from folders on your computer. Pick one or more folders (Lite opens the system folder picker, the TUI has its own folder browser), then play everything together or a single folder. The background service plays them in a queue of their own and keeps the folder list, so both apps show the same folders. Removing a folder only takes it off the list; files are never touched. Local playback started from a contribution by qx5f90 (#9).

### Improved
- While local songs play, the YouTube Music web player is closed to save CPU and memory, and comes back where it was afterwards.
- Discord: songs without a cover show the YTune logo instead of the app's default icon.
- README: Contributors section.

## YTune Lite 0.3.5 / YTune TUI 0.3.5

### Fixed
- YTune TUI: the account name showed but Liked songs, playlists and the library were empty and Home was the generic one. When the TUI started the background service, nothing had loaded the YouTube Music page yet, so requests went out with a made-up client version that YouTube answers with empty pages for signed-in content. YTune now reads the real version from the site, keeps the last good one, and never makes one up. The TUI also asks the service for cookies again within seconds when it had none yet.

### Improved
- Logs: one rotating, size-capped log writer for every app (no more service.log being wiped at 4 MB or a lite.log growing past 18 MB), with secrets, account names and file paths masked.
- Diagnostic builds: a separate "DIAGNOSTIC - DO NOT INSTALL" pre-release that records detailed events to help find hard bugs, with `ytune diag export` (and a Settings button) to save a zip to send us. Normal builds are unchanged. See docs/DIAG.md.
## YTune Lite 0.3.4 / YTune TUI 0.3.4

### Fixed
- YTune TUI: after a few hours open, the account name disappeared and Liked songs and playlists showed no tracks until the TUI was reopened. Google rotates some session cookies and the TUI kept browsing with the copy it took at start; it now asks the background service for fresh ones every 10 minutes, and the service reads them again from the player when its copy is over 5 minutes old.
- YTune TUI: `--install` no longer fails with "Access denied" when an older process still holds the previous copy.

### New
- YTune TUI: `ytune://` links ("Open in YTune" on the share page) play in the TUI through the background service (`ytune open <link>`). The link is registered by `--install` on Windows and on every start, so whichever YTune app you opened last owns it.
- Recovery code in Configurações › Integrações: kept by the app, with show, copy and "New code". When linking a new Discord account, paste the code to bring your history along. In the TUI, `ytune discord status` shows it.
- Discord bot: `/profile` shares a link to a profile with its own preview card (name, minutes this month, top song and cover).

### Improved
- Web profiles load faster: closed months are summarized once instead of re-reading every day of the year.
- The favorite hour is now counted in your own time zone (the app sends its time zone name with each sync).
- Privacy and Terms buttons at the top of the privacy page, and links in the site and profile footers.
## YTune Lite 0.3.3 / YTune TUI 0.3.3

### New
- YTune on Discord: a free bot for your server. Link YTune with `/link` (paste the code in Configurações › Integrações, or `ytune discord link <code>` in the TUI) and what you play is sent in small batches; `/recent` shows your latest songs as a card, `/privacy` makes your profile public, `/edit` opens your web profile editor. Private by default; `/unlink` and `/delete` any time.
- Web profiles: a customizable profile page on the YTune site (colors per card, banners, stickers, pinned song, mixtape, cover spotlight), in 8 languages.
- Share page: songs shared from YTune open a page with "Open in YTune", YouTube Music and YouTube.
- YTune Lite: `ytune://` links open the song in YTune (also takes over links from older YTune builds).

## YTune Lite 0.3.2 / YTune TUI 0.3.2

### Improved
- Linux: the hidden player uses about 70 MB less memory (JavaScriptCore without the FTL tier and with leaner JIT tiering; `YTUNE_WK_NO_FTL=0` / `YTUNE_WK_JIT_LEAN=0` turn them off). Issue #7.

### Fixed
- TUI on Windows: `ytune update` no longer fails with "Access denied" when an older process still runs from the previous `.old` copy.
- TUI on Linux: starting the service without a graphical session (no DISPLAY / WAYLAND_DISPLAY) now says the player cannot start instead of silently playing nothing.
- TUI: `ytune --help` lists extensions as Windows + Linux.

## YTune Lite 0.3.1 / YTune TUI 0.3.1

### New
- Extensions on Linux (Alpha): YTune Lite and the TUI (Configurações › Extensões and `ytune ext`) now install and run extensions on Linux too, with declarative blocking - the extension's network rules, scriptlets and CSS, applied by WebKitGTK. uBlock Origin Lite blocks ads on Linux as well.
- TUI: in foot the shortcut keys are drawn whole and readable (split keycaps are picked automatically; `YTUNE_KEYCAPS=split` or `whole` overrides). Key letters no longer blur together (an "r" could look like an "x").

### Fixed
- YTune Lite: changing extensions while the player is not running now says the changes apply when the player starts.
- Updating right after a release: when the new version's download is not available yet, the updater says so and asks to try again in a few minutes, instead of failing with "404".
- YTune Lite: an expired Google session (e.g. after the player was suspended for hours) no longer shows a signed-in account with no name or photo; the app re-reads the session and, if it really expired, signs out and asks you to sign in again.

## YTune Lite 0.3.0 / YTune TUI 0.3.0

### New
- Extensions (Alpha, Windows): install extensions validated by YTune from a catalog (https://github.com/NetoTTT/ytune-extensions), from a new Extensões section in Configurações (YTune Lite and TUI) or with `ytune ext` in the terminal. uBlock Origin Lite (by Raymond Hill, GPLv3) is the first validated extension and is only installed if you choose it. Extensions can also be installed manually. Linux: coming soon.
- TUI: type the volume - click the % or press V.

### Fixed
- TUI: some playlists opened empty.
- TUI: black lines under album covers in terminals using Sixel (foot and others).
- TUI: a crash when maximising the terminal.
- TUI: search suggestions can be clicked.
- TUI: rounded pill ends line up with the pill in more terminals (Alacritty, gnome-terminal, foot).

## YTune Lite 0.2.9 / YTune TUI 0.2.8 / YTune Together for Android 0.1.0

### New
- YTune Together for Android (first release): join a listening room from the phone and follow the host through the YouTube Music app, with the host's queue and covers, colours from the cover, likes and members. DJs control the room (previous, ±10 s, play/pause, next, tap a song in the queue).
- Listen together: the members list shows which YTune each one uses (YTune Lite: computer icon; TUI: "· PC", "· TUI", "· Android"). The host also obeys a DJ's jump of ±10 s.

### Fixed
- The play, previous and next icons sat slightly off the centre of their circles.

## YTune Lite 0.2.8

### Fixed
- Opening YTune Lite while it already ran (e.g. from the Start menu with the window in the tray) started a second copy, with a second tray icon. Now the running copy shows its window instead.
- The project site has a changelog page (netottt.github.io/YTune/changelog.html), made from the same notes as the apps' "Novidades".

## YTune Lite 0.2.7 / YTune TUI 0.2.7

### New
- "Novidades" (what's new): after an update, a window shows what changed, as a timeline of every version with text, pictures and animated GIFs. It opens once after each update; later from Configurações › Sobre ("Ver novidades", or a click on the version) in YTune Lite, and from Configurações › Novidades or `:news` in the TUI. The TUI draws the pictures through the terminal's graphics (Sixel / Kitty), or in colour blocks where there are none. The content comes from the project site, so it can be updated without a release.

## YTune Lite 0.2.6 / YTune TUI 0.2.6

### New
- Save the queue to a playlist ("Salvar"): the songs already played go into one of your playlists or a new one (private by default). Songs already in the playlist are skipped. YTune Lite: a button on the "A seguir" panel; TUI: a button on the queue header, `S` or `:save`. Both show your playlists (with search) and the songs that will be saved.
- Search your playlists in Library > Playlists (YTune Lite: the field under the tabs; TUI: Ctrl+F).
- Click a line of synced lyrics to jump the song there (TUI: also ↑/↓ and Enter).
- TUI: brush-style symbols (- : ' " / and others) in titles, and the icon font now updates itself after an update (restart the terminal to see it).
- docs/ytmusic-api.md documents how YTune talks to YouTube Music.

### Fixed
- TUI started alone on a fresh background service: signed in, but Home, playlists and history stayed anonymous until the desktop app opened.

## YTune Lite 0.2.5 / YTune TUI 0.2.5

### New
- Listen together (BETA): in a room, the host and DJs get a choice when they click a song, mix or playlist outside the queue: play now, play next or add to the queue (instead of replacing the queue at once).
- Advanced options: "Detectar músicas feitas com IA (alpha)", off by default. When on, songs YouTube marks as made with AI get an "IA" badge and can be skipped automatically. It checks YouTube for each song (about 350 KB) and only knows songs that played or were next, so it is experimental.

### Fixed
- An app could keep talking to an older background service started by an older install of the other app (e.g. "'how' must be now or queue"); it now replaces it.

## YTune Lite 0.2.4 / YTune TUI 0.2.4

### New
- Lyrics from LRCLIB when YouTube Music has none (synced when available, credited "Letra: LRCLIB"); "Buscar letras em outras fontes" in Settings turns it off.
- Listen together (BETA): likes now sit next to the duration (heart + photos), and the photo next to the artist shows who added or suggested the song, including songs the host or a DJ adds to the host's queue.
- Listen together (BETA): listeners now see the covers in the host's list.
- Linux: a one-command installer for both apps on any distro (`curl -fsSL https://netottt.github.io/YTune/install.sh | sh`), and a Linux tarball of YTune Lite.

### Fixed
- Songs added while in a room lost their artist line.
- YTune Lite: "Listen together" and other long labels were cut off in the sidebar.

## YTune Lite 0.2.3 / YTune TUI 0.2.3

### New
- Listen together (BETA): the room's lists show who in the room liked each song (overlapping profile photos, "+N" when more; "♥N" in the TUI). Only likes among the room's songs are shared, and "Mostrar minhas curtidas na sala" in Settings turns it off.
- Click the song title to copy "Title - Artist" (YTune Lite and TUI).
- TUI: the Listen together screen was reorganised, with clickable buttons (create room, join with a code, room rules, DJ, send, leave); click the room code to copy it.

### Fixed
- YTune Lite: the "A seguir" queue did not scroll with the mouse wheel (since 0.2.0).

## YTune Lite 0.2.2 / YTune TUI 0.2.2

### Changed
- Listen together (BETA): the relay moved to its own address, and the apps now read the current address from the project site, so it can change later without breaking installed versions.
- The relay limits how many rooms and connections one IP can open per minute (abuse protection; normal use never reaches it).

## YTune Lite 0.2.1 / YTune TUI 0.2.1

### Fixed
- Listen together (BETA): when the host dropped, listeners' music kept pausing and resuming at the end of the track.
- Updating could fail with "error opening file for writing" (ytune-lite.exe still in use by the background service).
- TUI: after updating, the account could show as signed out until a restart; the "Entrar" button is now always available.
- YTune Lite: the BETA badge no longer overflows the "Ouvir junto" menu item.

## YTune Lite 0.2.0 / YTune TUI 0.2.0

### New
- **Listen together (BETA)**: create a room and share its 6-letter code; everyone hears the host's music in sync.
  - Room modes: the host's playlist, or only songs sent by the listeners (a shared room queue).
  - "Send to the room" button on songs, suggestions the host can accept or dismiss.
  - Listeners see the same list as the host: played tracks dimmed, the current one highlighted.
  - The host can make a listener DJ: skip, go back, pause, add, reorder and jump to any track.
  - If the host's connection drops, the room waits up to 2 minutes for them to come back.
- **One shared background service** for YTune Lite and the TUI: both control the same player, and the
  playback carries over when one of them restarts.
- **Drag to reorder** the queue ("A seguir") and the room queue in YTune Lite (≡ handle).
- **Chinese (Simplified) and Japanese** UI languages, using fonts that ship with Windows 10/11.
- **Monochrome theme** for black-and-white covers (instead of the default orange).

### Fixed
- A new track could take 5–10 s to start (Windows and Linux): the background player is no longer throttled.
- The volume bar was cut off on the right in YTune Lite.
- Settings were cut off at some window sizes in YTune Lite (the language picker now wraps).
- The mouse wheel did nothing on the TUI's Settings and Listen together screens.
- CJK song titles showed as "?" in the TUI's big title.
