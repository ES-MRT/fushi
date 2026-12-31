use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use crc32fast::Hasher;
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

use crate::folder::available_space;
use crate::ops::copy_chunks;

// PKWARE's APPNOTE.TXT 6.3: record signatures, general purpose flags (bit 3 data descriptor, bit 11 UTF-8) and modes.
const LOCAL: u32 = 0x0403_4b50;
const DESCRIPTOR: u32 = 0x0807_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const UTF8: u16 = 0x0800;
const WITH_DESCRIPTOR: u16 = 0x0008;
const MADE_BY_UNIX: u16 = 3 << 8 | 20;
const NEEDED: u16 = 20;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;
const KIND: u32 = 0o170_000;
const DIRECTORY: u32 = 0o040_000;
const LINK: u32 = 0o120_000;

struct Entry {
    name: Vec<u8>,
    flags: u16,
    method: u16,
    time: (u16, u16),
    crc: u32,
    compressed: u32,
    size: u32,
    mode: u32,
    offset: u32,
}

struct Counter<W> {
    inner: W,
    written: u64,
    // The archive's own device and inode: a folder being compressed may hold it.
    own: (u64, u64),
}

impl<W: Write> Write for Counter<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buffer)?;
        self.written += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

struct Hashing<W> {
    inner: W,
    hasher: Hasher,
    size: u64,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buffer)?;
        self.hasher.update(&buffer[..written]);
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn too_large() -> io::Error {
    // shortcut: no ZIP64, so archives stop at 4 GiB and 65,535 items; upgrade with ZIP64 records when users hit it.
    io::Error::new(io::ErrorKind::FileTooLarge, "ZIP64")
}

fn small(value: u64) -> io::Result<u32> {
    u32::try_from(value).map_err(|_| too_large())
}

/// MS-DOS time and date of `time` in local time, as ZIP stores them.
fn dos_time(time: SystemTime) -> (u16, u16) {
    let Some(local) = ctappearance::local_time(time) else {
        return (0, 0x21);
    };
    let year = (local.tm_year + 1900 - 1980).clamp(0, 127) as u16;
    let date = year << 9 | ((local.tm_mon + 1) as u16) << 5 | local.tm_mday as u16;
    let time =
        (local.tm_hour as u16) << 11 | (local.tm_min as u16) << 5 | ((local.tm_sec as u16) / 2);
    (time, date)
}

fn put(out: &mut impl Write, fields: &[&[u8]]) -> io::Result<()> {
    fields.iter().try_for_each(|field| out.write_all(field))
}

fn local_header(out: &mut impl Write, entry: &Entry) -> io::Result<()> {
    put(
        out,
        &[
            &LOCAL.to_le_bytes(),
            &NEEDED.to_le_bytes(),
            &entry.flags.to_le_bytes(),
            &entry.method.to_le_bytes(),
            &entry.time.0.to_le_bytes(),
            &entry.time.1.to_le_bytes(),
            &entry.crc.to_le_bytes(),
            &entry.compressed.to_le_bytes(),
            &entry.size.to_le_bytes(),
            &(entry.name.len() as u16).to_le_bytes(),
            &0u16.to_le_bytes(),
            &entry.name,
        ],
    )
}

fn central_header(out: &mut impl Write, entry: &Entry) -> io::Result<()> {
    put(
        out,
        &[
            &CENTRAL.to_le_bytes(),
            &MADE_BY_UNIX.to_le_bytes(),
            &NEEDED.to_le_bytes(),
            &entry.flags.to_le_bytes(),
            &entry.method.to_le_bytes(),
            &entry.time.0.to_le_bytes(),
            &entry.time.1.to_le_bytes(),
            &entry.crc.to_le_bytes(),
            &entry.compressed.to_le_bytes(),
            &entry.size.to_le_bytes(),
            &(entry.name.len() as u16).to_le_bytes(),
            &0u16.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0u16.to_le_bytes(),
            &(entry.mode << 16).to_le_bytes(),
            &entry.offset.to_le_bytes(),
            &entry.name,
        ],
    )
}

/// Writes `items` into the new ZIP file `archive`, each under its own name, folders with all they hold and symlinks as
/// links; Unix modes and UTF-8 names are kept. A partial archive is removed when writing fails.
pub fn compress(
    items: &[PathBuf],
    archive: &Path,
    keep_going: &dyn Fn(u64) -> bool,
) -> io::Result<()> {
    crate::ops::make_item(archive, |archive| write_archive(items, archive, keep_going))
}

fn write_archive(
    items: &[PathBuf],
    archive: &Path,
    keep_going: &dyn Fn(u64) -> bool,
) -> io::Result<()> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(archive)?;
    let made = file.metadata()?;
    let mut out = Counter {
        inner: BufWriter::new(file),
        written: 0,
        own: (made.dev(), made.ino()),
    };
    let mut entries = Vec::new();
    let written = items
        .iter()
        .try_for_each(|item| {
            let name = item.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            add(
                &mut out,
                &mut entries,
                item,
                name.as_bytes().to_vec(),
                keep_going,
            )
        })
        .and_then(|()| finish(&mut out, &entries));
    if written.is_err() {
        let _ = fs::remove_file(archive);
    }
    written
}

fn add(
    out: &mut Counter<impl Write>,
    entries: &mut Vec<Entry>,
    path: &Path,
    name: Vec<u8>,
    keep_going: &dyn Fn(u64) -> bool,
) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if (metadata.dev(), metadata.ino()) == out.own {
        // As tar: the archive would hold its own growing data until the disk is full.
        return Ok(());
    }
    let mut entry = Entry {
        name,
        flags: UTF8,
        method: STORED,
        time: dos_time(metadata.modified()?),
        crc: 0,
        compressed: 0,
        size: 0,
        mode: metadata.mode(),
        offset: small(out.written)?,
    };
    if metadata.is_symlink() {
        let target = fs::read_link(path)?.into_os_string().into_vec();
        entry.crc = crc32fast::hash(&target);
        entry.size = small(target.len() as u64)?;
        entry.compressed = entry.size;
        local_header(out, &entry)?;
        out.write_all(&target)?;
    } else if metadata.is_dir() {
        entry.name.push(b'/');
        local_header(out, &entry)?;
        let mut children: Vec<_> = fs::read_dir(path)?.collect::<io::Result<_>>()?;
        children.sort_by_key(|child| child.file_name());
        let parent = entry.name.clone();
        entries.push(entry);
        return children.iter().try_for_each(|child| {
            let mut name = parent.clone();
            name.extend_from_slice(child.file_name().as_bytes());
            add(out, entries, &child.path(), name, keep_going)
        });
    } else if metadata.is_file() {
        small(metadata.len())?;
        entry.flags |= WITH_DESCRIPTOR;
        entry.method = DEFLATED;
        local_header(out, &entry)?;
        let start = out.written;
        let (crc, size) = deflate_file(path, &mut *out, keep_going)?;
        entry.crc = crc;
        entry.size = small(size)?;
        entry.compressed = small(out.written - start)?;
        put(
            out,
            &[
                &DESCRIPTOR.to_le_bytes(),
                &entry.crc.to_le_bytes(),
                &entry.compressed.to_le_bytes(),
                &entry.size.to_le_bytes(),
            ],
        )?;
    } else {
        // Sockets, FIFOs and devices hold no data to archive.
        return Ok(());
    }
    entries.push(entry);
    Ok(())
}

/// Deflates the file at `path` into `out` and returns its CRC-32 and its size.
fn deflate_file(
    path: &Path,
    out: &mut impl Write,
    keep_going: &dyn Fn(u64) -> bool,
) -> io::Result<(u32, u64)> {
    let mut deflate = Hashing {
        inner: DeflateEncoder::new(out, Compression::default()),
        hasher: Hasher::new(),
        size: 0,
    };
    copy_chunks(&mut File::open(path)?, &mut deflate, keep_going)?;
    let Hashing {
        inner,
        hasher,
        size,
    } = deflate;
    inner.finish()?;
    Ok((hasher.finalize(), size))
}

fn finish(out: &mut Counter<impl Write>, entries: &[Entry]) -> io::Result<()> {
    // 0xFFFF itself means ZIP64 to a reader, this one's included.
    let count = u16::try_from(entries.len())
        .ok()
        .filter(|count| *count != 0xFFFF)
        .ok_or_else(too_large)?;
    let start = small(out.written)?;
    entries
        .iter()
        .try_for_each(|entry| central_header(out, entry))?;
    let size = small(out.written - u64::from(start))?;
    put(
        out,
        &[
            &END.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0u16.to_le_bytes(),
            &count.to_le_bytes(),
            &count.to_le_bytes(),
            &size.to_le_bytes(),
            &start.to_le_bytes(),
            &0u16.to_le_bytes(),
        ],
    )?;
    out.flush()
}

/// The moment an MS-DOS time and date name in local time; none for a date ZIP left empty or the system refuses.
fn from_dos_time((time, date): (u16, u16)) -> Option<SystemTime> {
    if date == 0 {
        return None;
    }
    // SAFETY: `tm` is plain C data, valid when zeroed.
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    local.tm_year = i32::from(date >> 9) + 80;
    local.tm_mon = i32::from(date >> 5 & 0xF) - 1;
    local.tm_mday = i32::from(date & 0x1F);
    local.tm_hour = i32::from(time >> 11);
    local.tm_min = i32::from(time >> 5 & 0x3F);
    local.tm_sec = i32::from(time & 0x1F) * 2;
    local.tm_isdst = -1;
    // SAFETY: mktime reads and normalizes only `local`.
    let seconds = unsafe { libc::mktime(&mut local) };
    let seconds = u64::try_from(seconds).ok()?;
    Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn broken() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn central_directory(file: &mut (impl Read + Seek)) -> io::Result<Vec<Entry>> {
    let length = file.seek(SeekFrom::End(0))?;
    let tail_length = length.min(22 + 0xFFFF);
    file.seek(SeekFrom::Start(length - tail_length))?;
    let mut tail = vec![0; tail_length as usize];
    file.read_exact(&mut tail)?;
    let end = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&at| u32_at(&tail, at) == END)
        .ok_or_else(broken)?;
    let (count, offset) = (u16_at(&tail, end + 10), u32_at(&tail, end + 16));
    if count == 0xFFFF || offset == 0xFFFF_FFFF {
        return Err(too_large());
    }
    file.seek(SeekFrom::Start(u64::from(offset)))?;
    (0..count)
        .map(|_| {
            let mut fixed = [0; 46];
            file.read_exact(&mut fixed)?;
            if u32_at(&fixed, 0) != CENTRAL {
                return Err(broken());
            }
            let mut name = vec![0; usize::from(u16_at(&fixed, 28))];
            file.read_exact(&mut name)?;
            let skip = i64::from(u16_at(&fixed, 30)) + i64::from(u16_at(&fixed, 32));
            file.seek(SeekFrom::Current(skip))?;
            let unix = u16_at(&fixed, 4) >> 8 == 3;
            Ok(Entry {
                name,
                flags: u16_at(&fixed, 8),
                method: u16_at(&fixed, 10),
                time: (u16_at(&fixed, 12), u16_at(&fixed, 14)),
                crc: u32_at(&fixed, 16),
                compressed: u32_at(&fixed, 20),
                size: u32_at(&fixed, 24),
                mode: if unix { u32_at(&fixed, 38) >> 16 } else { 0 },
                offset: u32_at(&fixed, 42),
            })
        })
        .collect()
}

/// The path an entry name stands for inside the destination; none for a name that is absolute or climbs out with `..`.
fn safe_name(name: &[u8]) -> Option<PathBuf> {
    let path = Path::new(OsStr::from_bytes(name));
    let inside = path
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    (inside && path.components().next().is_some()).then(|| path.to_path_buf())
}

/// Expands the ZIP file `archive` into the empty folder `into`. An entry that would land outside `into` refuses the
/// whole archive, as do entries that declare more bytes than the disk has free; macOS's `__MACOSX` resource forks are
/// skipped; symlinks are made last, so nothing is written through them. `keep_going` answering false stops it.
pub fn extract(archive: &Path, into: &Path, keep_going: &dyn Fn() -> bool) -> io::Result<()> {
    let mut file = BufReader::new(File::open(archive)?);
    let entries = central_directory(&mut file)?;
    let declared: u64 = entries.iter().map(|entry| u64::from(entry.size)).sum();
    if available_space(into).is_some_and(|free| declared > free) {
        return Err(io::ErrorKind::StorageFull.into());
    }
    let (mut links, mut folders) = (Vec::new(), Vec::new());
    for entry in &entries {
        if !keep_going() {
            return Err(crate::ops::stopped());
        }
        let relative = safe_name(&entry.name).ok_or_else(broken)?;
        if relative.starts_with("__MACOSX") {
            continue;
        }
        let target = into.join(&relative);
        let kind = entry.mode & KIND;
        if kind == DIRECTORY || entry.name.ends_with(b"/") {
            fs::create_dir_all(&target)?;
            folders.push((target, entry.time));
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        if kind == LINK {
            if entry.size > LINK_BYTES {
                return Err(broken());
            }
            let mut data = Vec::new();
            copy_data(&mut file, entry, &mut data, keep_going)?;
            links.push((target, data));
            continue;
        }
        let mut made = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)?;
        copy_data(&mut file, entry, &mut made, keep_going)?;
        if let Some(modified) = from_dos_time(entry.time) {
            let _ = made.set_modified(modified);
        }
        if entry.mode & 0o777 != 0 {
            fs::set_permissions(&target, fs::Permissions::from_mode(entry.mode & 0o777))?;
        }
    }
    links
        .into_iter()
        .try_for_each(|(target, data)| symlink(OsStr::from_bytes(&data), target))?;
    // Last and deepest first: every entry written into a folder moves its date.
    for (folder, time) in folders.into_iter().rev() {
        if let (Some(modified), Ok(folder)) = (from_dos_time(time), File::open(folder)) {
            let _ = folder.set_modified(modified);
        }
    }
    Ok(())
}

// A symlink's target, which is its entry's data; a longer one is no link.
const LINK_BYTES: u32 = 4096;

// Streams an entry's data into `out`, checked against the size and CRC its record declares; a deflated entry that
// inflates past its size stops there, so what `extract` counted is all it writes.
fn copy_data(
    file: &mut (impl Read + Seek),
    entry: &Entry,
    out: &mut impl Write,
    keep_going: &dyn Fn() -> bool,
) -> io::Result<()> {
    let mut header = [0; 30];
    file.seek(SeekFrom::Start(u64::from(entry.offset)))?;
    file.read_exact(&mut header)?;
    if u32_at(&header, 0) != LOCAL || entry.flags & 0x0001 != 0 {
        return Err(broken());
    }
    let skip = i64::from(u16_at(&header, 26)) + i64::from(u16_at(&header, 28));
    file.seek(SeekFrom::Current(skip))?;
    let packed = file.take(u64::from(entry.compressed));
    let mut checked = Hashing {
        inner: out,
        hasher: Hasher::new(),
        size: 0,
    };
    let size = u64::from(entry.size);
    let mut data: Box<dyn Read> = match entry.method {
        STORED => Box::new(packed.take(size)),
        DEFLATED => Box::new(DeflateDecoder::new(packed).take(size + 1)),
        _ => return Err(io::ErrorKind::Unsupported.into()),
    };
    copy_chunks(&mut data, &mut checked, &|_| keep_going())?;
    if checked.size != size || checked.hasher.finalize() != entry.crc {
        return Err(broken());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fushi-zip-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn compress_and_extract_round_trip_folders_files_and_links() {
        let dir = scratch("round");
        fs::create_dir_all(dir.join("carpeta/vacía")).unwrap();
        fs::write(dir.join("carpeta/año.txt"), "hola ".repeat(500)).unwrap();
        fs::set_permissions(
            dir.join("carpeta/año.txt"),
            fs::Permissions::from_mode(0o640),
        )
        .unwrap();
        symlink("año.txt", dir.join("carpeta/enlace")).unwrap();
        fs::write(dir.join("nota.txt"), "").unwrap();
        let dated = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        for path in ["carpeta/año.txt", "carpeta/vacía"] {
            let file = File::open(dir.join(path)).unwrap();
            file.set_modified(dated).unwrap();
        }
        let archive = dir.join("Archivo.zip");
        compress(
            &[dir.join("carpeta"), dir.join("nota.txt")],
            &archive,
            &|_| true,
        )
        .unwrap();
        assert!(compress(&[dir.join("nota.txt")], &archive, &|_| true).is_err());
        let out = dir.join("out");
        fs::create_dir(&out).unwrap();
        extract(&archive, &out, &|| true).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("carpeta/año.txt")).unwrap(),
            "hola ".repeat(500)
        );
        let mode = fs::metadata(out.join("carpeta/año.txt")).unwrap().mode();
        assert_eq!(mode & 0o777, 0o640);
        assert_eq!(
            fs::read_link(out.join("carpeta/enlace")).unwrap(),
            Path::new("año.txt")
        );
        assert!(out.join("carpeta/vacía").is_dir());
        for path in ["carpeta/año.txt", "carpeta/vacía"] {
            let modified = fs::metadata(out.join(path)).unwrap().modified().unwrap();
            assert_eq!(modified, dated, "{path}");
        }
        assert_eq!(fs::read(out.join("nota.txt")).unwrap(), b"");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn safe_name_refuses_names_that_leave_the_destination() {
        assert_eq!(safe_name(b"a/b.txt"), Some(PathBuf::from("a/b.txt")));
        assert_eq!(safe_name(b"../escape"), None);
        assert_eq!(safe_name(b"a/../../escape"), None);
        assert_eq!(safe_name(b"/etc/passwd"), None);
        assert_eq!(safe_name(b""), None);
    }

    #[test]
    fn extract_refuses_an_archive_that_climbs_out() {
        let dir = scratch("slip");
        let entry = Entry {
            name: b"../escape".to_vec(),
            flags: UTF8,
            method: STORED,
            time: (0, 0x21),
            crc: crc32fast::hash(b"x"),
            compressed: 1,
            size: 1,
            mode: 0o100_644,
            offset: 0,
        };
        fs::write(dir.join("evil.zip"), one_entry(&entry, b"x")).unwrap();
        fs::create_dir(dir.join("out")).unwrap();
        assert!(extract(&dir.join("evil.zip"), &dir.join("out"), &|| true).is_err());
        assert!(!dir.join("escape").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_entry_that_inflates_past_its_size_stops_there() {
        let dir = scratch("bomb");
        let mut packed = DeflateEncoder::new(Vec::new(), Compression::default());
        packed.write_all(&vec![0; 1 << 20]).unwrap();
        let packed = packed.finish().unwrap();
        let entry = Entry {
            name: b"zeros".to_vec(),
            flags: UTF8,
            method: DEFLATED,
            time: (0, 0x21),
            crc: crc32fast::hash(&[0; 10]),
            compressed: packed.len() as u32,
            size: 10,
            mode: 0o100_644,
            offset: 0,
        };
        fs::write(dir.join("bomb.zip"), one_entry(&entry, &packed)).unwrap();
        fs::create_dir(dir.join("out")).unwrap();
        assert!(extract(&dir.join("bomb.zip"), &dir.join("out"), &|| true).is_err());
        assert!(fs::metadata(dir.join("out/zeros")).unwrap().len() <= 11);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_archive_inside_what_it_holds_leaves_itself_out() {
        let dir = scratch("own");
        fs::write(dir.join("nota.txt"), "n").unwrap();
        let archive = dir.join("Archivo.zip");
        compress(std::slice::from_ref(&dir), &archive, &|written| {
            assert!(written < 100, "the archive read itself");
            true
        })
        .unwrap();
        let entries = central_directory(&mut File::open(&archive).unwrap()).unwrap();
        assert_eq!(entries.len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn entries_larger_than_the_free_space_or_stopped_midway_are_refused() {
        let dir = scratch("space");
        let entry = |compressed: u32, size| Entry {
            name: b"zeros".to_vec(),
            flags: UTF8,
            method: STORED,
            time: (0, 0x21),
            crc: 0,
            compressed,
            size,
            mode: 0o100_644,
            offset: 0,
        };
        let mut archive = one_entry(&entry(0, 0), b"");
        let start = archive.len() - 22 - 46 - 5;
        let mut huge = Vec::new();
        central_header(&mut huge, &entry(u32::MAX, u32::MAX)).unwrap();
        let records = huge.repeat(0xFFFE);
        let end = archive.split_off(archive.len() - 22);
        archive.truncate(start);
        archive.extend(records);
        archive.extend(&end[..8]);
        archive.extend([0xFE, 0xFF, 0xFE, 0xFF]);
        archive.extend(&end[12..]);
        fs::write(dir.join("huge.zip"), archive).unwrap();
        fs::create_dir(dir.join("out")).unwrap();
        let refused = extract(&dir.join("huge.zip"), &dir.join("out"), &|| true).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::StorageFull);
        assert_eq!(fs::read_dir(dir.join("out")).unwrap().count(), 0);
        let data = vec![0; 20 << 20];
        let long = one_entry(&entry(data.len() as u32, data.len() as u32), &data);
        fs::write(dir.join("long.zip"), long).unwrap();
        let asked = std::cell::Cell::new(0);
        let stopped = extract(&dir.join("long.zip"), &dir.join("out"), &|| {
            asked.set(asked.get() + 1);
            asked.get() < 3
        });
        assert!(crate::ops::is_stopped(&stopped.unwrap_err()));
        assert!(fs::metadata(dir.join("out/zeros")).unwrap().len() < data.len() as u64);
        fs::remove_dir_all(dir).unwrap();
    }

    // An archive of one entry at offset 0 holding `data`.
    fn one_entry(entry: &Entry, data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        local_header(&mut bytes, entry).unwrap();
        bytes.extend(data);
        let start = bytes.len() as u32;
        central_header(&mut bytes, entry).unwrap();
        let size = bytes.len() as u32 - start;
        put(
            &mut bytes,
            &[
                &END.to_le_bytes(),
                &[0; 4],
                &1u16.to_le_bytes(),
                &1u16.to_le_bytes(),
                &size.to_le_bytes(),
                &start.to_le_bytes(),
                &[0; 2],
            ],
        )
        .unwrap();
        bytes
    }
}
