# Contributing

Thanks for helping. Issues and pull requests are welcome at
<https://github.com/NetoTTT/YTune>.

- Open an issue first for larger changes, so we can agree on the approach.
- Keep pull requests focused, and run `cargo check` for the apps you touched (CI builds the
  release artifacts).
- Text the user sees goes through the translation catalogs: Lite in `apps/ytune/translations/`,
  the TUI in `apps/ytune-tui/translations/`.
- New diagnostic events must be listed in [Diagnostic builds](diag.md); `tools/check_diag.py`
  checks it.
- Add a line to `CHANGELOG.md` under the next version when the change is user visible.
- You can add yourself to `site/contributors.json` in your pull request; you will show in the
  site's [Crew section](https://netottt.github.io/YTune/#crew) and the README.
- These docs live in `docs/src/`; fix or extend them in the same pull request as the code.

The project is GPL-3.0; contributions are under the same license.
