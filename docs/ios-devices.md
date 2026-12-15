# iOS devices

## Goal and scope

Fushi shows an iPhone, iPad or iPod touch plugged in over USB the way Finder
shows a device: a row under Sidebar ▸ Locations with an Eject button, and its
media folder browsed like any folder. It talks to the device with its own
client in `src/idevice/`, written from scratch: no libimobiledevice, no GVfs
backend and no new crate. The same code runs on Linux and macOS.

Fushi only reads the device. It lists folders, reads file info and free space,
and copies items off the device. It never pairs, writes, renames or deletes on
it, and it starts no service but AFC.

This document covers the protocol layers, what the window does with them and
how to check them on a real device. Of Finder's device page only the General
header and rows exist; its Music, Files and backup tabs and app file sharing
(house_arrest, which needs installation_proxy to list the apps) are not built.

## Reader

An engineer who changes `src/idevice/`, or the window code that lists a
device folder (`live.rs`, `window.rs`, `sidebar.rs`, `bars.rs`).

## Inputs and outputs

- **Input:** usbmuxd's socket, `/var/run/usbmuxd`, on both systems. macOS runs
  usbmuxd itself; on Linux the `usbmuxd` package starts it when a device is
  plugged in.
- **Input:** the pair record usbmuxd keeps for each device that trusts this
  computer. A device that never trusted it has none, and Fushi does not make
  one.
- **Input:** Settings ▸ Sidebar ▸ «CDs, DVDs, and iOS Devices»
  (`sidebar_ios_devices`, on by default as in Finder).
- **Output:** a sidebar row per device, `afc://<udid>/<path>` locations (GVfs's
  scheme for the same files), and copies of device items in local folders.

## The layers, from the socket up

1. **Property lists** (`src/plist.rs`, shared with saved searches). usbmuxd
   and lockdownd speak XML property lists; the pair record comes as a binary
   one. Fushi writes XML and reads both.
2. **usbmuxd** (`usbmux.rs`). Each message is a 16-byte little-endian header
   (length, version 1, type 8, tag) and an XML plist. `Listen` keeps the
   socket open and usbmuxd pushes `Attached` and `Detached`, so nothing polls.
   `Connect` turns a socket into a pipe to a TCP port on the device; the port
   goes in network byte order. `ReadPairRecord` and `ReadBUID` give what the
   session needs; they work for the logged-in user, without root.
3. **lockdownd** (`lockdown.rs`), port 62078. Each message is a 4-byte
   big-endian length and an XML plist. Before a session it answers
   `DeviceName`, `DeviceClass` and `ProductVersion`. `StartSession` with the
   pair record's `HostID` and the system BUID turns TLS on; in the session
   Fushi reads `ProductType`, `com.apple.disk_usage` and the battery level,
   then `StartService` for `com.apple.afc` gives a port. `ALLOWED` names the
   only services Fushi starts.
4. **TLS** (`tls.rs`, `crypto.rs`). The session uses the pair record's host
   certificate as the client certificate. Fushi's client offers TLS 1.2,
   falls back to 1.1 or 1.0 when the device picks them, and offers RSA key
   exchange with AES-CBC and HMAC-SHA1 (`TLS_RSA_WITH_AES_128_CBC_SHA`,
   `..._256_...`), which every iOS since 3 speaks. The device's certificate
   must equal the pair record's `DeviceCertificate`. The SHA, HMAC, PRF, AES
   and RSA code is in `crypto.rs`, checked against the FIPS and RFC vectors in
   its tests.
5. **AFC** (`afc.rs`). Each packet is a 40-byte header (`CFA6LPAA`, total
   length, header length, packet number, operation) and its fields. Fushi uses
   ReadDir, GetFileInfo, GetDeviceInfo, FileOpen read-only, FileRead and
   FileClose. The write operations exist only under `cfg(test)`, for the live
   test below.
6. **The registry** (`idevice/mod.rs`). One thread listens to usbmuxd and
   describes each device as it attaches: its name and kind, and whether it
   can be read (`Access`: ready, not trusted, locked, disconnected). A locked
   or untrusted device is described again every 3 seconds until it can be
   read. One AFC connection per device is kept for browsing and reopened after
   an error; a copy opens its own.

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
   reads the media root, then writes and removes two small files inside a new
   `/Fushi-Lab-test` folder; it stops if that folder exists.
3. Open Fushi, click the device under Locations, open a folder, go Back and
   Forward, and copy an item to a local folder.

## Measured on an iPhone 4 (iOS 7.1.2)

- The device negotiates TLS 1.2 with `TLS_RSA_WITH_AES_128_CBC_SHA` and asks
  for the client certificate; the handshake and StartSession take about
  43 ms.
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
5. RFC 5246 (TLS 1.2), RFC 2246 (TLS 1.0), RFC 8017 (PKCS #1), FIPS 197 (AES),
   FIPS 180-4 (SHA).
6. Apple, the Eject button of a device in Finder's sidebar:
   <https://support.apple.com/guide/mac-help/mchl4bd77d3a/mac>
7. Apple, Finder Settings ▸ Sidebar («CDs, DVDs, and iOS Devices»):
   <https://support.apple.com/guide/mac-help/mchld88ac7da>
8. Apple, the «Trust This Computer» alert: <https://support.apple.com/en-us/109054>
