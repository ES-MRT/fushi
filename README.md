# Fushi

Fushi is a 1:1 recreation of the macOS Finder, written in Rust on
[BarrierKit](https://github.com/ES-MRT/barrierkit) (BK). It is the file
manager of the Malaysia desktop and ships as a Linux app with the app id
`org.malaysia.Fushi`.

This page tells you how to build, install and run Fushi. The rules for every
change are in [`AGENTS.md`](AGENTS.md); the status of each Finder feature is in
the [feature catalogue](docs/finder-behavior/feature-catalogue.md).

## Build and run on Linux

You need a Wayland session (GNOME, KDE Plasma or Malaysia; X11 does not work)
and a GPU with a Vulkan driver: BK draws with Vulkan through Skia. The first
build outside Nix compiles Skia from source, because Freya's prebuilt Skia
does not match BK's features. The flake uses BK's prebuilt `skia-binaries`.

### With BK's nix shell

BK supports this way. Install Nix with flakes
([nixos.org/download](https://nixos.org/download)), clone both repositories
side by side, and run Fushi inside the shell, where it finds its libraries and
Mesa's Vulkan driver:

```sh
git clone https://github.com/ES-MRT/barrierkit.git
git clone https://github.com/ES-MRT/fushi.git
cd fushi && nix develop ../barrierkit
cargo run --release
```

### On NixOS

`flake.nix` builds `packages.<system>.default`: the binary, the desktop entry,
the D-Bus services, the user unit, the icons, the metainfo and the tool
provider, with `/usr/bin/fushi` replaced by the store path.
It builds with [crane](https://crane.dev) in two derivations, the
dependencies and then Fushi, so a change to Fushi's code does not rebuild the
dependencies.

1. Build it: `nix build github:ES-MRT/fushi`.
2. To install it, add the flake as an input of your system and pass the
   package to Malaysia's NixOS module as `programs.malaysia.fushi.package`.

### With distro packages

Use this way to install Fushi as a desktop app.

1. Install the build tools, the libraries BK links, libheif 1.17 or newer and
   its HEVC decoder for HEIF pictures, and the services Fushi
   uses at run time (the MIME database, an icon theme, UDisks2, `fusermount3`, bubblewrap for
   thumbnails, GVfs for Connect to Server and Network, `tar` for expanding
   archives, libcurl for the iOS update check, usbmuxd for iOS devices):

   | Distro | Command |
   |---|---|
   | Fedora | `sudo dnf install gcc gcc-c++ clang clang-devel git curl python3 ninja-build pkgconf-pkg-config fontconfig-devel freetype-devel wayland-devel libxkbcommon-devel libheif-devel vulkan-loader mesa-vulkan-drivers shared-mime-info hicolor-icon-theme adwaita-icon-theme udisks2 fuse3 bubblewrap gvfs tar libcurl usbmuxd` |
   | Debian, Ubuntu | `sudo apt install build-essential clang libclang-dev git curl python3 ninja-build pkg-config libfontconfig-dev libfreetype-dev libwayland-dev libxkbcommon-dev libheif-dev libheif-plugin-libde265 libvulkan1 mesa-vulkan-drivers shared-mime-info hicolor-icon-theme adwaita-icon-theme udisks2 fuse3 bubblewrap gvfs tar libcurl4 usbmuxd` |
   | Arch | `sudo pacman -S --needed base-devel clang git curl python ninja pkgconf fontconfig freetype2 wayland libxkbcommon libheif vulkan-icd-loader shared-mime-info hicolor-icon-theme adwaita-icon-theme udisks2 fuse3 bubblewrap gvfs tar curl usbmuxd`, plus `vulkan-radeon`, `vulkan-intel` or `nvidia-utils` |

   Fedora's libheif has no HEVC decoder: an iPhone's HEIC picture also needs
   `libheif-freeworld` from [RPM Fusion](https://rpmfusion.org).

2. Install Rust with [rustup](https://rustup.rs). `rust-toolchain.toml` picks
   stable; distro `rustc` packages may be too old: Fushi needs Rust 1.98 or newer.
3. Build and run:

   ```sh
   git clone https://github.com/ES-MRT/fushi.git
   cd fushi && cargo build --release && ./target/release/fushi
   ```

4. Install the binary, desktop entry, D-Bus services, user unit, icons and
   metainfo, and the tool provider Malaysia's AI tools read, into your home.
   Run this from the repository root:

   ```sh
   install -Dm755 target/release/fushi ~/.local/bin/fushi
   mkdir -p ~/.local/share/applications ~/.local/share/dbus-1/services ~/.local/share/malaysia/tool-providers ~/.config/systemd/user
   sed "s|^Exec=fushi|Exec=$HOME/.local/bin/fushi|" data/org.malaysia.Fushi.desktop > ~/.local/share/applications/org.malaysia.Fushi.desktop
   for service in org.freedesktop.FileManager1 org.malaysia.Fushi org.malaysia.Fushi.Tools; do
     sed "s|^Exec=/usr/bin/fushi|Exec=$HOME/.local/bin/fushi|" data/$service.service > ~/.local/share/dbus-1/services/$service.service
   done
   sed "s|^ExecStart=/usr/bin/fushi|ExecStart=$HOME/.local/bin/fushi|" data/fushi.service > ~/.config/systemd/user/fushi.service
   systemctl --user daemon-reload && systemctl --user enable --now fushi.service
   install -Dm644 data/icons/hicolor/scalable/apps/org.malaysia.Fushi.svg -t ~/.local/share/icons/hicolor/scalable/apps
   install -Dm644 data/icons/hicolor/symbolic/apps/org.malaysia.Fushi-symbolic.svg -t ~/.local/share/icons/hicolor/symbolic/apps
   install -Dm644 data/org.malaysia.Fushi.metainfo.xml -t ~/.local/share/metainfo
   install -Dm644 data/org.malaysia.Fushi.provider -t ~/.local/share/malaysia/tool-providers
   busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig
   ```

   To remove Fushi, disable the unit and delete these files. A file manager
   that already runs (Nautilus, Dolphin) keeps `org.freedesktop.FileManager1`;
   quit it first (`nautilus -q`). What each file does is in
   [linux-integration.md §14](docs/linux-integration.md#14-packaging).

To check what works on your machine, follow
[First launch on Linux](docs/testing.md#first-launch-on-linux).

### Without Malaysia

What the compositor draws comes through Malaysia's private `limitless_*`
protocols ([BK chapter 18](https://github.com/ES-MRT/barrierkit/blob/main/docs/barrierkit/18-platform.md#wayland-protocols)),
so GNOME and KDE Plasma show less:

| Part | GNOME, KDE Plasma | Malaysia |
|---|---|---|
| Window, views, sidebar, file operations, Open With, volumes, tags, tabs, Settings | Yes | Yes |
| Sidebar and toolbar glass, Liquid Glass controls, scroll edge effect | A flat fill | The compositor's (`limitless_effects_v1`) |
| Finder's menu bar | GNOME: none (use shortcuts and context menus). KDE: in a Global Menu widget | Malaysia's menu bar |
| Popover arrow, full screen focus bar | A plain popup; no focus bar | Yes (`limitless_window_style_v1`, `limitless_focus_manager_v1`) |
| Content search | GNOME: LocalSearch. KDE: names only | The session's indexer |

## BarrierKit version and macOS

The BK pin, the local BK patch and the macOS test build are in
[AGENTS.md, «Build, run and check»](AGENTS.md#build-run-and-check).

## Where things are

- `src/`: one module per feature; `src/platform/mod.rs` picks the Linux body
  (`linux.rs` and its freedesktop parsers) or the macOS one (`macos/`).
- `i18n/{en,es}/fushi.ftl`: visible text. `data/`: the files Fushi installs.
- [`docs/testing.md`](docs/testing.md): the bench against Finder, the first
  launch on Linux, and the Linux box (`scripts/`).
- [`docs/linux-integration.md`](docs/linux-integration.md): the Linux spec
  behind each Finder feature, and the files Fushi ships.
- `src/tools/`: the tools AI clients call through Malaysia
  ([linux-integration.md §16](docs/linux-integration.md#16-tools-for-ai-clients)).
- `src/bring/`: `fushi --bring`, the copy of another computer's files
  ([linux-integration.md §18](docs/linux-integration.md#18-files-from-another-computer)).
- [`docs/finder-window.md`](docs/finder-window.md),
  [`docs/finder-menus.md`](docs/finder-menus.md),
  [`docs/finder-behavior/`](docs/finder-behavior/): Finder, measured.
- [`docs/desktop.md`](docs/desktop.md), [`docs/split-view.md`](docs/split-view.md):
  the desktop, and Split View (a Linux extra).
- [`docs/ios-devices.md`](docs/ios-devices.md): iPhones, iPads and iPods over
  USB and Wi-Fi, read through Fushi's own client (`src/idevice/`).
- [`docs/barrierkit-gaps.md`](docs/barrierkit-gaps.md): what Finder needs from
  BK. [`docs/baseline.md`](docs/baseline.md): performance with 10,000 items.

## License

MIT. See [LICENSE](LICENSE).
