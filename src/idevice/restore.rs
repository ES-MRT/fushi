//! Restore iPhone…, as idevicerestore restores a 32-bit IMG3 device from normal mode (docs/ios-devices.md): Apple's
//! signing answer first, then recovery mode, iBEC, the restore ramdisk, kernel and device tree, and the restored
//! service's data requests. The steps run against a `Restorable`; Fushi's own tests play the device. No step here has
//! run against a real device: the owner holds that.

use std::collections::HashMap;
use std::io;

use crate::plist::{self, Value};

/// Apple's answer to a signing request, read: the APTicket and each component's blob and path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tickets {
    pub ap_ticket: Vec<u8>,
    pub blobs: HashMap<String, (Vec<u8>, String)>,
}

/// Reads libtatsu's answer: `STATUS=0&MESSAGE=SUCCESS&REQUEST_STRING=<?xml…`; any other status is an error, and 94
/// or 69 means Apple does not sign the build.
pub fn tickets(answer: &str) -> io::Result<Tickets> {
    if !super::software::signed_in(answer)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Apple does not sign this build for this device",
        ));
    }
    let xml = answer
        .find("<?xml")
        .map(|at| &answer[at..])
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no tickets in the answer"))?;
    let Some(Value::Dict(entries)) = plist::parse(xml.as_bytes()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unreadable tickets",
        ));
    };
    let mut tickets = Tickets::default();
    for (name, value) in entries {
        match value {
            Value::Data(ticket) if name == "APTicket" => tickets.ap_ticket = ticket,
            Value::Dict(_) => {
                if let Some(Value::Data(blob)) = value.get("Blob") {
                    let path = value.str("Path").unwrap_or_default().to_owned();
                    tickets.blobs.insert(name, (blob.clone(), path));
                }
            }
            _ => {}
        }
    }
    Ok(tickets)
}

const IMG3: u32 = 0x496d_6733;
const ECID: u32 = 0x4543_4944;
const SHSH: u32 = 0x5348_5348;
const CERT: u32 = 0x4345_5254;

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

// An IMG3 image's tags: each tag's magic and whole bytes (header, data and padding).
fn img3_tags(bytes: &[u8]) -> io::Result<Vec<(u32, Vec<u8>)>> {
    let invalid = |message: &str| io::Error::new(io::ErrorKind::InvalidData, message.to_owned());
    let mut tags = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let magic = u32_at(bytes, at).ok_or_else(|| invalid("short IMG3 tag"))?;
        let size = u32_at(bytes, at + 4).ok_or_else(|| invalid("short IMG3 tag"))? as usize;
        if size < 12 || at + size > bytes.len() {
            return Err(invalid("an IMG3 tag past its image"));
        }
        tags.push((magic, bytes[at..at + size].to_vec()));
        at += size;
    }
    Ok(tags)
}

/// Personalizes an IMG3 image with its TSS blob, as idevicerestore's `img3_stitch_component`: the blob's ECID, SHSH
/// and CERT tags replace the image's own or are put in their place, and the header's sizes and SHSH offset follow.
pub fn stitch(image: &[u8], blob: &[u8]) -> io::Result<Vec<u8>> {
    let invalid = |message: &str| io::Error::new(io::ErrorKind::InvalidData, message.to_owned());
    if u32_at(image, 0) != Some(IMG3) || image.len() < 20 {
        return Err(invalid("not an IMG3 image"));
    }
    let ident = u32_at(image, 16).unwrap_or(0);
    let full = (u32_at(image, 4).unwrap_or(0) as usize).min(image.len());
    let mut tags = img3_tags(&image[20..full.max(20)])?;
    let blob = img3_tags(blob)?;
    let kinds: Vec<u32> = blob.iter().map(|(magic, _)| *magic).collect();
    if kinds != [ECID, SHSH, CERT] || blob[0].1.len() != 64 {
        return Err(invalid("a TSS blob is ECID (64 bytes), SHSH and CERT"));
    }
    for (magic, bytes) in blob {
        let before = match magic {
            ECID => Some(SHSH),
            SHSH => Some(CERT),
            _ => None,
        };
        match tags.iter().position(|(tag, _)| *tag == magic) {
            Some(at) => tags[at].1 = bytes,
            None => match before.and_then(|before| tags.iter().position(|(tag, _)| *tag == before))
            {
                Some(at) => tags.insert(at, (magic, bytes)),
                None => tags.push((magic, bytes)),
            },
        }
    }
    let body: Vec<u8> = tags
        .iter()
        .flat_map(|(_, bytes)| bytes.iter().copied())
        .collect();
    let shsh = tags
        .iter()
        .take_while(|(tag, _)| *tag != SHSH)
        .map(|(_, bytes)| bytes.len())
        .sum::<usize>();
    let mut out = Vec::with_capacity(20 + body.len());
    for word in [
        IMG3,
        (20 + body.len()) as u32,
        body.len() as u32,
        shsh as u32,
        ident,
    ] {
        out.extend(word.to_le_bytes());
    }
    out.extend(body);
    Ok(out)
}

/// The mode the device reconnects in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Recovery,
    Restore,
}

/// What a restore needs of the device: lockdownd's EnterRecovery, libirecovery's buffer and command, the waits for
/// reconnects, and the restored service's messages.
pub trait Restorable {
    fn enter_recovery(&mut self) -> io::Result<()>;
    fn send_buffer(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn command(&mut self, command: &str) -> io::Result<()>;
    fn wait_for(&mut self, mode: Mode) -> io::Result<()>;
    fn restored_send(&mut self, message: &Value) -> io::Result<()>;
    fn restored_receive(&mut self) -> io::Result<Value>;
}

/// Where a failed restore left the device, for the person to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    /// Nothing reached the device; it runs as before.
    Untouched,
    /// In recovery mode ("Connect to iTunes"): auto-boot was turned off, so it needs a restore again.
    InRecovery,
}

/// A failed restore and where it left the device.
#[derive(Debug)]
pub struct Failed {
    pub left: Left,
    pub error: io::Error,
}

/// iOS 7's restore boot arguments (idevicerestore's `restore_boot_args` for a device without Image4).
const BOOT_ARGS: &str = "rd=md0 nand-enable-reformat=1 -progress";

/// Images NORData flashes after iBoot, by manifest name.
const NOR: [&str; 9] = [
    "DeviceTree",
    "AppleLogo",
    "RecoveryMode",
    "BatteryCharging0",
    "BatteryCharging1",
    "BatteryFull",
    "BatteryLow0",
    "BatteryLow1",
    "BatteryPlugin",
];

/// Restores the device from normal mode with `tickets`; `image` reads a file of the restore image by its path, and
/// `progress` gets restored's percent. The device is untouched until the first step succeeds.
pub fn restore(
    device: &mut dyn Restorable,
    tickets: &Tickets,
    identity: &Value,
    image: &dyn Fn(&str) -> io::Result<Vec<u8>>,
    progress: &mut dyn FnMut(f64),
) -> Result<(), Failed> {
    let mut left = Left::Untouched;
    let result = run(device, tickets, identity, image, progress, &mut left);
    result.map_err(|error| Failed { left, error })
}

fn component(
    tickets: &Tickets,
    identity: &Value,
    image: &dyn Fn(&str) -> io::Result<Vec<u8>>,
    name: &str,
) -> io::Result<Vec<u8>> {
    let manifest_path = identity
        .get("Manifest")
        .and_then(|manifest| manifest.get(name))
        .and_then(|entry| entry.get("Info"))
        .and_then(|info| info.str("Path"))
        .map(str::to_owned);
    let ticket = tickets.blobs.get(name);
    let path = ticket
        .map(|(_, path)| path.clone())
        .filter(|path| !path.is_empty())
        .or(manifest_path)
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("no {name} in the build"))
        })?;
    let bytes = image(&path)?;
    match ticket {
        Some((blob, _)) => stitch(&bytes, blob),
        None => Ok(bytes),
    }
}

fn run(
    device: &mut dyn Restorable,
    tickets: &Tickets,
    identity: &Value,
    image: &dyn Fn(&str) -> io::Result<Vec<u8>>,
    progress: &mut dyn FnMut(f64),
    left: &mut Left,
) -> io::Result<()> {
    let part = |name: &str| component(tickets, identity, image, name);
    // Every image is read and personalized before the device leaves normal mode, so a bad image changes nothing.
    let ibec = part("iBEC")?;
    let logo = part("RestoreLogo")?;
    let ramdisk = part("RestoreRamDisk")?;
    let device_tree = part("RestoreDeviceTree")?;
    let kernel = part("RestoreKernelCache")?;
    device.enter_recovery()?;
    *left = Left::InRecovery;
    device.send_buffer(&tickets.ap_ticket)?;
    device.command("ticket")?;
    device.send_buffer(&ibec)?;
    device.command("go")?;
    device.wait_for(Mode::Recovery)?;
    device.send_buffer(&tickets.ap_ticket)?;
    device.command("ticket")?;
    device.command("setenv auto-boot false")?;
    device.command("saveenv")?;
    device.send_buffer(&logo)?;
    device.command("setpicture 4")?;
    device.command("bgcolor 0 0 0")?;
    device.send_buffer(&ramdisk)?;
    device.command("ramdisk")?;
    device.send_buffer(&device_tree)?;
    device.command("devicetree")?;
    device.send_buffer(&kernel)?;
    device.command(&format!("setenv boot-args {BOOT_ARGS}"))?;
    device.command("bootx")?;
    device.wait_for(Mode::Restore)?;
    device.restored_send(&Value::Dict(vec![
        (
            "Request".to_owned(),
            Value::String("StartRestore".to_owned()),
        ),
        ("RestoreOptions".to_owned(), restore_options()),
        ("RestoreProtocolVersion".to_owned(), Value::Int(12)),
    ]))?;
    loop {
        let message = device.restored_receive()?;
        match message.str("MsgType") {
            Some("ProgressMsg") => {
                if let Some(Value::Int(percent)) = message.get("Progress") {
                    progress(*percent as f64);
                }
            }
            Some("StatusMsg") => {
                return match message.get("Status") {
                    Some(Value::Int(0)) => {
                        device.restored_send(&Value::Dict(vec![(
                            "MsgType".to_owned(),
                            Value::String("ReceivedFinalStatusMsg".to_owned()),
                        )]))?;
                        Ok(())
                    }
                    status => Err(io::Error::other(format!(
                        "the restore failed: status {status:?}"
                    ))),
                };
            }
            Some("DataRequestMsg") => {
                let reply = match message.str("DataType") {
                    Some("RootTicket") => {
                        Some(("RootTicketData", Value::Data(tickets.ap_ticket.clone())))
                    }
                    Some("KernelCache") => {
                        Some(("KernelCacheFile", Value::Data(part("KernelCache")?)))
                    }
                    Some("DeviceTree") => {
                        Some(("DeviceTreeFile", Value::Data(part("DeviceTree")?)))
                    }
                    Some("NORData") => {
                        let mut images = vec![Value::Data(part("iBoot")?)];
                        for name in NOR {
                            images.push(Value::Data(part(name)?));
                        }
                        device.restored_send(&Value::Dict(vec![
                            ("LlbImageData".to_owned(), Value::Data(part("LLB")?)),
                            ("NorImageData".to_owned(), Value::Array(images)),
                        ]))?;
                        None
                    }
                    // shortcut: the system image goes over ASR (port 12345) in idevicerestore; here it is sent as
                    // one message to the device that plays it. A restore of a real device needs ASR first.
                    Some("SystemImageData") => Some(("SystemImageData", Value::Data(part("OS")?))),
                    // Requests this device does not make are left unanswered, as idevicerestore logs and skips them.
                    _ => None,
                };
                if let Some((key, value)) = reply {
                    device.restored_send(&Value::Dict(vec![(key.to_owned(), value)]))?;
                }
            }
            _ => {}
        }
    }
}

// idevicerestore's StartRestore options for an iOS 7 device that keeps no baseband preflight.
fn restore_options() -> Value {
    let text = |value: &str| Value::String(value.to_owned());
    Value::Dict(vec![
        ("AutoBootDelay".to_owned(), Value::Int(0)),
        ("BootImageType".to_owned(), text("User")),
        ("CreateFilesystemPartitions".to_owned(), Value::Bool(true)),
        ("DFUFileType".to_owned(), text("RELEASE")),
        ("DataImage".to_owned(), Value::Bool(false)),
        ("FirmwareDirectory".to_owned(), text(".")),
        ("FlashNOR".to_owned(), Value::Bool(true)),
        ("KernelCacheType".to_owned(), text("Release")),
        ("NORImageType".to_owned(), text("production")),
        ("PersonalizedDuringPreflight".to_owned(), Value::Bool(true)),
        ("RestoreBootArgs".to_owned(), text(BOOT_ARGS)),
        ("RestoreBundlePath".to_owned(), text("/tmp/Per2.tmp")),
        ("SystemImage".to_owned(), Value::Bool(true)),
        ("SystemImageType".to_owned(), text("User")),
        ("UpdateBaseband".to_owned(), Value::Bool(false)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    // The erase identity of iPhone3,1 iOS 7.1.2 (n90ap), from Apple's public BuildManifest: names and paths only.
    pub(super) fn identity() -> Value {
        let all_flash = "Firmware/all_flash/all_flash.n90ap.production";
        let parts = [
            (
                "AppleLogo",
                format!("{all_flash}/applelogo@2x~iphone.s5l8930x.img3"),
            ),
            (
                "BatteryCharging0",
                format!("{all_flash}/batterycharging0@2x~iphone.s5l8930x.img3"),
            ),
            (
                "BatteryCharging1",
                format!("{all_flash}/batterycharging1@2x~iphone.s5l8930x.img3"),
            ),
            (
                "BatteryFull",
                format!("{all_flash}/batteryfull@2x~iphone.s5l8930x.img3"),
            ),
            (
                "BatteryLow0",
                format!("{all_flash}/batterylow0@2x~iphone.s5l8930x.img3"),
            ),
            (
                "BatteryLow1",
                format!("{all_flash}/batterylow1@2x~iphone.s5l8930x.img3"),
            ),
            (
                "BatteryPlugin",
                format!("{all_flash}/glyphplugin@2x~iphone-30pin.s5l8930x.img3"),
            ),
            ("DeviceTree", format!("{all_flash}/DeviceTree.n90ap.img3")),
            ("KernelCache", "kernelcache.release.n90".to_owned()),
            ("LLB", format!("{all_flash}/LLB.n90ap.RELEASE.img3")),
            ("OS", "058-4520-010.dmg".to_owned()),
            (
                "RecoveryMode",
                format!("{all_flash}/recoverymode@2x~iphone-30pin.s5l8930x.img3"),
            ),
            (
                "RestoreDeviceTree",
                format!("{all_flash}/DeviceTree.n90ap.img3"),
            ),
            ("RestoreKernelCache", "kernelcache.release.n90".to_owned()),
            (
                "RestoreLogo",
                format!("{all_flash}/applelogo@2x~iphone.s5l8930x.img3"),
            ),
            ("RestoreRamDisk", "058-4107-013.dmg".to_owned()),
            ("iBEC", "Firmware/dfu/iBEC.n90ap.RELEASE.dfu".to_owned()),
            ("iBSS", "Firmware/dfu/iBSS.n90ap.RELEASE.dfu".to_owned()),
            ("iBoot", format!("{all_flash}/iBoot.n90ap.RELEASE.img3")),
        ];
        let manifest = parts
            .iter()
            .map(|(name, path)| {
                let info = Value::Dict(vec![("Path".to_owned(), Value::String(path.clone()))]);
                (
                    (*name).to_owned(),
                    Value::Dict(vec![("Info".to_owned(), info)]),
                )
            })
            .collect();
        Value::Dict(vec![
            ("ApChipID".to_owned(), Value::String("0x8930".to_owned())),
            ("ApBoardID".to_owned(), Value::String("0x00".to_owned())),
            (
                "ApSecurityDomain".to_owned(),
                Value::String("0x01".to_owned()),
            ),
            ("UniqueBuildID".to_owned(), Value::Data(vec![0xb1; 20])),
            ("Manifest".to_owned(), Value::Dict(manifest)),
        ])
    }

    fn tag(magic: u32, size: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(magic.to_le_bytes());
        bytes.extend((size as u32).to_le_bytes());
        bytes.extend(((size - 12) as u32).to_le_bytes());
        bytes.resize(size, magic as u8);
        bytes
    }

    fn img3(tags: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = tags.concat();
        let mut bytes = Vec::new();
        for word in [
            IMG3,
            (20 + body.len()) as u32,
            body.len() as u32,
            0,
            0x6962_6563,
        ] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(body);
        bytes
    }

    const DATA: u32 = 0x4441_5441;

    fn blob() -> Vec<u8> {
        [tag(ECID, 64), tag(SHSH, 140), tag(CERT, 300)].concat()
    }

    // A signed answer for every component, the way gs.apple.com sends it.
    pub(super) fn signed_answer() -> String {
        let Value::Dict(parts) = identity().get("Manifest").cloned().unwrap() else {
            unreachable!()
        };
        let mut entries = vec![("APTicket".to_owned(), Value::Data(vec![0xa7; 32]))];
        for (name, _) in parts {
            entries.push((
                name,
                Value::Dict(vec![("Blob".to_owned(), Value::Data(blob()))]),
            ));
        }
        let xml = String::from_utf8(plist::to_xml(&Value::Dict(entries))).unwrap();
        format!("STATUS=0&MESSAGE=SUCCESS&REQUEST_STRING={xml}")
    }

    #[test]
    fn stitching_puts_the_blob_in_and_fixes_the_header() {
        let image = img3(&[tag(DATA, 40), tag(SHSH, 100)]);
        let stitched = stitch(&image, &blob()).unwrap();
        let tags = img3_tags(&stitched[20..]).unwrap();
        let kinds: Vec<u32> = tags.iter().map(|(magic, _)| *magic).collect();
        assert_eq!(kinds, [DATA, ECID, SHSH, CERT]);
        assert_eq!(u32_at(&stitched, 4), Some(stitched.len() as u32));
        assert_eq!(u32_at(&stitched, 8), Some(stitched.len() as u32 - 20));
        assert_eq!(u32_at(&stitched, 12), Some(40 + 64));
        assert!(stitch(&image, &[tag(SHSH, 100)].concat()).is_err());
        assert!(stitch(b"not an image at all!", &blob()).is_err());
    }

    #[test]
    fn unsigned_builds_stop_before_anything_reaches_the_device() {
        let answer = "STATUS=94&MESSAGE=This device isn't eligible for the requested build.";
        assert_eq!(
            tickets(answer).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        let read = tickets(&signed_answer()).unwrap();
        assert_eq!(read.ap_ticket, vec![0xa7; 32]);
        assert!(read.blobs.contains_key("iBEC") && read.blobs.contains_key("RestoreRamDisk"));
    }

    // A device played from a script: it records every step and plays restored's side.
    #[derive(Default)]
    struct Phone {
        steps: Vec<String>,
        restored: VecDeque<Value>,
        sent: Vec<Value>,
        unplug_at: Option<String>,
    }

    impl Phone {
        fn step(&mut self, step: String) -> io::Result<()> {
            if self.unplug_at.as_ref() == Some(&step) {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "the device was unplugged",
                ));
            }
            self.steps.push(step);
            Ok(())
        }
    }

    impl Restorable for Phone {
        fn enter_recovery(&mut self) -> io::Result<()> {
            self.step("enter recovery".to_owned())
        }
        fn send_buffer(&mut self, bytes: &[u8]) -> io::Result<()> {
            let kind = match u32_at(bytes, 0) {
                Some(IMG3) => "image",
                _ => "ticket",
            };
            self.step(format!("buffer {kind}"))
        }
        fn command(&mut self, command: &str) -> io::Result<()> {
            self.step(command.to_owned())
        }
        fn wait_for(&mut self, mode: Mode) -> io::Result<()> {
            self.step(format!("wait {mode:?}"))
        }
        fn restored_send(&mut self, message: &Value) -> io::Result<()> {
            self.sent.push(message.clone());
            Ok(())
        }
        fn restored_receive(&mut self) -> io::Result<Value> {
            self.restored
                .pop_front()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "restored went away"))
        }
    }

    fn message(pairs: &[(&str, Value)]) -> Value {
        Value::Dict(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    fn data_request(kind: &str) -> Value {
        message(&[
            ("MsgType", Value::String("DataRequestMsg".to_owned())),
            ("DataType", Value::String(kind.to_owned())),
        ])
    }

    fn image(_: &str) -> io::Result<Vec<u8>> {
        Ok(img3(&[tag(DATA, 64)]))
    }

    fn played() -> Phone {
        let mut phone = Phone::default();
        phone.restored.extend([
            data_request("RootTicket"),
            data_request("SystemImageData"),
            message(&[
                ("MsgType", Value::String("ProgressMsg".to_owned())),
                ("Progress", Value::Int(40)),
            ]),
            data_request("KernelCache"),
            data_request("NORData"),
            data_request("BasebandData"),
            message(&[
                ("MsgType", Value::String("StatusMsg".to_owned())),
                ("Status", Value::Int(0)),
            ]),
        ]);
        phone
    }

    #[test]
    fn a_restore_runs_idevicerestores_steps_in_order() {
        let mut phone = played();
        let tickets = tickets(&signed_answer()).unwrap();
        let mut seen = Vec::new();
        restore(&mut phone, &tickets, &identity(), &image, &mut |percent| {
            seen.push(percent)
        })
        .unwrap();
        let expected = [
            "enter recovery",
            "buffer ticket",
            "ticket",
            "buffer image",
            "go",
            "wait Recovery",
            "buffer ticket",
            "ticket",
            "setenv auto-boot false",
            "saveenv",
            "buffer image",
            "setpicture 4",
            "bgcolor 0 0 0",
            "buffer image",
            "ramdisk",
            "buffer image",
            "devicetree",
            "buffer image",
            "setenv boot-args rd=md0 nand-enable-reformat=1 -progress",
            "bootx",
            "wait Restore",
        ];
        assert_eq!(phone.steps, expected);
        assert_eq!(phone.sent[0].str("Request"), Some("StartRestore"));
        let replies: Vec<&str> = phone.sent[1..]
            .iter()
            .filter_map(|reply| match reply {
                Value::Dict(pairs) => pairs.first().map(|(key, _)| key.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            replies,
            [
                "RootTicketData",
                "SystemImageData",
                "KernelCacheFile",
                "LlbImageData",
                "MsgType"
            ]
        );
        let nor = phone
            .sent
            .iter()
            .find_map(|reply| reply.get("NorImageData"))
            .unwrap();
        assert!(matches!(nor, Value::Array(images) if images.len() == 1 + NOR.len()));
        assert_eq!(seen, [40.0]);
    }

    #[test]
    fn an_unplug_says_where_it_left_the_device() {
        let tickets = tickets(&signed_answer()).unwrap();
        let mut phone = Phone {
            unplug_at: Some("enter recovery".to_owned()),
            ..Phone::default()
        };
        let failed = restore(&mut phone, &tickets, &identity(), &image, &mut |_| {}).unwrap_err();
        assert_eq!(failed.left, Left::Untouched);
        let mut phone = Phone {
            unplug_at: Some("bootx".to_owned()),
            ..Phone::default()
        };
        let failed = restore(&mut phone, &tickets, &identity(), &image, &mut |_| {}).unwrap_err();
        assert_eq!(failed.left, Left::InRecovery);
        assert_eq!(failed.error.kind(), io::ErrorKind::NotConnected);
        // restored going away mid-restore leaves it in recovery too.
        let mut phone = played();
        phone.restored.truncate(2);
        let failed = restore(&mut phone, &tickets, &identity(), &image, &mut |_| {}).unwrap_err();
        assert_eq!(failed.left, Left::InRecovery);
    }

    #[test]
    fn a_bad_image_fails_before_recovery() {
        let tickets = tickets(&signed_answer()).unwrap();
        let mut phone = Phone::default();
        let broken = |_: &str| Ok(b"garbage".to_vec());
        let failed = restore(&mut phone, &tickets, &identity(), &broken, &mut |_| {}).unwrap_err();
        assert_eq!(failed.left, Left::Untouched);
        assert!(phone.steps.is_empty());
    }

    // The restore steps against a device that only records them: nothing reaches a real one.
    #[derive(Default)]
    struct DryRun {
        steps: Vec<String>,
        bytes: usize,
    }

    impl Restorable for DryRun {
        fn enter_recovery(&mut self) -> io::Result<()> {
            self.steps.push("enter recovery".to_owned());
            Ok(())
        }
        fn send_buffer(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.bytes += bytes.len();
            self.steps.push(format!("buffer {} bytes", bytes.len()));
            Ok(())
        }
        fn command(&mut self, command: &str) -> io::Result<()> {
            self.steps.push(command.to_owned());
            Ok(())
        }
        fn wait_for(&mut self, mode: Mode) -> io::Result<()> {
            self.steps.push(format!("wait {mode:?}"));
            Ok(())
        }
        fn restored_send(&mut self, message: &Value) -> io::Result<()> {
            self.steps.push(format!(
                "restored {:?}",
                message.str("Request").or(message.str("MsgType"))
            ));
            Ok(())
        }
        fn restored_receive(&mut self) -> io::Result<Value> {
            Ok(message(&[
                ("MsgType", Value::String("StatusMsg".to_owned())),
                ("Status", Value::Int(0)),
            ]))
        }
    }

    /// Opt-in dry run against Apple's servers and a real device's identity, read-only: `cargo test
    /// live_restore_dry_run -- --ignored --nocapture`. Asks Apple to sign the newest release, reads the five recovery
    /// images out of the restore image, personalizes each with its real blob and walks every restore step against a
    /// device that only records them.
    #[test]
    #[ignore]
    fn live_restore_dry_run() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _watch = crate::idevice::watch(move |phones| {
            let _ = sender.send(phones);
        });
        let phone = receiver
            .iter()
            .flatten()
            .find(|phone| !phone.model.is_empty())
            .unwrap();
        let release = crate::idevice::latest_release(&phone.udid, true).unwrap();
        let (board, ecid) = crate::idevice::chip(&phone.udid).unwrap();
        let (answer, identity) = super::super::software::ask_apple(&release, &board, ecid).unwrap();
        let tickets = tickets(&answer).expect("Apple signs it");
        println!(
            "iOS {} ({}) signed for {board}: {} blobs",
            release.version,
            release.build,
            tickets.blobs.len()
        );
        let image = |path: &str| super::super::software::zip_entry(&release.firmware_url, path);
        let mut signed: Vec<&String> = tickets.blobs.keys().collect();
        signed.sort();
        println!("blobs for {signed:?}; the rest go unpersonalized, checked by the APTicket");
        for name in signed {
            let stitched = component(&tickets, &identity, &image, name).unwrap();
            assert!(
                img3_tags(&stitched[20..])
                    .unwrap()
                    .iter()
                    .any(|(tag, _)| *tag == SHSH)
            );
            println!("{name}: personalized, {} bytes", stitched.len());
        }
        let mut device = DryRun::default();
        restore(&mut device, &tickets, &identity, &image, &mut |_| {})
            .map_err(|failed| failed.error)
            .unwrap();
        println!(
            "{} steps, {} bytes for recovery mode:",
            device.steps.len(),
            device.bytes
        );
        for step in &device.steps {
            println!("  {step}");
        }
    }

    #[test]
    fn a_failed_status_fails_the_restore() {
        let tickets = tickets(&signed_answer()).unwrap();
        let mut phone = Phone::default();
        phone.restored.push_back(message(&[
            ("MsgType", Value::String("StatusMsg".to_owned())),
            ("Status", Value::Int(14)),
        ]));
        assert_eq!(
            restore(&mut phone, &tickets, &identity(), &image, &mut |_| {})
                .unwrap_err()
                .left,
            Left::InRecovery
        );
    }
}
