# Copyra

Clipboard history for Windows and Linux. Copy as usual, press **Win+V**, type to search and click what you need. Copyra remembers text, images and files, keeps them on this computer only, and lets you save the ones you reuse into folders. It never records copies that password managers mark as private. Works offline. No account, no cloud. Part of the [NIMVORO](https://github.com/GrigoryyKach/nimvoro) suite.

![History](assets/screenshots/dark-en-history.png)

## Features

- **History** of text (with HTML formatting), images and files. A duplicate moves to the top. Defaults: 200 items, no age limit; Settings offers 50 to 2000 items and "older than 1/7/30/90 days".
- **Search** looks at the first 16 KB of each text, file names, and the names and folders of saved items. Every word must match; it is case-insensitive and works for Cyrillic.
- **Saved** folders: save an item with Ctrl+S or the folder button, give it a name if you like. Saved items own a copy of their data and are never removed by the history limits.
- **Keyboard**: Up/Down/PgUp/PgDn, Enter copies, Shift+Enter copies as plain text, Ctrl+1..9 copies that row, Ctrl+Tab switches History/Saved, Ctrl+S saves, Shift+Delete deletes, Esc closes. The shortcuts work in any keyboard layout.
- **Pause** from the window or the tray (15 minutes, 1 hour, until resumed). The pause survives a restart.
- Copyra never pastes for you: it puts the item on the clipboard and closes; press Ctrl+V.

## The shortcut (Windows)

The default is Win+V. Windows owns that key, so Copyra takes it only while it runs: it tries `RegisterHotKey` first, and for exactly Win+V (which Windows refuses) installs a low-level keyboard hook. The hook looks at the **V key while a Win key is held and Ctrl, Shift and Alt are up**. Everything else is passed on untouched and never stored or logged; the callback only compares and posts a message. Nothing in Windows is changed (no registry policy), so quitting Copyra brings the Windows clipboard panel back. Any other shortcut can be chosen in Settings.

Known limit: while a window running **as administrator** is in front, Windows does not show its keys to a normal program, and Win+V opens the Windows panel. Choose another shortcut if you work in such programs.

## Privacy

Everything stays on this computer. The only network request is the optional check for updates on GitHub.

- Never recorded: copies marked `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory = 0` or `Clipboard Viewer Ignore` (Windows), `x-kde-passwordManagerHint = secret` or `CLIPBOARD_STATE = sensitive` (Linux), blank text, Copyra's own copies, and anything while paused.
- On Windows every data file is encrypted with DPAPI for the current user; on Linux the folder is `0700` and the files `0600`. This protects against other users and against a copied disk, **not** against programs running as you. The data cannot be read after moving the folder to another PC or account.
- Linux: the password-manager check reads the two markers with `wl-paste` (Wayland) or `xclip` (X11). Without those tools the check is skipped.

## Limits

Text 5 MB; images 64 megapixels and 32 MB as PNG; all history images together 500 MB (the oldest images go first); HTML 1 MB. An item over a limit is skipped whole, never cut.

## Data

`%APPDATA%\Copyra` (Linux `~/.config/Copyra`, or the folder in `COPYRA_DATA_DIR`): `config.json`, `history.dat`, `saved.dat` and `blobs/`. Files are written atomically; a damaged or newer file is moved aside as `name.bad-<time>` and Settings says so.

## How it works

One executable, two kinds of process. The **daemon** (`--background`) owns the tray icon, the shortcut and the clipboard watcher (`AddClipboardFormatListener`), is the only writer of the data, and sleeps in a message loop. The **window** (`--window`) is a separate egui process that reads the files and asks the daemon, over a named pipe (Unix socket on Linux) and with ids only, to change anything; it exits when closed, so it holds no memory in the background.

## Linux

X11: the shortcut is an `XGrabKey`, the watcher uses XFixes selection events. Wayland: a program cannot grab keys, so bind a system shortcut to `copyra --show`; the watcher is a `wl-paste --watch` child that only tells the daemon that something changed (install `wl-clipboard`). **The Linux side and Wayland were not run on a real machine** (the build is checked by CI); pure parts are covered by tests.

## Build

Rust 2021, eframe/egui 0.37, `tray-icon`, `windows-sys`, `x11rb` and `arboard` on Linux.

```powershell
cargo build --release   # target\release\Copyra.exe (target/release/Copyra on Linux)
cargo test
```

Locally the GNU toolchain is used; CI (`.github/workflows/release.yml`) builds with MSVC and on Ubuntu 22.04 when a `vX.Y.Z` tag is pushed and publishes `Copyra-win-x64.zip` and `Copyra-linux-x64.tar.gz`. On Linux: `sudo apt install build-essential pkg-config libgtk-3-dev libayatana-appindicator3-dev libxkbcommon-dev libwayland-dev libx11-dev libxcb1-dev libxdo-dev`.

### Test tooling (`tools/`)

- `cargo test`: store, limits, search, duplicates, broken and newer files, orphans, DPAPI, DIB/PNG/HDROP conversion, privacy flags, the hook decision function, shortcut parsing, interface strings and click tests of the rows.
- `cargo build --features selftest` adds `--selftest` (a real watcher test: text, HTML, PNG, DIB, files, private markers, a burst, pause, a 4K image) and `--on-desktop <name> <args>` (runs a copy on a hidden desktop). The self-test refuses to touch any clipboard unless it is inside a private window station or the Windows Sandbox VM. `tools/run-selftest-sandbox.ps1` runs it in a throwaway Sandbox with clipboard redirection off.
- `--window --demo` with `COPYRA_DATA_DIR` shows invented data; `COPYRA_SHOT=<png>` saves the window's own frame (`tools/shots.sh`). Nothing is read from the screen, the clipboard is never touched.

## Support

If you find this app useful, you can support its development: <https://donatello.to/MicsGame>

![Support QR](assets/support-qr.png)

## Updates

Without the launcher, the **Update** button updates the app by itself: it downloads the release archive from GitHub, checks its SHA-256 against the digest GitHub publishes, swaps the files (the old ones become `*.old`; any failure rolls back) and restarts the daemon.

## Licence

MIT, see [LICENSE](LICENSE). The bundled IBM Plex fonts are licensed under the SIL Open Font License 1.1 (`assets/fonts/OFL.txt`). The interface icons are [Lucide](https://lucide.dev) (ISC, `assets/fonts/LICENSE-lucide.txt`).
