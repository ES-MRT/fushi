# iOS devices

## Goal and scope

Fushi shows an iPhone, iPad or iPod touch plugged in over USB, or reached
over Wi-Fi, the way Finder shows a device: a row under Sidebar ▸ Locations with an Eject button, and its
media folder browsed like any folder. It talks to the device with its own
client of the device protocols (`src/idevice/`), written from the open
reverse-engineering work listed under Sources: no Apple framework and no
device library. The same code runs on Linux and macOS.

Fushi reads the device, backs it up to this computer, and asks Apple about
its software. The one setting it writes is Finder's «Show this iPhone when
on Wi-Fi». It never pairs, and in the window it does not restore, erase,
update, encrypt or sync; those controls are drawn and held (below), and the
restore, backup restore and encryption code runs only against the device
the tests play. It starts lockdownd
sessions and four services: AFC, notification_proxy and mobilebackup2 for a
backup, and installation_proxy to list apps.

This document covers the layers, what the window does with them and how to
check them on a real device. Of Finder's device page, the header, the tabs,
the General tab and the storage bar exist; Music, Movies, TV Shows, Photos and
Info show their sync switch only.

## Reader

An engineer who changes `src/idevice/`, or the window code that lists a
device folder (`live.rs`, `window.rs`, `sidebar.rs`, `bars.rs`).

## Inputs and outputs

- **Input:** libcurl 4 (`platform::CURL`) for Apple's HTTPS servers only:
  the system's copy on macOS, `libcurl.so.4` on Linux. Without it the device
  page cannot check for updates; everything else works.
- **Input:** usbmuxd's socket, `/var/run/usbmuxd`, or the one
  `USBMUXD_SOCKET_ADDRESS=UNIX:<path>` names, as libusbmuxd reads it
  (source 2). macOS runs usbmuxd itself;
  on Linux the `usbmuxd` package starts it when a device is plugged in.
  Tests default to a socket and a Wi-Fi list of their own, so `cargo test`
  never reaches a real device.
  Fushi finds Wi-Fi devices itself (`wifi.rs`, below): the Linux `usbmuxd`
  daemon lists USB devices only, and Apple's on macOS did not find an
  iPhone 4 on Wi-Fi alone (measured below).
- **Input:** the pair record usbmuxd keeps for each device that trusts this
  computer. A device that never trusted it has none, and Fushi does not make
  one.
- **Input:** Settings ▸ Sidebar ▸ «CDs, DVDs, and Devices»
  (`sidebar_ios_devices`, on by default as in Finder).
- **Output:** a sidebar row per device, `afc://<udid>/<path>` locations (GVfs's
  scheme for the same files), and copies of device items in local folders.

## The layers, from the socket up

1. **Property lists** (`src/plist.rs`, shared with saved searches). usbmuxd,
   lockdownd and the services speak property lists; the pair record and most
   replies come as binary ones. Fushi writes XML and reads both.
   - **usbmuxd** (`usbmux.rs`). Each message is a 16-byte little-endian
     header (length, version 1, type 8, tag) and an XML plist. `Listen`
     keeps the socket open and usbmuxd pushes `Attached` and `Detached`, so
     nothing polls; its own network devices are left out (`wifi.rs` is the
     one source of those). `Connect` turns a socket into a pipe to a TCP
     port on the device; the port goes in network byte order.
     `ReadPairRecord` and `ReadBUID` give what the session needs; they work
     for the logged-in user, without root.
   - **lockdownd** (`lockdown.rs`), port 62078, through usbmuxd on USB and
     straight over TCP to the address the browse found on Wi-Fi; USB wins
     when both are up. Each message is a 4-byte big-endian length and an XML
     plist. `QueryType` opens; nothing pairs. Before a session lockdownd
     answers `DeviceName` and `ProductVersion` (`ProductType` is
     `GetProhibited`). `StartSession` with the pair record's `HostID` and
     the system BUID turns TLS on; a device without a pair record is
     `MissingPairRecord`. In the session Fushi reads `ProductType`,
     `com.apple.disk_usage`, the battery level and the settings, sets only
     `EnableWifiConnections` (`SetValue`), and `StartService` gives a port
     for the services in `ALLOWED`; mobilebackup2's carries the pair
     record's `EscrowBag`. A service whose reply has `EnableServiceSSL` is
     wrapped in TLS too. A device that pauses mid-message is waited for up
     to a minute (`read_whole`); a DeviceLink receive that hears nothing in
     10 seconds is idle, not an error.
   - **TLS** (`tls.rs`, `crypto.rs`). The session uses the pair record's
     host certificate as the client certificate. Fushi's client offers
     TLS 1.2, falls back to 1.1 or 1.0 when the device picks them, and
     offers RSA key exchange with AES-CBC and HMAC-SHA1
     (`TLS_RSA_WITH_AES_128_CBC_SHA`, `..._256_...`), which every iOS since 3
     speaks. The device's certificate must equal the pair record's
     `DeviceCertificate`. The SHA, HMAC, PRF, AES and RSA code is in
     `crypto.rs`, checked against the FIPS and RFC vectors in its tests.
   - **AFC** (`afc.rs`). Each packet is a 40-byte header (`CFA6LPAA`, total
     length, header length, packet number, operation) and its fields. Fushi
     uses ReadDir, GetFileInfo, GetDeviceInfo, FileOpen, FileRead,
     FileClose, and FileLock for the backup's sync lock. It has no write,
     rename or remove operation.
   - **Services** (`services.rs`). installation_proxy's `Browse` with
     `ApplicationType` User lists the apps; those with
     `UIFileSharingEnabled` are the Files tab's. `Backup2` holds a backup's
     connections: notification_proxy (`PostNotification` of iTunes' sync
     notifications), AFC with iTunes' sync lock (`/com.apple.itunes.lock_sync`
     opened `r+`, `LOCK_EX | LOCK_NB`), and mobilebackup2: DeviceLink's
     version exchange (`DLVersionsOk` 300, `DLMessageDeviceReady`), then
     `Hello` with protocols 2.0 and 2.1. Its messages are
     `DLMessageProcessMessage` arrays; status answers are
     `DLMessageStatusResponse` with `___EmptyParameterString___` for an empty
     part. Dropping it releases the lock and sends `DLMessageDisconnect` and
     notification_proxy's `Shutdown`.
2. **The backup** (`backup.rs`). The host writes `Info.plist` into
   `<root>/<udid>/`, sends `Backup`, then serves the device's DeviceLink
   messages (`serve`) until `DLMessageProcessMessage`: it sends the files the
   device asks for, writes the files it uploads, and makes, moves, copies and
   removes inside that device's backup folder only (`inside` refuses `..`,
   absolute paths and another device's folder). A backup counts once its
   `Status.plist` says `SnapshotState` `finished`; its `Date` is the page's
   last backup. A device's backup folder is its owner's alone (mode 0700).
   The root is
   `platform::backups_dir` (`$XDG_DATA_HOME/fushi/backups` on Linux, Fushi's
   own folder under `~/Library/Application Support` on macOS), or
   `FUSHI_BACKUP_DIR` when set.
3. **Apple's servers** (`curl.rs`, `software.rs`). `curl::fetch` sends a
   plain `http://` request with Fushi's own HTTP/1.1 client (one request per
   connection, `Range`, `Content-Length` or chunked bodies, up to five
   redirects) and hands an `https://` one to libcurl, opened at run time
   (`platform::CURL`), which checks the server's certificate. Apple's catalog
   (`https://itunes.apple.com/check/version`, 6 MB, asked for once a day per
   model or by Check for Update) stays on HTTPS: `itunes.apple.com` refuses
   `TLS_RSA_WITH_AES_128_CBC_SHA`, the only kind of suite Fushi's TLS client
   speaks (measured below); `gs.apple.com`
   accepts it, but a client of its own would also need X.509 chain, name and
   date checks against the system's roots, so HTTPS stays with libcurl.
   `software::latest` reads the
   newest release for the model there, as idevicerestore does. Restore's
   first step, `software::signed`, reads `BuildManifest.plist` out of the
   restore image with four byte-range requests (`zip_entry`), builds
   libtatsu's request for the erase identity of the device's board, with its
   ECID, and posts it to `gs.apple.com`: `STATUS=0` means Apple signs it,
   94 or 69 means it does not.
4. **The registry** (`idevice/mod.rs`). Each attach describes the device on
   a thread of its own: its name, and whether it can be read (`Access`:
   ready, not trusted, locked, disconnected). lockdownd's error names give
   the access. A locked or untrusted device is described again every
   3 seconds until it can be read. One AFC connection per device is kept for
   browsing and reopened after an error; a copy opens its own. When a route
   to a device leaves (usbmuxd's `Detached`, the browse losing it), every
   connection open over it is shut at once: a read waiting on a device gone
   from Wi-Fi, or on a usbmuxd that keeps the socket, fails then instead of
   after six 10-second timeouts, and a backup the device left stops.
   usbmuxd reports each device on USB and the browse each on Wi-Fi
   (`Link`); the registry keeps one row per device with the links that reach
   it now, and drops the row when the last one goes. `wifi.rs` asks mDNS for
   `_apple-mobdev2._tcp` from port 5353, which it shares
   with the system's responder (`SO_REUSEADDR`, `SO_REUSEPORT`) in the mDNS
   group, so it also hears a device announce itself when it wakes; where the
   port cannot be shared, it asks with a one-shot query (RFC 6762 §6.7).
   The wait between questions starts at 5 seconds and doubles up to 60 (RFC
   6762 §5.2), and an answer or an announcement shows at once. Without a
   network it opens a new socket and starts over every 60 seconds. The desktop
   window, which has no sidebar, watches for no device.
   A goodbye (a time to live of 0) is ignored. Each answer's instance names
   the device's Wi-Fi address; a device described over USB left that address
   in `wifi-devices` beside the backups folder, which gives its UDID. The
   address that answered becomes the device's Wi-Fi route
   (`lockdown::reach`); its pair record still comes from the real usbmuxd.
   A locked iPhone's Wi-Fi sleeps and wakes about once a minute to announce
   itself for some seconds, so a device leaves at the first question after 150
   seconds unheard. A
   device on Wi-Fi only that cannot be reached yet gets no row: it is
   described again every 3 seconds until it answers or leaves.
5. **Restore** (`restore.rs`). The steps idevicerestore takes for a 32-bit
   IMG3 device from normal mode: Apple's tickets (`tickets`) first, then
   EnterRecovery, the APTicket and the personalized iBEC with `go`, auto-boot
   off, the restore logo, ramdisk, device tree and kernel with `bootx`, then
   the restored service's StartRestore and its data requests (RootTicket,
   KernelCache, DeviceTree, NORData, SystemImageData) until StatusMsg 0.
   `stitch` personalizes an image with its blob as `img3_stitch_component`
   does. Every image is read and personalized before the device leaves
   normal mode, and a failure says where it left the device (`Left`).
   The steps run against a `Restorable`; only the tests' devices implement
   it.

## What the window does

1. The sidebar lists each device after the disks, with the `Iphone` symbol and
   an Eject button. Eject closes its connection and hides it until it is
   plugged in again.
2. A device's root is Finder's device page (`device_page::DeviceView`): the
   header (name, model, capacity, free space, battery), the tabs, and the
   storage bar with Sync. Get Info on the root opens the same page in a window.
   Like Finder's, the page is the whole area beside the sidebar: the preview
   pane, the second split pane and the path and status bars stay hidden
   while it shows and come back with the next folder; View, Group and Action
   are disabled. Below 640 points the page scrolls sideways, and a row's
   second control goes under the first when the form is narrow.
3. General ▸ Software shows the iOS version and checks Apple's catalog when the
   page opens and on Check for Update. Restore runs the signing check and says
   whether Apple signs the newest release; it does not restore.
4. General ▸ Backups shows the device's iCloud and encryption settings, the
   last backup, and Back Up Now, which backs up in a progress window row that
   Stop ends. Manage Backups opens the backups folder.
5. General ▸ Options: Prefer standard definition videos, Automatically sync,
   Manually manage and Convert with its bit rate are this computer's settings
   (`device_*` keys). Show when on Wi-Fi follows the device's
   `EnableWifiConnections` and writes it (lockdownd's `SetValue`) only when
   the person changes the box.
6. The Files tab lists the apps that share files and, as a Linux extra, the
   media folders: one opens as any folder, whose path bar starts at the
   device. A device folder lists through `live::use_device_folder` and is
   read-only (`Abilities::READ_ONLY`); its free space is in the status bar,
   and a folder that cannot be read says why in its place.
7. A drop or a paste of device items into a local folder copies them off the
   device in a progress window job; opening a device file opens a copy in
   an owner-only folder of `platform::opened_dir()`
   (`$XDG_CACHE_HOME/fushi/opened/<pid>/`, `~/Library/Caches/org.malaysia.Fushi/Opened/<pid>/`
   on macOS; on disk, as a video would fill the runtime dir's RAM). Fushi
   cannot tell when the app it opened the copy with closes it, so, as Mail's
   «Remove unedited downloads: When Mail Quits» (source 11), the unedited
   copies go when Fushi exits, and those of a Fushi that was killed go when
   the next one starts. A copy is unedited while its modification time is
   still its folder's stamp, which `idevice::copy_to_open` sets; an edited
   copy stays where it is.
8. Held, drawn disabled: restoring a backup, turning encryption on and
   changing its password (the owner holds them on a real device; the tests
   play them), Configure Accessibility (it writes the device's settings), and
   Sync. Media sync on iOS 7 goes through `com.apple.atc`: an iPhone 4 on
   iOS 7.1.2 opens it with `GrappaSupportInfo` version 1, and expects a
   Grappa handshake and a signed (`.cig`) operation list. The only open signer
   ([rustunes](https://github.com/fbiba/rustunes/blob/main/docs/02-atc-sync-protocol.md),
   from go-tunes) embeds key constants lifted from Apple's binaries and is
   untested below iOS 26, so Fushi syncs no music, movies, TV shows or
   photos. Writing `MediaLibrary.sqlitedb` directly is no way around it:
   every item carries a 57-byte `item_extra.integrity` blob that, per
   rustunes, a host cannot compute.
9. `fushi --phones` and a plan of `fushi --bring` copy the photos and videos of
   a device to a new computer
   ([linux-integration.md §18](linux-integration.md#18-files-from-another-computer)).
   They read over one connection (`idevice::Files`), as one for each file is
   slow over thousands of photos.
10. A device on Wi-Fi only shows in Locations as on USB: browsing, its page
    and Back Up Now work the same. Plugging or unplugging the cable changes no
    row.

## Check it on a device

1. Run the unit tests: `cargo test idevice`. `fake.rs` plays usbmuxd and a
   device on a socket of the test's own, and unplugs the device mid-listing,
   mid-copy and mid-backup in three ways: `Detached` with its connections
   closed (a cable pulled), `Detached` alone (a device gone from Wi-Fi) and
   every socket closed (usbmuxd gone); each fails within seconds, leaves no
   half copy, and the device works again when plugged back. To watch it in a
   window, run `FAKE_MOMENT=listing|copy|backup USBMUXD_SOCKET_ADDRESS=UNIX:<path>
   cargo test fake_usbmuxd -- --ignored` and Fushi with the same
   `USBMUXD_SOCKET_ADDRESS`. The tests also play the held flows
   against scripted devices: a restore in idevicerestore's order, an unplug
   at each stage and where it leaves the device, an unsigned build, a failed
   status; a backup restore with its options and files; encryption on, off
   and with a wrong password.
2. With a device plugged in, unlocked and trusting this computer, run the
   opt-in live tests: `USBMUXD_SOCKET_ADDRESS=UNIX:/var/run/usbmuxd cargo
   test live_ -- --ignored --nocapture`.
   - `live_device` reads the description, the media root, free space and one
     file.
   - `live_software` reads Apple's catalog and asks whether Apple signs the
     newest release; it sends the device's ECID to Apple.
   - `live_backup` backs up into `FUSHI_BACKUP_DIR`, which it requires.
   - `live_wifi` turns «Show when on Wi-Fi» on and waits a minute to see the
     device over Wi-Fi; `live_over_wifi`, with the cable out, waits for it on
     Wi-Fi only, reads it and backs it up.
   - `live_own_wifi`, with the device on USB and Wi-Fi, runs Fushi's own
     browse: it finds the device on Wi-Fi, then sets the USB route aside and
     reads `ProductType` in a TLS session over Wi-Fi.
   - `live_restore_dry_run` asks Apple to sign the newest release, reads the
     recovery images out of the restore image, personalizes the signed ones
     with their real blobs and walks every restore step against a device that
     only records them. Nothing reaches the device but lockdownd reads.
3. Open Fushi and click the device under Locations. Check for Update, Back Up
   Now, then open a media folder from the Files tab, go Back and Forward.

## Measured on an iPhone 4 (iOS 7.1.2)

- The device negotiates TLS 1.2 with `TLS_RSA_WITH_AES_128_CBC_SHA` and asks
  for the client certificate; Fushi's own client completes the session over
  USB and over Wi-Fi.
- AFC, notification_proxy and mobilebackup2 need no TLS on this device
  (`EnableServiceSSL` false).
- `ProductType` needs the session (`GetProhibited` before it).
- Apple's catalog lists iOS 7.1.2 (11D257) as the newest release for
  `iPhone3,1`, and on 2026-12-15 Apple's signing server answers `SUCCESS` for
  it.
- A full backup takes about 9 seconds and 15 MB on this device: iOS 7 sends
  `Manifest.mbdb`, `Manifest.plist`, `Status.plist` and flat blobs.
- Apple signs iOS 7.1.2 with an APTicket and blobs for LLB, iBEC and iBSS
  only; the other images go unpersonalized. The recovery-mode part of a
  restore sends 17 MB in 23 steps.
- With its screen locked, its Wi-Fi sleeps even on a charger: it answers
  no ping, and wakes about every 64 seconds to announce itself for about
  10 seconds before a goodbye.
- On Wi-Fi alone, on a charger, macOS's usbmuxd did not list it in six
  minutes; Fushi's browse found it in 8 seconds, then listed, read free
  space and backed it up over Wi-Fi.
- On 2026-12-15, `openssl s_client -tls1_2 -cipher AES128-SHA` completes
  with `gs.apple.com` and fails with a handshake alert with
  `itunes.apple.com`; the restore image URLs the catalog gives are plain HTTP
  and answer byte ranges.
- No user app on it shares files; the media root holds `DCIM`, `Downloads`,
  `Books`, `PhotoData`, `Purchases`, `Recordings`, `iTunes_Control` and a few
  app folders.

## Sources

1. libimobiledevice, `src/lockdown.c`, `src/afc.c`, `src/afc.h`:
   <https://github.com/libimobiledevice/libimobiledevice>
2. libusbmuxd, `src/libusbmuxd.c`: <https://github.com/libimobiledevice/libusbmuxd>
3. go-ios: <https://github.com/danielpaulus/go-ios>
4. pymobiledevice3: <https://github.com/doronz88/pymobiledevice3>
5. idevicebackup2 (`tools/idevicebackup2.c`), idevicerestore and libtatsu
   (`src/tss.c`): <https://github.com/libimobiledevice>
6. libimobiledevice's headers, `include/libimobiledevice/lockdown.h` and
   `afc.h`, release 1.4.0; `src/device_link_service.c`,
   `src/mobilebackup2.c`, `src/notification_proxy.c`,
   `src/installation_proxy.c`.
7. Apple, the Eject button of a device in Finder's sidebar:
   <https://support.apple.com/guide/mac-help/mchl4bd77d3a/mac>
8. Apple, Finder Settings ▸ Sidebar («CDs, DVDs, and Devices»):
   <https://support.apple.com/guide/mac-help/mchld88ac7da>
9. Apple, the «Trust This Computer» alert: <https://support.apple.com/en-us/109054>
10. RFC 5246 (TLS 1.2), RFC 2246 (TLS 1.0), RFC 8017 (PKCS #1), FIPS 197
    (AES), FIPS 180-4 (SHA), RFC 2104 (HMAC).
11. Apple, Mail's «Remove unedited downloads» setting for the attachments
    it opens: <https://support.apple.com/guide/mail/mlhlp1123/mac>
