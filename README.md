# oopng

A small desktop GUI for batch-compressing PNG images, inspired by the original Windows [PNGoo](https://code.google.com/archive/p/pngoo/) app.

It uses the [`imagequant`](https://crates.io/crates/imagequant) library (the pngquant engine) in-process, so it does **not** require the `pngquant` CLI.

## Features

- Add PNG files via file picker, add a folder (recursive PNG scan), or drag and drop files/folders
- Batch compress PNGs to an indexed palette (2–256 colors)
- Optional dithering
- Output modes: overwrite originals, or save compressed copies to a folder
- "Only save if smaller" (default on)
- Safe overwrite guard: overwrite mode requires confirmation and never replaces an original with a larger file
- Optional backup before overwrite (`.bak`, created only if missing)
- Per-file status/errors; batch continues when individual files fail
- Collision detection in "Save to folder" mode (same output filename from different sources is reported as an error)
- Progress/cancel controls, run summary, and aggregate size totals
- Copy or export a CSV report of the current batch
- Settings are persisted (`$XDG_CONFIG_HOME/oopng/settings.conf` or `~/.config/oopng/settings.conf`)
- Manual "Check for updates..." (GitHub releases) with optional in-app self-install for matching release assets

## Build

This project uses Rust (edition 2021). If you don't want a host Rust toolchain, use the included Docker wrapper:

```sh
./dcargo build --release
```

Or with a local Rust toolchain:

```sh
cargo build --release
```

Binary: `target/release/oopng`

## Run

```sh
./target/release/oopng
```

## Notes

- PNG input only.
- Compression is lossy (palette quantization). Metadata such as ICC/EXIF/text chunks may be removed.
- In "Save to folder" mode, "Only save if smaller" controls whether a larger recompressed file is written; in overwrite mode, originals are never replaced by a larger file.
- Folder scans include PNG files (including symlinked PNG files) but do not follow symlinked directories.
- Output writes are atomic (temp file + rename), and symlink destinations are refused.
- Manual update check queries GitHub releases for `supertorpe/oopng`. Self-install downloads the matching release asset and replaces the running binary (requires system `tar` on Unix / `unzip` for Windows zip assets; on Windows replacing a running binary may fail). Restart oopng after a successful install.
- GUI is built with `eframe`/`egui`; on Linux it needs normal desktop graphics libraries (X11/Wayland/OpenGL), but no GTK/WebKit runtime.

## Development

Run tests:

```sh
./dcargo test
# or: cargo test
```

GitHub Actions builds release binaries for Linux, macOS, and Windows (`.github/workflows/build-platforms.yml`) and creates a draft release on `vX.Y.Z` tags (`.github/workflows/release.yml`).

## License

GPL-3.0-or-later. See [`LICENSE`](LICENSE).