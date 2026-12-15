# iOS devices

## Goal and scope

Fushi shows an iPhone, iPad or iPod touch plugged in over USB the way Finder
shows a device: a row under Sidebar ▸ Locations with an Eject button, and its
media folder browsed like any folder. It talks to the device through
libimobiledevice, the library GVfs and Nautilus use, which it opens at run
time (`src/idevice/imobiledevice.rs`). The same code runs on Linux and macOS.
Without the library Fushi runs as usual and shows no device.

Fushi only reads the device. It lists folders, reads file info and free space,
and copies items off the device. It never pairs, writes, renames or deletes on
it, and it starts no service but AFC.

This document covers the layers, what the window does with them and
how to check them on a real device. Of Finder's device page only the General
header and rows exist; its Music, Files and backup tabs and app file sharing
(house_arrest, which needs installation_proxy to list the apps) are not built.

## Reader

An engineer who changes `src/idevice/`, or the window code that lists a
device folder (`live.rs`, `window.rs`, `sidebar.rs`, `bars.rs`).

## Inputs and outputs

- **Input:** libimobiledevice 1.3 or later, with libplist and libusbmuxd.
  `platform::IMOBILEDEVICE` names the files Fushi opens: the soname
  `libimobiledevice-1.0.so.6` on Linux (in nix, `pkgs.libimobiledevice` on the
  library path), Homebrew's `libimobiledevice-1.0.6.dylib` on macOS
  (`brew install libimobiledevice`).
- **Input:** usbmuxd's socket, `/var/run/usbmuxd`. macOS runs usbmuxd itself;
  on Linux the `usbmuxd` package starts it when a device is plugged in.
- **Input:** the pair record usbmuxd keeps for each device that trusts this
  computer. A device that never trusted it has none, and Fushi does not make
  one.
- **Input:** Settings ▸ Sidebar ▸ «CDs, DVDs, and iOS Devices»
  (`sidebar_ios_devices`, on by default as in Finder).
- **Output:** a sidebar row per device, `afc://<udid>/<path>` locations (GVfs's
  scheme for the same files), and copies of device items in local folders.

## The layers

1. **The library** (`imobiledevice.rs`). `dlopen` opens libimobiledevice and
   `dlsym` takes each function Fushi calls from it; libplist's and
   libusbmuxd's come through the same handle, since the library links them.
   A missing function leaves the library unused, as if it were not installed.
   Nothing else of the library is called. In particular:
   - `idevice_events_subscribe` pushes each attach and detach, so nothing
     polls; libusbmuxd reconnects to usbmuxd by itself.
   - `lockdownd_client_new`, never `lockdownd_client_new_with_handshake`:
     the handshake pairs a device that has no pair record, and Fushi must not.
     Before a session lockdownd answers `DeviceName` and `ProductVersion`.
   - `lockdownd_start_session` takes the `HostID` Fushi reads from the pair
     record (`usbmuxd_read_pair_record`); no record is `MissingPairRecord`.
     In the session Fushi reads `ProductType`, `com.apple.disk_usage` and the
     battery level, then `lockdownd_start_service` starts `com.apple.afc`,
     the only service Fushi starts.
   - AFC: `afc_read_directory`, `afc_get_file_info`, `afc_get_device_info`,
     and `afc_file_open` read-only with `afc_file_read` and `afc_file_close`.
     The library's write calls are never taken.
   - Values come back as libplist nodes; `plist_to_bin` hands them to
     `src/plist.rs`, Fushi's property list reader, shared with saved searches.
2. **The registry** (`idevice/mod.rs`). Each attach describes the device on
   a thread of its own: its name, and whether it can be read (`Access`:
   ready, not trusted, locked, disconnected). lockdownd's error numbers give
   the access. A locked or untrusted device is described again every
   3 seconds until it can be read. One AFC connection per device is kept for
   browsing and reopened after an error; a copy opens its own.

## What the window does

1. The sidebar lists each device after the disks, with the `Iphone` symbol and
   an Eject button. Eject closes its connection and hides it until it is
   plugged in again.
2. A device folder lists through `live::use_device_folder`. Its items carry
   their `afc://` URI as their path; a folder opens in place, and the path bar
   starts at the device.
3. The status bar shows the item count and the device's free space (AFC's
   `FSFreeBytes`).
4. A folder that cannot be read shows why in its place: not trusted, locked,
   disconnected, or unreadable (`device_problem` in `window.rs`, strings
   `device-*`).
5. The place is read-only (`Abilities::READ_ONLY`): every menu item that
   creates, renames, tags or removes is disabled, and `ops` refuses a relative
   path, which a device item would be.
6. File ▸ Get Info on a device's root, with nothing selected, opens the
   device page (`device_page.rs`): the device's name, model
   (`idevice::model_name`), capacity and battery, its iOS version, and a
   capacity bar. Get Info on a device item stays disabled.
7. A drop or a paste of device items into a local folder copies them off the
   device in a progress window job, as one Undo step; a taken name keeps both.
   Opening a device file copies it into a temporary folder and opens that copy.

## Check it on a device

1. Run the unit tests: `cargo test idevice`.
2. With a device plugged in, unlocked and trusting this computer, run the
   opt-in live test: `cargo test live_device -- --ignored --nocapture`. It
   only reads: the description, the media root, free space and one file.
3. Open Fushi, click the device under Locations, open a folder, go Back and
   Forward, and copy an item to a local folder.

## Measured on an iPhone 4 (iOS 7.1.2)

- The device negotiates TLS 1.2 with `TLS_RSA_WITH_AES_128_CBC_SHA` and asks
  for the client certificate; libimobiledevice 1.4.0 on OpenSSL 4 (Homebrew)
  completes that session.
- `ProductType` needs the session (`GetProhibited` before it).
- AFC needs no TLS on this device (`EnableServiceSSL` false).
- The media root holds `DCIM`, `Downloads`, `Books`, `PhotoData`, `Purchases`,
  `Recordings`, `iTunes_Control` and a few app folders.

## Sources

1. libimobiledevice, `src/lockdown.c`, `src/afc.c`, `src/afc.h`:
   <https://github.com/libimobiledevice/libimobiledevice>
2. libusbmuxd, `src/libusbmuxd.c`: <https://github.com/libimobiledevice/libusbmuxd>
3. go-ios: <https://github.com/danielpaulus/go-ios>
4. pymobiledevice3: <https://github.com/doronz88/pymobiledevice3>
5. libimobiledevice's headers, `include/libimobiledevice/lockdown.h` and
   `afc.h`, release 1.4.0.
6. Apple, the Eject button of a device in Finder's sidebar:
   <https://support.apple.com/guide/mac-help/mchl4bd77d3a/mac>
7. Apple, Finder Settings ▸ Sidebar («CDs, DVDs, and iOS Devices»):
   <https://support.apple.com/guide/mac-help/mchld88ac7da>
8. Apple, the «Trust This Computer» alert: <https://support.apple.com/en-us/109054>
