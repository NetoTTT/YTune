# Building

Only [Rust](https://rustup.rs/) is needed (no Node for the apps).

## Local checks

```sh
cargo check -p ytune-lite
cargo check -p ytune-tui
cargo test -p ytune-core -p ytune-service
```

Run an app with `cargo run --release -p ytune-lite` or `cargo run --release -p ytune-tui`.

On Linux install the development packages first (Debian / Ubuntu / Mint names):

```sh
sudo apt install build-essential libwebkit2gtk-4.1-dev libgtk-3-dev libasound2-dev \
  gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav
```

## Release builds come from CI

Installers and packages are built by GitHub Actions, not on a developer machine:

- `.github/workflows/publish-lite.yml`: YTune Lite (Windows NSIS installer, Linux `.deb` and
  `.tar.gz`, signed updater feed).
- `.github/workflows/publish-tui.yml`: YTune TUI (Windows zip, Linux `.tar.gz` and `.deb`).
- `.github/workflows/publish-android.yml`: YTune Together for Android.

Both desktop workflows have a `workflow_dispatch` trigger with a `dry_run` input (on by default):
it builds everything and uploads the files as workflow artifacts without creating a release. Use
it to test a build before tagging:

```sh
gh workflow run publish-tui.yml -f dry_run=true
```

Each workflow also builds a `diag` leg (the same commit with `--features diag`), see
[Diagnostic builds](diag.md).

## The docs

This book is built with [mdBook](https://rust-lang.github.io/mdBook/) by the Pages workflow. To
preview it, download an `mdbook` release binary and run:

```sh
mdbook serve docs    # or: mdbook build docs  (output in docs/book/)
```
