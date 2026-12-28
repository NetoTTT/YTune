# Local music

Both apps play music files from folders on your computer, in **Library › Local**. No account is
needed.

## Folders

- **YTune Lite:** pick one or more folders with the system folder picker.
- **YTune TUI:** with no folder yet the tab shows **Configurar pastas** (Enter or click), a folder
  browser that starts at your home folder: Enter opens a folder, Backspace goes up, `a` adds the
  folder you are in, Esc finishes. In the tab, `e` (or the pills) switches between all folders and
  one folder, Enter plays the list as shown, Ctrl+F searches title, artist and album, `c` adds a
  folder and `x` removes the one shown (after a y/n). `:reload` reads the folders again.

Subfolders are included, hidden folders are not. Removing a folder only takes it off the list;
files are never touched. The background service keeps the folder list (`local_dirs` in the TUI's
`tui.toml`), so both apps show the same folders.

## Formats

mp3, m4a, aac, flac, wav, ogg (Vorbis) and Opus (`.opus`, and `.ogg` holding Opus).

## How local songs play

- Local songs have a queue of their own. YouTube Music pauses while they play (its hidden web
  player is closed to save CPU and memory) and comes back where it was, paused, when the local
  queue ends. Playing something from YouTube Music stops the local songs.
- They play in the service, so they go on after the terminal closes, and `ytune` commands and media
  keys control them. `ytune --standalone` does not play them.
- No likes, radio or listen together for local songs.

## Covers

YTune looks for a cover in this order and stops at the first one found:

1. The art embedded in the file.
2. A cover image in the song's folder.
3. The YouTube thumbnail, when the file's tags hold its YouTube link (as yt-dlp downloads do).
4. MusicBrainz and the Cover Art Archive (sends only artist, album and title).
5. The YTune logo.

Steps 3 and 4 go online; turn them off with **Look up covers of local songs online** (Lite, in
Settings › Integrations) or `local_art = false` (TUI).

## Lyrics

The lyrics stored in the file, else [LRCLIB](https://lrclib.net) (with `lyrics_fallback` on).

## YouTube link in tags

When a file's tags hold its YouTube link, YTune treats the song as that video: it joins your
YouTube history, "Copy link" (`y` in the TUI) copies its YouTube link, and its share links work.

## Sharing

Local songs with at least a title and an artist in their tags go to Discord, ListenBrainz and the
Discord bot history, using only title, artist and album. File names and paths are never sent, and
logs no longer include local file names. Songs without a title and artist stay out. Turn it off
with **Send local songs to the integrations** (Lite) or `local_share = false` (TUI).
