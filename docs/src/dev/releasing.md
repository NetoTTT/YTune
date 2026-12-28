# Releasing

Releases are driven by tags; the workflows create the GitHub releases, the updater feed and the
package channels (APT, pacman, Scoop).

1. Bump the version: YTune Lite in `apps/ytune/Cargo.toml`, `Packager.toml` and
   `Packager-linux.toml`; YTune TUI in `apps/ytune-tui/Cargo.toml`. Add the
   notes to `CHANGELOG.md` (the site's changelog and the apps' "What's new" come from the same
   notes).
2. Optionally run the workflow with `dry_run` first (see [Building](building.md)).
3. Push the tags **one at a time**, waiting for each workflow to start:

   ```sh
   git tag lite-v0.3.7 && git push origin lite-v0.3.7
   git tag tui-v0.3.7  && git push origin tui-v0.3.7
   ```

   The workflows check that the tag matches those versions.

Rules:

- Desktop app tags are `lite-vX.Y.Z`, terminal app tags `tui-vX.Y.Z`, Android `android-vX.Y.Z`.
  The old `v*` tags belong to YTune Old.
- **Never push `-diag` tags.** The `lite-vX.Y.Z-diag` and `tui-vX.Y.Z-diag` pre-releases are
  created by the workflows from the normal tag. They are never "Latest", never in the updater feed
  and never sent to the package channels.
- Publishing a release also rebuilds the site, so the version shown there follows it.
