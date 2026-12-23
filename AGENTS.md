# AGENTS.md

Guidance for AI coding agents working on eznes, one of the ez* apps. Humans:
[DEVELOPER.md](DEVELOPER.md) has the same commands with more context.

## Ground rules

1. **No commits, pushes, PRs, tags, releases or deploys without the owner's explicit OK.** Patch, test, report.
2. **Never print, log or commit secrets.** No keystores, passwords or tokens in code, logs, chat or commit messages. `android/keystore.properties` and `*.jks` are git-ignored and stay that way.
3. **Never report a check as passing unless you ran it.** Quote the real output; a skipped check is not a pass.
4. **Never commit a game ROM**, or a picture, sound or save state made from one. Tests build their own tiny ROM images.
5. **Prove a regression test catches the bug.** Undo the fix, watch the test fail, restore it.

## Branches and releases

- `development` is the integration branch; `master` is released code. Branch from `development` (`feat/…`, `fix/…`, `chore/…`).
- Conventional Commits (`fix(ppu): …`) with a body that says why. User-visible changes get a line under `## [Unreleased]` in `CHANGELOG.md`.
- Release (only with the owner's OK): the steps in [DEVELOPER.md](DEVELOPER.md#release). The version lives in `Cargo.toml` and `android/Cargo.toml`; the APK's version comes from `Cargo.toml`.

## This repo

- Rust, edition 2024. `src/` is one crate (library and `eznes` program); `android/` is a separate Cargo workspace and Gradle project.
- The gate, before every commit:

  ```bash
  cargo test && cargo test --features window
  cargo clippy --all-targets -- -D warnings && cargo clippy --all-targets --features window -- -D warnings
  (cd android && cargo test && cargo clippy --all-targets -- -D warnings && cargo clippy --target aarch64-linux-android -- -D warnings)
  ```

- The default build is headless with no GUI dependencies; the window is behind `--features window`. Keep it that way.
- A ROM with an unknown mapper is refused with a message, never run with the wrong banks.
- Accuracy changes must keep Super Mario Bros. 3 frames byte-identical unless the change is meant to alter them; say which in the commit.
- The app is named `eznes`, lowercase, in UI and docs.
- Docs follow the ez writing style: talk to "you", task-titled sections, numbered steps that start with a verb, "You should see …", troubleshooting as a table. `README.md` is for players; build, internals and measurements go in `DEVELOPER.md`.
