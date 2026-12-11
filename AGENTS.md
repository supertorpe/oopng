# AGENTS.md

## Project
- Small Rust desktop GUI (`eframe`/`egui`) for batch PNG compression; uses `imagequant` + `lodepng` in-process (no external `pngquant` CLI).
- License: GPL-3.0-or-later (see `LICENSE`).

## Commands
- Prefer `./dcargo <cargo args...>` over host `cargo` (`dcargo` comment: "Run cargo inside a pinned container. NEVER invoke a host toolchain."). It builds/caches a pinned `rust:1-bookworm` Docker image with required Linux GUI dev libs and caches registry/rustup in `.cache/`.
- Build: `./dcargo build --release` (or `cargo build --release`).
- Run (local desktop): `./target/release/oopng`.
- Test all: `./dcargo test` (or `cargo test`).
- Single test: `./dcargo test <test_name>` (e.g. `./dcargo test compress_rejects_non_png`).
- Single integration test file: `./dcargo test --test compress` or `./dcargo test --test batch`.

## Architecture
- `src/main.rs`: thin entrypoint; loads window icon from `assets/oopng.png` and launches `oopng::app::PngooApp::from_loaded_settings()` via `eframe::run_native`.
- `src/app.rs`: GUI state + file/folder picking, drag-drop ingest, batch worker (`std::thread` + `mpsc`, bounded parallelism), progress/cancel/report CSV, settings UI, and manual update check/install UI.
- `src/batch.rs`: pure batch/planning logic (`OutputMode`, row planning, collision detection for `SaveToFolder`, "only if smaller"/same-destination decision, PNG path collection, status/size formatting). Keep logic here testable without GUI.
- `src/compress.rs`: pure PNG decode/quantize/encode (`is_png`, `compress_png_bytes`, `CompressOptions/Result`).
- `src/pipeline.rs`: per-row job execution (read/compress/decide/write), optional overwrite backup (`.bak`), done-status formatting, and atomic symlink-safe output writes.
- `src/config.rs`: persisted UI settings load/save (`$XDG_CONFIG_HOME/oopng/settings.conf` or `~/.config/oopng/settings.conf`).
- `src/update.rs`: manual GitHub release check and self-install/replace logic (release parsing, version compare, download/extract/swap) modeled after tvdocker.
- `tests/`: integration tests against the library API (`oopng::batch`, `oopng::compress`). Modules also contain unit tests (`app`, `batch`, `compress`, `config`, `pipeline`, `update`).

## Repo-specific quirks
- PNG input only. Compression is lossy/indexed-palette (2-256 colors) via imagequant; dithering is configurable.
- Folder scans recurse for PNGs, skip symlinked directories, and may include symlinked PNG files.
- `SaveToFolder` mode detects basename collisions across different source paths and marks those rows as errors; overwrite mode does not.
- Overwrite mode requires explicit GUI confirmation and never replaces an original with a larger file. "Only save if smaller" controls `SaveToFolder` writes; destination==source is treated as must-not-grow.
- Optional overwrite backup writes `*.bak` only when missing.
- `safe_write` refuses symlink destinations and writes atomically (temp file + fsync + rename).
- Manual update check/install is user-triggered only (no startup check, no persisted update setting). It checks `supertorpe/oopng` GitHub releases; install requires a matching release asset and replaces the running binary via staged copy + rename.
- CI (`.github/workflows/build-platforms.yml`) runs `cargo test` on Ubuntu, then builds release binaries for multiple targets and packages a universal macOS artifact. `release.yml` triggers on `vX.Y.Z` tags (or manual dispatch), collects artifacts, generates `SHA256SUMS.txt`, and creates a draft GitHub release.
- Linux builds need X11/Wayland/OpenGL dev packages (see `.github/actions/setup-linux-deps/action.yml` and `dcargo` image). No `rustfmt`/`clippy` config or Makefile in repo.
