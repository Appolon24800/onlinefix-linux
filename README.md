[Русский README](README_ru.md)

# OnlineFix Linux

OnlineFix Linux is a Linux launcher for Windows games that use custom multiplayer fixes. The Rust and GPUI rewrite targets Wayland and X11 and keeps the launch behavior that the original launcher used.

## Current v1 work

- Automatic discovery of OnlineFix games in configured folders and Steam libraries
- Manual executable selection
- OnlineFix, FreeTP, Photon Launcher, and EOSFix detection
- Proton selection and Steam Runtime support
- Steam overlay, WineD3D, native Wayland, and per-game environment variables
- Debug launch logs and game stop actions
- Desktop and application menu shortcuts
- Steam artwork lookup with optional SteamGridDB artwork
- Dark UI with a red accent and a game library view

Game and launcher settings use a new versioned TOML file under the platform configuration directory. The old INI files are not imported.

Game downloads and installer integration are planned for a later milestone.

## Build

This project uses Rust 1.100.0 and a pinned GPUI fork revision.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --release --workspace --locked
```

The release binary is `target/release/onlinefix-linux`. A game executable or folder can be added from a script with `onlinefix-linux --add-path=/path/to/game`. Desktop shortcuts use the `--game-id` option.

## Packaging

Packaging files are under `packaging/`. Tagged builds also produce a standalone release archive through GitHub Actions.

- AUR uses `packaging/aur/PKGBUILD`.
- Flatpak uses `packaging/flatpak/com.appolon.OnlineFixLinux.yml`.
- AppImage uses `scripts/build-appimage.sh` and requires `appimagetool`.
