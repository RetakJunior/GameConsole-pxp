# GameConsole

GameConsole is a native Rust desktop library for keeping installed games in one
searchable place. It stores its catalog and preferences locally in SQLite and
does not upload library data.

## Features

- Add, edit, and remove game entries; persist executable, launch arguments,
  install directory, artwork path, source, and playtime.
- Correct imported game titles and covers and protect those changes from
  subsequent local scans.
- Search and filter by source, sort by title/recent play/total playtime, and
  switch grid/list layout and light/dark theme.
- Browse a game details panel, per-source integration summaries, and local
  playtime statistics.
- Display local JPEG, PNG, or WebP artwork (limited to 20 MiB and 4096×4096).
- Launch executable paths directly without invoking a command shell. Steam
  entries use the operating system's registered Steam URL handler.
- Scan local Steam, Epic/Legendary, GOG/Heroic cache, and Lutris manifests, plus
  an optional folder for executables (up to four levels deep).
- Track the process tree of games launched by GameConsole, including descendants
  that continue after a launcher exits. Steam URI launches are tracked only when
  the game's process can be matched to its known install folder.

## Build and run

Install the current stable Rust toolchain and native GUI prerequisites for
[eframe](https://github.com/emilk/egui). Then run:

```sh
cargo run --release
```

Run the test suite with `cargo test`. On Linux, an X11 or Wayland development
library and a system graphics driver are required. The Windows build is a
portable executable; the Linux build is a portable executable plus a desktop
entry and scalable cat icon. Linux users can install these files from the
extracted archive with:

```sh
mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/scalable/apps
install -m 755 gameconsole ~/.local/bin/gameconsole
install -m 644 gameconsole.desktop ~/.local/share/applications/
install -m 644 gameconsole.svg ~/.local/share/icons/hicolor/scalable/apps/gameconsole.svg
```

No signed installer, AppImage, or distribution package is currently produced.

## Publishing a release

Push a version tag (for example `v0.2.0`) to trigger the release workflow. It
builds Windows and Linux portable archives and publishes them to a GitHub
Release. Tags containing a hyphen (such as `v0.2.0-rc.1`) create prereleases.
Releases are not code-signed.

## Data location

The app creates `GameConsole/library.sqlite3` under the platform's local
application-data directory (`%LOCALAPPDATA%` on Windows and the user's local
data directory on Linux). SQLite write-ahead logging is enabled. Back up this
directory to preserve the catalog and preferences.

## Integration and safety notes

Scanning is best-effort and reads local files only. It never authenticates to
store accounts, downloads metadata, or installs/uninstalls games. Store
manifest formats vary; unrecognized or incomplete records are skipped. The
optional folder scan is bounded to four levels and 5,000 entries, but broad
folders can still take time. Review imported paths before launching them.

Non-Steam launch targets must point to an existing executable, and their
working directory must exist. Arguments are passed as separate process
arguments (quotes group text; no shell expansion occurs). Steam URI launching
depends on the Steam protocol handler being installed. Playtime only covers detected process trees launched from this app while it is
running; external launches and time while GameConsole is closed are not counted.
Steam URI launches update last-played time and track duration only when the game
executable is detected under its known install folder. Artwork is local-only;
store cover metadata is used only when a local image path is available.

The game catalog, settings, and playtime are local. Automatic cloud sync,
account sign-in, store APIs, achievements, and background playtime recovery
are not implemented.
