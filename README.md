# OpenRar

A fast, modern archive manager written in Rust, for Windows, macOS and Linux (Ubuntu).
The interface is available in English and Italian.

![OpenRar](docs/screenshot.png)

- **Opens and extracts**: ZIP, 7Z, RAR (up to RAR 7), TAR, TAR.GZ, GZ
- **Creates**: ZIP, 7Z, TAR, TAR.GZ, with 6 compression levels, dictionary size (7Z) and solid archives (7Z)
- **Passwords**: AES-256 for ZIP and 7Z (7Z can encrypt file names too)
- **Fast**: compression, extraction and testing run in parallel on every CPU core
- Archive testing, conversion between formats, adding and deleting files (ZIP and TAR)
- Light and dark themes, drag and drop, search, recent archives
- Windows right-click menu: "Add to archive…", "Compress to ZIP" and "Extract here"

## Download

Installers are on the **[Releases](https://github.com/justoverclockl/openrar/releases)** page:

| System | File |
|---|---|
| Windows 10/11 (64-bit) | `OpenRar-<version>-windows-x64-setup.exe`, or the portable `.zip` |
| macOS 11 or later (Apple Silicon and Intel) | `OpenRar-<version>-macos-universal.dmg` |
| Ubuntu / Debian | `openrar_<version>_amd64.deb` → `sudo apt install ./openrar_<version>_amd64.deb` |
| Other Linux distributions | `OpenRar-<version>-linux-x64.tar.gz` |

The macOS app isn't signed with an Apple certificate: the first time, right-click it and choose **Open**.

## Right-click menu on Windows

The installer adds the entries for every user. The portable version adds them for the current
user the first time it runs; you can turn them off in **About** (the ⓘ button). On Windows 11
they appear under **Show more options**.

## Language

OpenRar follows the system language (Italian on Italian systems, English otherwise).
The **IT / EN** button in the top bar switches it, and the choice is remembered.

## Publishing a new version

1. Change `version` in `Cargo.toml` (for example `1.0.1`).
2. Create and push a tag with the same number:
   ```
   git commit -am "OpenRar 1.0.1"
   git tag v1.0.1
   git push origin main --tags
   ```
3. GitHub Actions builds Windows, macOS and Ubuntu and publishes the installers on the Releases
   page (about 15–20 minutes).

## Building it yourself

You need [Rust](https://rustup.rs) (on Windows, Visual Studio with the C++ tools).

```
cargo build --release
```

On Ubuntu, install first: `sudo apt install build-essential libgtk-3-dev libxkbcommon-dev`.

Installers:
- Windows: `makensis installer\windows\openrar.nsi` ([NSIS](https://nsis.sourceforge.io)) → `dist\`
- macOS: `bash installer/macos/make-dmg.sh 1.0.0` → `dist/`
- Ubuntu: `cargo install cargo-deb && cargo deb` → `target/debian/`

Command line:

```
openrar [archive or folder]       open an archive or a folder
openrar --extract-here <archive>  extract next to the archive, into a folder named after it
openrar --add <files...>          open the "create archive" window with these files
openrar --zip <files...>          compress straight to a ZIP next to the files
openrar --lang <it|en>            choose the language
openrar --screenshot <file.png>   save a picture of the window and quit
openrar --write-icons <folder>    regenerate the icons in assets/
```

## Limits

- RAR archives can be opened, tested and extracted, but not created: RAR compression is
  proprietary. Use "Convert" to turn them into ZIP or 7Z.
- Files can be added to or deleted from existing ZIP and TAR archives; for 7Z and RAR use "Convert".
- On macOS, double-clicking an archive in Finder doesn't open it yet: drag it onto the window
  or open it from OpenRar.

## License

MIT. RAR files are read with the free UnRAR library by Alexander Roshal (see `LICENSE`).
