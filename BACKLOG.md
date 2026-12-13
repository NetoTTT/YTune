# Backlog

Known issues and planned work, not yet scheduled for a release.

## Listen together (BETA)

- **DJ "Tocar agora" in "only sent songs" mode can fail.** The DJ's client sends the song to the room
  queue and right after it a `jump` to that entry. If the host gets the jump before the room queue
  update, it answers "no such entry". Fix: one ctl op that adds and plays (or the host retries the
  jump once the entry arrives).
- **DJ jump can land on a duplicate.** In "host playlist" mode a DJ's jump goes to the first copy of
  the song after the current track, so a copy already further along the queue can be played instead
  of the one just added. Fix: jump by the added item's own id instead of the video id.
- **Rethink the flow of "Ouvir junto".** After 0.2.4, redesign the room logic to be smoother and more
  intuitive (what clicks do in a room, roles, the room queue vs. the host's queue).

## AI-made songs detection (alpha, off by default)

The "IA" badge and "Pular músicas feitas com IA" sit behind "Detectar músicas feitas com IA (alpha)"
in Opções avançadas because of these limits:

- **Badge only on checked songs.** YouTube Music's own responses carry no AI marker; it is only on the
  YouTube watch page ("How this was made" → "Made with AI"). So the badge shows only for songs that
  played or were next in the queue, never in search results or pages before that.
- **Data per song.** Each check downloads about 350 KB from youtube.com.
- **Needs the background service.** YTune without client mode and the TUI with `--standalone` neither
  show the badge nor skip.
- **Possible false positives.** The same "How this was made" section may also appear when a creator
  marks a video as altered or synthetic content without it being AI music; today any such section
  counts as AI.
