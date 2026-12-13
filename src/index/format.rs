//! The index file (docs/indexing.md, «File format»): a fixed header with a checksum, then the entries
//! breadth-first with front-coded names. The file is input: every count and offset is checked, and a file that
//! fails any check is rebuilt from the disk, never trusted.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::volume::{KIND, Kind, MAX_ENTRIES, MOUNT, ROOT, Volume};

const MAGIC: &[u8; 8] = b"FUSHIIDX";
/// Bumped whenever the layout changes; a file of another version is rebuilt.
pub const VERSION: u32 = 2;
// Magic, version, file system id and subvolume, body length, CRC-32 of the body.
const HEADER: usize = 8 + 4 + 8 + 8 + 8 + 4;
// The shortest entry: parent, flags, shared prefix, suffix length (one byte each, an empty suffix only for the
// root), size, blocks and stamp.
const SMALLEST_ENTRY: usize = 7;

/// A saved volume: the file system it indexes, the folder its root stands for, and its entries.
#[derive(Debug)]
pub struct Saved {
    pub id: (u64, u64),
    pub root: PathBuf,
    pub volume: Volume,
}

fn put(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn zigzag(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

fn unzigzag(value: u64) -> i64 {
    (value >> 1) as i64 ^ -((value & 1) as i64)
}

/// The volume's live entries in file order: breadth-first from the root, each folder's entries by name bytes.
fn order(volume: &Volume) -> Vec<u32> {
    let mut order = Vec::with_capacity(volume.live());
    let mut queue = VecDeque::from([ROOT]);
    while let Some(id) = queue.pop_front() {
        order.push(id);
        let mut kids: Vec<u32> = volume.kids.get(&id).map_or_else(Vec::new, |kids| {
            kids.iter()
                .copied()
                .filter(|&kid| volume.alive(kid))
                .collect()
        });
        kids.sort_by(|&a, &b| volume.name(a).cmp(volume.name(b)));
        queue.extend(kids);
    }
    order
}

/// The file for `volume`, which compacts it: dead entries and replaced names are left out.
pub fn encode(id: (u64, u64), root: &Path, volume: &Volume) -> Vec<u8> {
    let order = order(volume);
    let mut index = vec![u32::MAX; volume.slots()];
    for (at, &id) in order.iter().enumerate() {
        index[id as usize] = at as u32;
    }
    let mut body = Vec::with_capacity(order.len() * 32);
    let root = root.as_os_str().as_bytes();
    put(&mut body, root.len() as u64);
    body.extend_from_slice(root);
    put(&mut body, volume.tag_names.len() as u64);
    for tag in &volume.tag_names {
        put(&mut body, tag.len() as u64);
        body.extend_from_slice(tag.as_bytes());
    }
    put(&mut body, order.len() as u64);
    let (mut previous, mut previous_stamp): (&[u8], i64) = (b"", 0);
    for (at, &id) in order.iter().enumerate() {
        let parent = match id {
            ROOT => 0,
            _ => at as u64 - u64::from(index[volume.parent[id as usize] as usize]),
        };
        let name = volume.name(id);
        let shared = previous
            .iter()
            .zip(name)
            .take_while(|(a, b)| a == b)
            .count();
        put(&mut body, parent);
        body.push(volume.flags[id as usize] & (KIND | MOUNT));
        put(&mut body, shared as u64);
        put(&mut body, (name.len() - shared) as u64);
        body.extend_from_slice(&name[shared..]);
        put(&mut body, volume.size[id as usize]);
        put(&mut body, u64::from(volume.blocks[id as usize]));
        let stamp = volume.stamp[id as usize];
        put(&mut body, zigzag(stamp.wrapping_sub(previous_stamp)));
        (previous, previous_stamp) = (name, stamp);
    }
    let mut tagged: Vec<(u32, u16)> = volume
        .tagged
        .iter()
        .map(|&(id, tag)| (index[id as usize], tag))
        .filter(|&(at, _)| at != u32::MAX)
        .collect();
    tagged.sort_unstable();
    put(&mut body, tagged.len() as u64);
    let mut previous = 0;
    for (at, tag) in tagged {
        put(&mut body, u64::from(at - previous));
        put(&mut body, u64::from(tag));
        previous = at;
    }
    let mut file = Vec::with_capacity(HEADER + body.len());
    file.extend_from_slice(MAGIC);
    file.extend_from_slice(&VERSION.to_le_bytes());
    file.extend_from_slice(&id.0.to_le_bytes());
    file.extend_from_slice(&id.1.to_le_bytes());
    file.extend_from_slice(&(body.len() as u64).to_le_bytes());
    file.extend_from_slice(&crc32fast::hash(&body).to_le_bytes());
    file.extend_from_slice(&body);
    file
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(count)?;
        let taken = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            let bits = u64::from(byte & 0x7f);
            // The tenth byte may carry only the top bit.
            if shift == 63 && bits > 1 {
                return None;
            }
            value |= bits << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    /// A count or length that must fit in what is left of the file, at `unit` bytes each at least.
    fn count(&mut self, unit: usize) -> Option<usize> {
        let count = usize::try_from(self.varint()?).ok()?;
        (count.checked_mul(unit)? <= self.bytes.len() - self.at).then_some(count)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
}

/// The volume in `file`, or None when the file is not a whole, valid index of this version.
pub fn decode(file: &[u8]) -> Option<Saved> {
    let mut header = Reader { bytes: file, at: 0 };
    if header.take(8)? != MAGIC || header.u32()? != VERSION {
        return None;
    }
    let id = (header.u64()?, header.u64()?);
    let length = usize::try_from(header.u64()?).ok()?;
    let crc = header.u32()?;
    let body = file.get(HEADER..)?;
    if body.len() != length || crc32fast::hash(body) != crc {
        return None;
    }
    let mut reader = Reader { bytes: body, at: 0 };
    let root_length = reader.count(1)?;
    let root = PathBuf::from(OsStr::from_bytes(reader.take(root_length)?));
    if !root.is_absolute() {
        return None;
    }
    let mut volume = Volume::default();
    let tag_count = reader.count(1)?;
    if tag_count > usize::from(u16::MAX) + 1 {
        return None;
    }
    for _ in 0..tag_count {
        let length = reader.count(1)?;
        volume
            .tag_names
            .push(String::from_utf8(reader.take(length)?.to_vec()).ok()?);
    }
    let count = reader.count(SMALLEST_ENTRY)?;
    if count == 0 || count > MAX_ENTRIES {
        return None;
    }
    let mut name: Vec<u8> = Vec::new();
    let (mut stamp, mut last_parent) = (0i64, 0u32);
    for at in 0..count as u32 {
        let delta = reader.varint()?;
        let flags = reader.byte()?;
        let shared = usize::try_from(reader.varint()?).ok()?;
        let suffix = reader.count(1)?;
        if shared > name.len() {
            return None;
        }
        let previous = std::mem::take(&mut name);
        name.extend_from_slice(&previous[..shared]);
        name.extend_from_slice(reader.take(suffix)?);
        let size = reader.varint()?;
        let blocks = u32::try_from(reader.varint()?).ok()?;
        stamp = stamp.wrapping_add(unzigzag(reader.varint()?));
        let kind = Kind::of(flags);
        if flags & !(KIND | MOUNT) != 0 || (flags & MOUNT != 0 && kind != Kind::Folder) {
            return None;
        }
        if at == ROOT {
            if delta != 0
                || flags != Kind::Folder as u8
                || !name.is_empty()
                || size != 0
                || blocks != 0
            {
                return None;
            }
            volume.stamp[0] = stamp;
            continue;
        }
        let bad_name =
            matches!(&name[..], b"" | b"." | b"..") || name.contains(&b'/') || name.contains(&0);
        if delta == 0 || delta > u64::from(at) || bad_name {
            return None;
        }
        let parent = at - delta as u32;
        // Breadth-first order keeps each folder's entries together, sorted: no name twice in one folder.
        let sorted =
            parent > last_parent || (parent == last_parent && (at == 1 || previous < name));
        if !sorted || volume.parent.len() != at as usize {
            return None;
        }
        if volume.flags[parent as usize] != Kind::Folder as u8 {
            return None;
        }
        last_parent = parent;
        volume.push(parent, &name, flags, (size, u64::from(blocks)), stamp);
        volume.kids.entry(parent).or_default().push(at);
    }
    let pairs = reader.count(2)?;
    let mut previous: Option<(u32, u16)> = None;
    for _ in 0..pairs {
        let entry = u64::from(previous.map_or(0, |pair| pair.0)) + reader.varint()?;
        let tag = reader.varint()?;
        let pair = (u32::try_from(entry).ok()?, u16::try_from(tag).ok()?);
        if pair.0 as usize >= count
            || usize::from(pair.1) >= tag_count
            || previous.is_some_and(|last| last >= pair)
        {
            return None;
        }
        volume.tagged.insert(pair);
        previous = Some(pair);
    }
    (reader.at == body.len()).then_some(Saved { id, root, volume })
}

#[cfg(test)]
mod tests {
    use super::super::volume::tests::{child, sample};
    use super::*;

    const ID: (u64, u64) = (0x1234, 5);

    fn names(volume: &Volume) -> Vec<(PathBuf, Kind, u64, i64, Vec<String>)> {
        let mut all: Vec<_> = (0..volume.slots() as u32)
            .filter(|&id| volume.alive(id))
            .map(|id| {
                let hit = volume.hit(Path::new("/r"), id);
                let tags = volume.tags(id).into_iter().map(str::to_owned).collect();
                (hit.path, hit.kind, hit.size, hit.stamp, tags)
            })
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    #[test]
    fn a_volume_survives_the_file_and_comes_back_compact() {
        let mut volume = sample();
        let docs = volume.lookup(Path::new("Docs")).unwrap();
        // A dead entry and a negative stamp.
        let mut listing = vec![
            child("Notes.md", Kind::File, -5),
            child("Deep", Kind::Folder, 16),
        ];
        listing[0].tags = vec!["Work".into()];
        volume.apply(docs, 11, listing);
        let mut mount = child("Volume", Kind::Folder, 1);
        mount.mount = true;
        volume.apply(
            ROOT,
            10,
            vec![
                child("Docs", Kind::Folder, 11),
                mount,
                child("README", Kind::File, 12),
            ],
        );
        let file = encode(ID, Path::new("/home/ana"), &volume);
        let saved = decode(&file).unwrap();
        assert_eq!(
            (saved.id, saved.root.as_path()),
            (ID, Path::new("/home/ana"))
        );
        assert_eq!(names(&saved.volume), names(&volume));
        assert_eq!(saved.volume.dead, 0);
        assert!(saved.volume.live() < volume.slots());
        assert_eq!(
            saved.volume.subfolders(ROOT).len(),
            1,
            "the mount point is listed, not entered"
        );
        assert_eq!(saved.volume.stamp(ROOT), 10);
        assert_eq!(encode(ID, Path::new("/home/ana"), &saved.volume), file);
    }

    #[test]
    fn a_damaged_file_is_refused_without_a_panic() {
        let volume = sample();
        let file = encode(ID, Path::new("/home/ana"), &volume);
        for length in 0..file.len() {
            assert!(decode(&file[..length]).is_none());
        }
        let mut wrong = file.clone();
        wrong[8] ^= 0xff;
        assert!(decode(&wrong).is_none(), "another version");
        // Garbled bodies with a matching checksum reach every bounds check.
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..20_000 {
            let mut garbled = file.clone();
            for _ in 0..1 + random() % 4 {
                let at = HEADER + (random() as usize % (file.len() - HEADER));
                garbled[at] = random() as u8;
            }
            let crc = crc32fast::hash(&garbled[HEADER..]).to_le_bytes();
            garbled[HEADER - 4..HEADER].copy_from_slice(&crc);
            if let Some(saved) = decode(&garbled) {
                // Whatever passes still holds together: every path resolves to an entry.
                for id in 1..saved.volume.slots() as u32 {
                    let path = saved.volume.path(Path::new("/"), id);
                    assert_eq!(
                        saved.volume.lookup(path.strip_prefix("/").unwrap()),
                        Some(id)
                    );
                }
            }
        }
        let mut long = file.clone();
        long.push(0);
        assert!(decode(&long).is_none(), "trailing bytes");
    }

    #[test]
    fn varints_and_zigzag_round_trip() {
        for value in [0, 1, 127, 128, 300, u64::MAX] {
            let mut out = Vec::new();
            put(&mut out, value);
            assert_eq!(Reader { bytes: &out, at: 0 }.varint(), Some(value));
        }
        assert_eq!(
            Reader {
                bytes: &[0xff; 11],
                at: 0
            }
            .varint(),
            None
        );
        for value in [0, -1, 1, i64::MIN, i64::MAX] {
            assert_eq!(unzigzag(zigzag(value)), value);
        }
    }
}
