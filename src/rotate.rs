//! Quick Actions' Rotate Left and Right: a JPEG turns by its EXIF Orientation tag, losslessly as Finder's; a PNG's
//! pixels turn (`bk::symbol::rotated_png`).

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Mutex;

/// Whether Rotate takes `path`: a JPEG or a PNG, by its extension.
pub fn rotatable(path: &Path) -> bool {
    matches!(extension(path).as_deref(), Some("jpg" | "jpeg" | "png"))
}

/// Turns the picture at `path` a quarter turn. The turned bytes go to a staged file first, which then takes
/// the file's name in one rename, so a full disk leaves the original whole as Finder's Rotate does; the tags
/// (the `user.*` attributes a rename's inode change would drop) ride along onto the staged copy.
pub fn rotate(path: &Path, clockwise: bool) -> io::Result<()> {
    // Two turns of one picture share its staged file: the second waits for the first.
    static TURNING: Mutex<()> = Mutex::new(());
    let _turning = crate::platform::lock(&TURNING);
    // The rename would leave a copy where an alias was: the picture the alias names is the one that turns.
    let path = &fs::canonicalize(path)?;
    let bytes = fs::read(path)?;
    let turned = match extension(path).as_deref() {
        Some("jpg" | "jpeg") => jpeg_turned(&bytes, clockwise),
        Some("png") => bk::symbol::rotated_png(&bytes, clockwise),
        _ => None,
    }
    .ok_or(io::ErrorKind::InvalidData)?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let staged = path.with_file_name(format!(".{}.rotating", name.to_string_lossy()));
    // The staged file is new: it is private until it takes the picture's own permissions.
    let mut staging = fs::OpenOptions::new();
    staging.write(true).create(true).truncate(true).mode(0o600);
    crate::ops::make_item(&staged, |staged| staging.open(staged)?.write_all(&turned))?;
    // A share keeps no permissions.
    let permissions = |picture: fs::Metadata| match crate::platform::on_share(path) {
        true => Ok(()),
        false => fs::set_permissions(&staged, picture.permissions()),
    };
    let tags = crate::platform::copy_attributes(path, &staged);
    let replaced = fs::metadata(path)
        .and_then(permissions)
        .and_then(|()| fs::rename(&staged, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&staged);
        });
    tags?;
    replaced
}

fn extension(path: &Path) -> Option<String> {
    Some(path.extension()?.to_str()?.to_ascii_lowercase())
}

/// The EXIF orientation (1–8) after a quarter turn: the four turns of the upright and of the mirrored pictures.
fn turned(orientation: u16, clockwise: bool) -> u16 {
    const CLOCKWISE: [u16; 9] = [6, 6, 7, 8, 5, 2, 3, 4, 1];
    match clockwise {
        true => CLOCKWISE.get(orientation as usize).copied().unwrap_or(6),
        false => (1..=8)
            .find(|&from| CLOCKWISE[from as usize] == orientation)
            .unwrap_or(8),
    }
}

const ORIENTATION: u16 = 0x0112;

/// A JPEG with its orientation turned: the tag rewritten in place, or a small Exif segment added after SOI.
// shortcut: a JPEG whose Exif lacks the tag gets a second, first Exif segment that only holds it; readers take the first.
fn jpeg_turned(bytes: &[u8], clockwise: bool) -> Option<Vec<u8>> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    while at + 4 <= bytes.len() && bytes[at] == 0xFF && bytes[at + 1] != 0xDA {
        let length = u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]) as usize;
        let segment = bytes.get(at + 4..at + 2 + length)?;
        if bytes[at + 1] == 0xE1 && segment.starts_with(b"Exif\0\0") {
            if let Some((value, little)) = orientation_at(bytes, at + 10) {
                let read = |pair: [u8; 2]| match little {
                    true => u16::from_le_bytes(pair),
                    false => u16::from_be_bytes(pair),
                };
                let next = turned(read([bytes[value], bytes[value + 1]]), clockwise);
                let mut out = bytes.to_vec();
                out[value..value + 2].copy_from_slice(&match little {
                    true => next.to_le_bytes(),
                    false => next.to_be_bytes(),
                });
                return Some(out);
            }
            break;
        }
        at += 2 + length;
    }
    let mut segment = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
    segment.extend_from_slice(&ORIENTATION.to_be_bytes());
    segment.extend_from_slice(&[0, 3, 0, 0, 0, 1]);
    segment.extend_from_slice(&turned(1, clockwise).to_be_bytes());
    segment.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    let mut out = bytes[..2].to_vec();
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&((segment.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&segment);
    out.extend_from_slice(&bytes[2..]);
    Some(out)
}

/// Where the Orientation value of the TIFF header at `tiff` lies, and whether the TIFF is little-endian.
fn orientation_at(bytes: &[u8], tiff: usize) -> Option<(usize, bool)> {
    let little = bytes.get(tiff..tiff + 2)? == b"II";
    let u16_at = |at: usize| -> Option<u16> {
        let pair = [*bytes.get(at)?, *bytes.get(at + 1)?];
        Some(if little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        })
    };
    let quad = bytes.get(tiff + 4..tiff + 8)?;
    let ifd = tiff
        + match little {
            true => u32::from_le_bytes(quad.try_into().ok()?),
            false => u32::from_be_bytes(quad.try_into().ok()?),
        } as usize;
    (0..u16_at(ifd)? as usize)
        .map(|entry| ifd + 2 + entry * 12)
        .find(|&entry| u16_at(entry) == Some(ORIENTATION))
        // A truncated Exif may end before the tag's value.
        .filter(|&entry| bytes.len() >= entry + 10)
        .map(|entry| (entry + 8, little))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn orientation(jpeg: &[u8]) -> u16 {
        let (value, little) = orientation_at(jpeg, 12).unwrap();
        let pair = [jpeg[value], jpeg[value + 1]];
        if little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    }

    #[test]
    fn a_turned_picture_takes_its_file_name_and_leaves_no_staged_copy() {
        let dir = std::env::temp_dir().join(format!("fushi-rotate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("foto.jpg");
        fs::write(&photo, [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
        rotate(&photo, false).unwrap();
        assert_eq!(orientation(&fs::read(&photo).unwrap()), 8);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::set_permissions(&photo, fs::Permissions::from_mode(0o600)).unwrap();
        let alias = dir.join("alias.jpg");
        std::os::unix::fs::symlink(&photo, &alias).unwrap();
        rotate(&alias, true).unwrap();
        assert_eq!(orientation(&fs::read(&photo).unwrap()), 1);
        let mode = fs::metadata(&photo).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(fs::symlink_metadata(&alias).unwrap().is_symlink());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn four_quarter_turns_come_back_and_left_undoes_right() {
        for start in 1..=8 {
            let after = (0..4).fold(start, |at, _| turned(at, true));
            assert_eq!(after, start);
            assert_eq!(turned(turned(start, true), false), start);
        }
        assert_eq!(turned(1, true), 6);
        assert_eq!(turned(1, false), 8);
        assert_eq!((turned(0, true), turned(0, false)), (6, 8));
    }

    #[test]
    fn a_jpeg_turns_by_its_tag_and_one_without_gets_it() {
        let bare = vec![0xFF, 0xD8, 0xFF, 0xD9];
        let once = jpeg_turned(&bare, true).unwrap();
        assert_eq!(orientation(&once), 6);
        assert!(once.ends_with(&[0xFF, 0xD9]));
        // The tag rewritten in place, little-endian too.
        let mut little = vec![0xFF, 0xD8, 0xFF, 0xE1, 0, 34];
        little.extend_from_slice(
            b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x03\0\0\0\0\0\0\0",
        );
        little.extend_from_slice(&[0xFF, 0xD9]);
        assert_eq!(orientation(&little), 3);
        let turned = jpeg_turned(&little, false).unwrap();
        assert_eq!((turned.len(), orientation(&turned)), (little.len(), 6));
        assert_eq!(jpeg_turned(b"not a jpeg", true), None);
        // A TIFF cut right after the tag's id has no value to turn.
        assert_eq!(orientation_at(b"II\x2a\0\x08\0\0\0\x01\0\x12\x01", 0), None);
    }
}
