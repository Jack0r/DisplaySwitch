# Contributing

Bug reports, ideas and pull requests are welcome.

- For larger changes, please open an issue first so we can agree on the approach.
- DisplaySwitch should stay small and portable: please avoid new dependencies and anything that
  needs an installation. If a change makes the exe noticeably larger, mention it.
- Keep logic that does not call Windows in pure functions and cover it with unit tests.
- Before opening a pull request, run on Windows:

  ```powershell
  cargo clippy --all-targets -- -D warnings
  cargo test
  ```

See the [README](README.md#building) for the build requirements.

Contributions are licensed under [GPL-3.0](LICENSE), like the rest of the project.
