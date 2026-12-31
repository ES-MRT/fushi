//! The Software row of Finder's device page: Apple's catalog of iOS releases per model, and whether Apple still signs
//! one for this device (TSS), as idevicerestore and libtatsu ask (docs/ios-devices.md). Nothing here touches the
//! device; the signing check sends Apple the device's ECID, as any restore does.

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::curl::{self, Request};
use crate::idevice::invalid;
use crate::platform::lock;
use crate::plist::{self, Value};

/// Apple's catalog of iOS releases, by model, that iTunes and idevicerestore read.
const CATALOG: &str = "https://itunes.apple.com/check/version";
/// Finder checks for an update once a day.
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// Apple's signing server (libtatsu's first address).
const TSS: &str = "https://gs.apple.com/TSS/controller?action=2";

/// The newest iOS release for a model.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub build: String,
    pub firmware_url: String,
}

fn at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(value, |value, key| value.get(key))
}

fn text(value: &Value, path: &[&str]) -> Option<String> {
    match at(value, path)? {
        Value::String(text) => Some(text.clone()),
        _ => None,
    }
}

/// The newest release of `product_type` in the catalog: idevicerestore's `ipsw_get_latest_fw`. One found in the last
/// day answers without the catalog, unless `asked` for anew: it is 6 MB, and the page opens often.
pub fn latest(product_type: &str, asked: bool) -> io::Result<Release> {
    static FOUND: Mutex<Option<HashMap<String, (Instant, Release)>>> = Mutex::new(None);
    let known = lock(&FOUND)
        .as_ref()
        .and_then(|found| found.get(product_type).cloned())
        .filter(|(at, _)| !asked && at.elapsed() < FRESH);
    if let Some((_, release)) = known {
        return Ok(release);
    }
    let bytes = curl::fetch(&Request::get(CATALOG))?;
    let catalog = plist::parse(&bytes).ok_or_else(|| invalid("unreadable catalog"))?;
    let release = newest_in(&catalog, product_type)
        .ok_or_else(|| invalid("the catalog does not list this model"))?;
    let found = (Instant::now(), release.clone());
    lock(&FOUND)
        .get_or_insert_default()
        .insert(product_type.to_owned(), found);
    Ok(release)
}

fn newest_in(catalog: &Value, product_type: &str) -> Option<Release> {
    let Some(Value::Dict(majors)) = catalog.get("MobileDeviceSoftwareVersionsByVersion") else {
        return None;
    };
    let versions = majors
        .iter()
        .filter_map(|(major, entry)| Some((major.parse::<u32>().ok()?, entry)))
        .filter_map(|(major, entry)| {
            Some((
                major,
                at(entry, &["MobileDeviceSoftwareVersions", product_type])?,
            ))
        })
        .max_by_key(|(major, _)| *major)?
        .1;
    let mut build = text(
        versions,
        &["Unknown", "Universal", "Restore", "BuildVersion"],
    )?;
    // A build may stand for another (`SameAs`) or be reached by an update of its own.
    for _ in 0..4 {
        match (
            text(versions, &[&build, "SameAs"]),
            text(versions, &[&build, "Update", "BuildVersion"]),
        ) {
            (Some(same), _) | (None, Some(same)) if same != build => build = same,
            _ => break,
        }
    }
    let restore = at(versions, &[&build, "Restore"])?;
    Some(Release {
        version: text(restore, &["ProductVersion"])?,
        build: text(restore, &["BuildVersion"]).unwrap_or(build),
        firmware_url: text(restore, &["FirmwareURL"])?,
    })
}

fn word(bytes: &[u8], at: usize, size: usize) -> Option<u64> {
    let bytes = bytes.get(at..at + size)?;
    Some(
        bytes
            .iter()
            .rev()
            .fold(0, |sum, byte| (sum << 8) | u64::from(*byte)),
    )
}

/// One file read out of a ZIP on a web server, with byte ranges only: the end record, the central directory, then
/// the entry. A restore image is over a gigabyte; its build manifest is a few hundred kilobytes.
pub fn zip_entry(url: &str, name: &str) -> io::Result<Vec<u8>> {
    let ranged = |range: String| {
        curl::fetch(&Request {
            range: Some(&range),
            ..Request::get(url)
        })
    };
    let part = |start: u64, size: u64| match size {
        0 => Err(invalid("empty ZIP part")),
        size => ranged(format!("{start}-{}", start + size - 1)),
    };
    let tail = ranged("-65536".to_owned())?;
    let end = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&at| tail[at..].starts_with(&[0x50, 0x4b, 0x05, 0x06]))
        .ok_or_else(|| invalid("no ZIP end record"))?;
    let (size, offset) = (word(&tail, end + 12, 4), word(&tail, end + 16, 4));
    let (size, offset) = size
        .zip(offset)
        .ok_or_else(|| invalid("short ZIP end record"))?;
    let directory = part(offset, size)?;
    let mut at = 0;
    while directory.get(at..at + 4) == Some(&[0x50, 0x4b, 0x01, 0x02]) {
        let field = |offset, size| {
            word(&directory, at + offset, size).ok_or_else(|| invalid("short ZIP entry"))
        };
        let (method, packed) = (field(10, 2)?, field(20, 4)?);
        let (name_length, extra, comment) = (
            field(28, 2)? as usize,
            field(30, 2)? as usize,
            field(32, 2)? as usize,
        );
        let local = field(42, 4)?;
        if directory.get(at + 46..at + 46 + name_length) == Some(name.as_bytes()) {
            // The local header repeats the name and has an extra field of its own length.
            let head = part(local, 30)?;
            let skip = 30 + word(&head, 26, 2).unwrap_or(0) + word(&head, 28, 2).unwrap_or(0);
            let data = part(local + skip, packed)?;
            return match method {
                0 => Ok(data),
                8 => {
                    let mut out = Vec::new();
                    flate2::read::DeflateDecoder::new(&data[..])
                        .take(curl::LIMIT)
                        .read_to_end(&mut out)?;
                    Ok(out)
                }
                _ => Err(invalid("unsupported ZIP compression")),
            };
        }
        at += 46 + name_length + extra + comment;
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("{name} is not in the image"),
    ))
}

fn number(value: &Value) -> Option<i64> {
    match value {
        Value::Int(n) => Some(*n),
        Value::String(text) => match text.strip_prefix("0x") {
            Some(hex) => i64::from_str_radix(hex, 16).ok(),
            None => text.parse().ok(),
        },
        _ => None,
    }
}

/// libtatsu's request for an image3 device (32-bit, as the iPhone 4) from the build identity `identity` of a build
/// manifest: the common tags, the AP tags and each component's digests.
pub fn tss_request(identity: &Value, ecid: u64, guid: &str) -> Option<Value> {
    let mut request = vec![
        (
            "@HostPlatformInfo".to_owned(),
            Value::String("mac".to_owned()),
        ),
        (
            "@VersionInfo".to_owned(),
            Value::String("libauthinstall-1104.0.9".to_owned()),
        ),
        ("@UUID".to_owned(), Value::String(guid.to_owned())),
        ("ApECID".to_owned(), Value::Int(ecid as i64)),
        (
            "UniqueBuildID".to_owned(),
            identity.get("UniqueBuildID")?.clone(),
        ),
        (
            "ApChipID".to_owned(),
            Value::Int(number(identity.get("ApChipID")?)?),
        ),
        (
            "ApBoardID".to_owned(),
            Value::Int(number(identity.get("ApBoardID")?)?),
        ),
        (
            "ApSecurityDomain".to_owned(),
            Value::Int(number(identity.get("ApSecurityDomain")?)?),
        ),
        ("@APTicket".to_owned(), Value::Bool(true)),
        ("ApProductionMode".to_owned(), Value::Bool(true)),
    ];
    let Some(Value::Dict(components)) = identity.get("Manifest") else {
        return None;
    };
    for (name, component) in components {
        if matches!(name.as_str(), "BasebandFirmware" | "Diags") {
            continue;
        }
        let Value::Dict(fields) = component else {
            continue;
        };
        let mut kept: Vec<(String, Value)> = fields
            .iter()
            .filter(|(key, _)| key != "Info")
            .cloned()
            .collect();
        if kept.is_empty() {
            continue;
        }
        let trusted = kept
            .iter()
            .any(|(key, value)| key == "Trusted" && *value == Value::Bool(true));
        if trusted && !kept.iter().any(|(key, _)| key == "Digest") {
            kept.push(("Digest".to_owned(), Value::Data(Vec::new())));
        }
        request.push((name.clone(), Value::Dict(kept)));
    }
    Some(Value::Dict(request))
}

/// The build identity for an erase restore on the board `board` ("n90ap").
pub fn erase_identity<'a>(manifest: &'a Value, board: &str) -> Option<&'a Value> {
    let Some(Value::Array(identities)) = manifest.get("BuildIdentities") else {
        return None;
    };
    identities.iter().find(|identity| {
        let info = |key| text(identity, &["Info", key]).unwrap_or_default();
        info("DeviceClass").eq_ignore_ascii_case(board) && info("RestoreBehavior") == "Erase"
    })
}

/// Apple's answer to a signing request: signed, not signed (STATUS 94 or 69), or an error for anything else.
pub fn signed_in(answer: &str) -> io::Result<bool> {
    let field = |key: &str| {
        answer
            .split('&')
            .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
    };
    match field("STATUS") {
        Some("0") if field("MESSAGE") == Some("SUCCESS") => Ok(true),
        Some("94" | "69") => Ok(false),
        _ => Err(io::Error::other(format!(
            "TSS: {}",
            field("MESSAGE").unwrap_or("no answer")
        ))),
    }
}

fn guid() -> String {
    let mut bytes = [0u8; 16];
    super::crypto::random(&mut bytes);
    let hex: String = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// Whether Apple signs `release` for this device today: the read-only first step of a restore.
pub fn signed(release: &Release, board: &str, ecid: u64) -> io::Result<bool> {
    signed_in(&ask_apple(release, board, ecid)?.0)
}

/// Apple's whole answer to a signing request for `release` on this device, and the build identity it was for.
pub fn ask_apple(release: &Release, board: &str, ecid: u64) -> io::Result<(String, Value)> {
    let manifest = zip_entry(&release.firmware_url, "BuildManifest.plist")?;
    let manifest = plist::parse(&manifest).ok_or_else(|| invalid("unreadable build manifest"))?;
    let identity =
        erase_identity(&manifest, board).ok_or_else(|| invalid("no restore for this board"))?;
    let request =
        tss_request(identity, ecid, &guid()).ok_or_else(|| invalid("incomplete build identity"))?;
    let body = plist::to_xml(&request);
    let answer = curl::fetch(&Request {
        body: Some(&body),
        headers: &[
            "Cache-Control: no-cache",
            "Content-type: text/xml; charset=\"utf-8\"",
            "Expect:",
        ],
        user_agent: "InetURL/1.0",
        ..Request::get(TSS)
    })?;
    Ok((
        String::from_utf8_lossy(&answer).into_owned(),
        identity.clone(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict(pairs: Vec<(&str, Value)>) -> Value {
        Value::Dict(
            pairs
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    }

    fn string(text: &str) -> Value {
        Value::String(text.to_owned())
    }

    #[test]
    fn the_catalog_gives_the_newest_major_and_follows_same_as() {
        let restore = |version: &str, build: &str| {
            dict(vec![(
                "Restore",
                dict(vec![
                    ("ProductVersion", string(version)),
                    ("BuildVersion", string(build)),
                    (
                        "FirmwareURL",
                        string(&format!("http://example.invalid/{build}.ipsw")),
                    ),
                ]),
            )])
        };
        let model = |build: &str, entries: Vec<(&str, Value)>| {
            let mut pairs = vec![(
                "Unknown",
                dict(vec![(
                    "Universal",
                    dict(vec![(
                        "Restore",
                        dict(vec![("BuildVersion", string(build))]),
                    )]),
                )]),
            )];
            pairs.extend(entries);
            dict(vec![(
                "MobileDeviceSoftwareVersions",
                dict(vec![("iPhone9,9", dict(pairs))]),
            )])
        };
        let catalog = dict(vec![(
            "MobileDeviceSoftwareVersionsByVersion",
            dict(vec![
                ("5", model("1A1", vec![("1A1", restore("1.0", "1A1"))])),
                (
                    "9",
                    model(
                        "2B2",
                        vec![
                            ("2B2", dict(vec![("SameAs", string("2B3"))])),
                            ("2B3", restore("2.1", "2B3")),
                        ],
                    ),
                ),
            ]),
        )]);
        let release = newest_in(&catalog, "iPhone9,9").unwrap();
        assert_eq!(
            (release.version.as_str(), release.build.as_str()),
            ("2.1", "2B3")
        );
        assert!(newest_in(&catalog, "iPad1,1").is_none());
    }

    #[test]
    fn a_tss_request_keeps_digests_and_drops_info_and_baseband() {
        let identity = dict(vec![
            ("UniqueBuildID", Value::Data(vec![1, 2])),
            ("ApChipID", string("0x8930")),
            ("ApBoardID", string("0x00")),
            ("ApSecurityDomain", string("0x01")),
            (
                "Manifest",
                dict(vec![
                    (
                        "iBSS",
                        dict(vec![
                            ("Digest", Value::Data(vec![3])),
                            ("Info", dict(vec![])),
                            ("Trusted", Value::Bool(true)),
                        ]),
                    ),
                    ("AppleLogo", dict(vec![("Trusted", Value::Bool(true))])),
                    ("OS", dict(vec![("Info", dict(vec![]))])),
                    (
                        "BasebandFirmware",
                        dict(vec![("Digest", Value::Data(vec![4]))]),
                    ),
                ]),
            ),
        ]);
        let request = tss_request(&identity, 42, "G").unwrap();
        assert_eq!(request.get("ApChipID"), Some(&Value::Int(0x8930)));
        assert_eq!(request.get("ApECID"), Some(&Value::Int(42)));
        assert_eq!(request.get("iBSS").and_then(|c| c.get("Info")), None);
        assert_eq!(
            request.get("AppleLogo").and_then(|c| c.get("Digest")),
            Some(&Value::Data(Vec::new()))
        );
        assert!(request.get("OS").is_none() && request.get("BasebandFirmware").is_none());
    }

    #[test]
    fn tss_answers_read_as_signed_or_not() {
        assert!(signed_in("STATUS=0&MESSAGE=SUCCESS&REQUEST_STRING=<?xml").unwrap());
        assert!(
            !signed_in("STATUS=94&MESSAGE=This device isn't eligible for the requested build.")
                .unwrap()
        );
        assert!(signed_in("STATUS=100&MESSAGE=Malformed").is_err());
    }
}
