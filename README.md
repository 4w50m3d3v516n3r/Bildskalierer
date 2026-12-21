# Bildskalierer

*[Deutsche Version](README.de.md)*

A small Windows tool for the Explorer context menu: right-click one or more
images → **Bildgröße ändern …** ("Change image size") → enter a percentage →
the resized images are written to a `resized` subfolder next to the originals.
The originals are never modified.

> The user interface is in German. The context-menu entry reads
> **Bildgröße ändern …**, the dialog asks for **Neue Größe** (new size).

## Download

Grab `bildskalierer-<version>-windows-x64.zip` from the
[Releases](https://github.com/4w50m3d3v516n3r/Bildskalierer/releases) page and
extract `bildskalierer.exe`. It is a single self-contained executable – no
installer, no Visual C++ redistributable, no runtime required.

## Installation

1. Double-click `bildskalierer.exe` and answer the prompt with **Ja** (Yes).
2. Done. The program copies itself to `%LOCALAPPDATA%\Bildskalierer` and
   registers the context-menu entry for the current user only (no
   administrator rights needed). The downloaded file can be deleted afterwards.

On Windows 11 the entry is located under **Show more options**
(or open the classic menu directly with Shift + right-click).

To uninstall: Windows Settings → Apps → Installed apps → Bildskalierer, or run
`bildskalierer.exe` again and choose **Nein** (No).
For unattended use: `bildskalierer.exe --install` or `--uninstall`.

## Usage

- Type a percentage (1–1000) or click one of the quick-select buttons, then
  press **Enter**. 50 = half the edge length, 200 = double. **Esc** cancels.
- The last value used is remembered.
- If a file with the same name already exists in `resized`, the new file is
  saved as `name (2).jpg`, `name (3).jpg` … Tick the checkbox
  *Vorhandene Dateien in „resized“ überschreiben* (overwrite existing files)
  to replace it instead.
- When several images are selected, a single dialog is shown for all of them.

## Formats and quality

Supported: JPEG (`.jpg .jpeg .jpe .jfif`), PNG, BMP, TIFF, WebP.
Each image keeps its original file format.

- Resampling uses **Lanczos3** – sharp and low on artifacts, both when
  downscaling and upscaling.
- PNG, BMP, TIFF and WebP are saved **losslessly**.
- JPEG is saved at quality 95 without chroma subsampling (4:4:4).
  JPEG cannot be re-encoded losslessly in principle; the value is the constant
  `JPEG_QUALITY` in `src/resize.rs`.
- Transparency is handled correctly (premultiplied alpha, no dark fringes),
  16-bit images stay 16-bit, grayscale stays grayscale.
- ICC colour profiles and EXIF data are preserved (JPEG, PNG, WebP). For TIFF,
  EXIF orientation is applied to the pixels.
- 100 % copies the file unchanged.

## Building from source

On Windows with [Rust](https://rustup.rs) installed (MSVC toolchain):

```
cargo build --release
```

The executable is then at `target\release\bildskalierer.exe`. The C runtime is
linked statically (see `.cargo/config.toml`), so the EXE runs on any
Windows 10/11 machine as-is.

`cargo test` checks the resizing core (also runs on Linux/macOS, where the
binary is a minimal command-line tool: `bildskalierer <percent> <file>...`).

## Project layout

| File             | Contents                                                        |
|------------------|-----------------------------------------------------------------|
| `src/resize.rs`  | Loading, resizing, saving – platform-independent, with tests    |
| `src/gui.rs`     | Dialog window (plain Win32) and merging of multi-selections     |
| `src/install.rs` | Registering/removing the context-menu entry (HKCU)              |
| `src/win.rs`     | Small Win32 helpers, embedded icon                              |
| `build.rs`       | Embeds the Windows manifest (Common Controls 6, high DPI)       |

## License

[MIT](LICENSE)
