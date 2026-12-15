//! The Apple File Conduit client (`com.apple.afc`, docs/ios-devices.md): list, stat and read, and the lock a backup
//! holds. It has no call that writes, renames or removes.

use std::collections::HashMap;
use std::io::{self, Read, Write};

use super::lockdown::{Lockdown, Stream, read_whole};

const MAGIC: &[u8; 8] = b"CFA6LPAA";
pub(super) const HEADER: usize = 40;
// The most a reply may carry; a larger one is not AFC talking.
const MAX_PACKET: u64 = 1 << 26;
/// The read size libimobiledevice uses: large enough for USB 2 speed, small enough to show progress.
pub(super) const CHUNK: usize = 1 << 20;

pub(super) const STATUS: u64 = 1;
pub(super) const DATA: u64 = 2;
pub(super) const READ_DIR: u64 = 3;
pub(super) const GET_FILE_INFO: u64 = 10;
pub(super) const GET_DEVICE_INFO: u64 = 11;
pub(super) const FILE_OPEN: u64 = 13;
pub(super) const FILE_OPEN_RESULT: u64 = 14;
pub(super) const FILE_READ: u64 = 15;
pub(super) const FILE_CLOSE: u64 = 20;
pub(super) const FILE_LOCK: u64 = 27;

const READ_ONLY: u64 = 1;
/// "r+": read and write, never created; iTunes opens its sync lock file so.
pub const READ_WRITE: u64 = 2;
/// flock's exclusive lock, held without blocking (`LOCK_EX | LOCK_NB`), and its release (`LOCK_UN | LOCK_NB`).
pub const LOCK_EXCLUSIVE: u64 = 2 | 4;
pub const UNLOCK: u64 = 8 | 4;

/// The error an AFC status means (libimobiledevice's `afc_error_t`).
pub fn afc_error(code: u64) -> io::Error {
    use io::ErrorKind::*;
    let kind = match code {
        7 => InvalidInput,
        8 => NotFound,
        9 => IsADirectory,
        10 => PermissionDenied,
        11 | 30 => NotConnected,
        12 => TimedOut,
        16 => AlreadyExists,
        18 => StorageFull,
        19 => WouldBlock,
        21 => Interrupted,
        _ => Other,
    };
    io::Error::new(kind, format!("AFC error {code}"))
}

/// What GetFileInfo says about one path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    /// Nanoseconds since 1970.
    pub modified: Option<u64>,
}

/// An AFC connection over `S`, the device's own unless a test plays it.
pub struct Afc<S = Stream> {
    stream: S,
    packet: u64,
}

impl Afc {
    /// AFC on the device with `udid`: a lockdownd session starts the service, then closes.
    pub fn connect(udid: &str) -> io::Result<Self> {
        let mut lockdown = Lockdown::connect(udid)?;
        lockdown.start_session()?;
        Ok(Afc::new(lockdown.start_service("com.apple.afc", false)?))
    }
}

/// One request packet: header, the operation's fields, and the data that follows them.
pub(super) fn packet(number: u64, operation: u64, fields: &[u8], data: &[u8]) -> Vec<u8> {
    let this = (HEADER + fields.len()) as u64;
    let mut out = MAGIC.to_vec();
    for word in [this + data.len() as u64, this, number, operation] {
        out.extend(word.to_le_bytes());
    }
    out.extend(fields);
    out.extend(data);
    out
}

fn path_field(path: &str) -> Vec<u8> {
    let mut field = path.as_bytes().to_vec();
    field.push(0);
    field
}

/// NUL-separated strings, as ReadDir and the info replies carry them.
fn strings(data: &[u8]) -> Vec<String> {
    data.split(|b| *b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect()
}

/// `key\0value\0` pairs.
fn pairs(data: &[u8]) -> HashMap<String, String> {
    let list = strings(data);
    list.chunks(2)
        .filter_map(|pair| Some((pair.first()?.clone(), pair.get(1)?.clone())))
        .collect()
}

/// GetFileInfo's pairs as an `Info`.
fn info(pairs: &HashMap<String, String>) -> Info {
    let number = |key: &str| pairs.get(key).and_then(|value| value.parse::<u64>().ok());
    let kind = pairs.get("st_ifmt").map(String::as_str);
    Info {
        is_dir: kind == Some("S_IFDIR"),
        is_link: kind == Some("S_IFLNK"),
        size: number("st_size").unwrap_or(0),
        modified: number("st_mtime"),
    }
}

impl<S: Read + Write> Afc<S> {
    pub fn new(stream: S) -> Self {
        Afc { stream, packet: 0 }
    }

    // Sends one request and reads its reply: the reply's operation and payload. A status other than 0 is an error.
    fn call(&mut self, operation: u64, fields: &[u8], data: &[u8]) -> io::Result<(u64, Vec<u8>)> {
        self.packet += 1;
        self.stream
            .write_all(&packet(self.packet, operation, fields, data))?;
        let mut header = [0; HEADER];
        read_whole(&mut self.stream, &mut header)?;
        let word = |i: usize| u64::from_le_bytes(header[8 + i * 8..16 + i * 8].try_into().unwrap());
        let (entire, this, operation) = (word(0), word(1), word(3));
        if &header[..8] != MAGIC || this < HEADER as u64 || entire < this || entire > MAX_PACKET {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not an AFC reply",
            ));
        }
        let mut payload = vec![0; entire as usize - HEADER];
        read_whole(&mut self.stream, &mut payload)?;
        if operation == STATUS {
            let code = u64::from_le_bytes(
                payload
                    .get(..8)
                    .and_then(|b| b.try_into().ok())
                    .unwrap_or([0xFF; 8]),
            );
            if code != 0 {
                return Err(afc_error(code));
            }
        }
        Ok((operation, payload))
    }

    fn data(&mut self, operation: u64, fields: &[u8]) -> io::Result<Vec<u8>> {
        match self.call(operation, fields, &[])? {
            (DATA, payload) => Ok(payload),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "AFC reply without data",
            )),
        }
    }

    /// The names in a folder, without `.`, `..` or a name that is not one path component: a copy joins them to a
    /// local folder.
    pub fn read_dir(&mut self, path: &str) -> io::Result<Vec<String>> {
        let names = strings(&self.data(READ_DIR, &path_field(path))?);
        Ok(names
            .into_iter()
            .filter(|name| name != "." && name != ".." && !name.contains('/'))
            .collect())
    }

    pub fn info(&mut self, path: &str) -> io::Result<Info> {
        Ok(info(&pairs(&self.data(GET_FILE_INFO, &path_field(path))?)))
    }

    /// The file system's figures: `FSTotalBytes`, `FSFreeBytes`, `FSBlockSize`, `Model`.
    pub fn device_info(&mut self) -> io::Result<HashMap<String, String>> {
        Ok(pairs(&self.data(GET_DEVICE_INFO, &[])?))
    }

    pub fn open(&mut self, path: &str, mode: u64) -> io::Result<u64> {
        let mut fields = mode.to_le_bytes().to_vec();
        fields.extend(path_field(path));
        match self.call(FILE_OPEN, &fields, &[])? {
            (FILE_OPEN_RESULT, payload) if payload.len() >= 8 => {
                Ok(u64::from_le_bytes(payload[..8].try_into().unwrap()))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "AFC open without a handle",
            )),
        }
    }

    pub fn close(&mut self, handle: u64) -> io::Result<()> {
        self.call(FILE_CLOSE, &handle.to_le_bytes(), &[]).map(drop)
    }

    /// Streams the file at `path` into `out` in `CHUNK`s, calling `progress` with the bytes so far; `progress`
    /// returning false stops it.
    pub fn read_file(
        &mut self,
        path: &str,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> io::Result<u64> {
        let handle = self.open(path, READ_ONLY)?;
        let result = (|| {
            let mut done = 0u64;
            loop {
                let mut fields = handle.to_le_bytes().to_vec();
                fields.extend((CHUNK as u64).to_le_bytes());
                let chunk = self.data(FILE_READ, &fields)?;
                if chunk.is_empty() {
                    return Ok(done);
                }
                out.write_all(&chunk)?;
                done += chunk.len() as u64;
                if !progress(done) {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
                }
            }
        })();
        let closed = self.close(handle);
        let done = result?;
        closed.map(|_| done)
    }

    /// flock on an open file: `LOCK_EXCLUSIVE` or `UNLOCK`.
    pub fn lock(&mut self, handle: u64, operation: u64) -> io::Result<()> {
        let mut fields = handle.to_le_bytes().to_vec();
        fields.extend(operation.to_le_bytes());
        self.call(FILE_LOCK, &fields, &[]).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A device that answers from a script: each write takes the next reply.
    struct Scripted {
        sent: Vec<Vec<u8>>,
        replies: Vec<Vec<u8>>,
        reading: io::Cursor<Vec<u8>>,
    }

    impl Read for Scripted {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.reading.read(buf)
        }
    }

    impl Write for Scripted {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.sent.push(buf.to_vec());
            self.reading = io::Cursor::new(self.replies.remove(0));
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn reply(operation: u64, payload: &[u8]) -> Vec<u8> {
        packet(0, operation, &[], payload)
    }

    fn device(replies: Vec<Vec<u8>>) -> Afc<Scripted> {
        Afc::new(Scripted {
            sent: Vec::new(),
            replies,
            reading: io::Cursor::new(Vec::new()),
        })
    }

    #[test]
    fn a_packet_counts_its_fields_and_data_apart() {
        let bytes = packet(5, FILE_LOCK, &7u64.to_le_bytes(), b"abc");
        assert_eq!(&bytes[..8], MAGIC);
        let word = |i: usize| u64::from_le_bytes(bytes[8 + i * 8..16 + i * 8].try_into().unwrap());
        assert_eq!((word(0), word(1), word(2), word(3)), (51, 48, 5, FILE_LOCK));
    }

    #[test]
    fn lists_a_folder_without_dot_entries_or_paths() {
        let mut afc = device(vec![reply(
            DATA,
            b".\0..\0DCIM\0../../.bashrc\0/etc/x\0Downloads\0",
        )]);
        assert_eq!(afc.read_dir("/").unwrap(), ["DCIM", "Downloads"]);
        assert_eq!(&afc.stream.sent[0][HEADER..], b"/\0");
    }

    #[test]
    fn reads_file_info_and_device_figures() {
        let stat = b"st_size\x00002048\0st_blocks\x008\0st_nlink\x001\0st_ifmt\0S_IFREG\0st_mtime\x001389000000000000000\0";
        let figures =
            b"Model\0iPhone3,1\0FSTotalBytes\x0014000000000\0FSFreeBytes\x001000\0FSBlockSize\x004096\0";
        let mut afc = device(vec![reply(DATA, stat), reply(DATA, figures)]);
        let found = afc.info("/DCIM/100APPLE/IMG_0001.JPG").unwrap();
        assert_eq!(
            found,
            Info {
                is_dir: false,
                is_link: false,
                size: 2048,
                modified: Some(1_389_000_000_000_000_000)
            }
        );
        assert_eq!(afc.device_info().unwrap()["FSFreeBytes"], "1000");
    }

    #[test]
    fn a_status_reply_becomes_its_error() {
        let mut afc = device(vec![reply(STATUS, &8u64.to_le_bytes())]);
        assert_eq!(
            afc.info("/nope").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn reads_a_file_in_chunks_and_closes_it() {
        let mut afc = device(vec![
            reply(FILE_OPEN_RESULT, &9u64.to_le_bytes()),
            reply(DATA, b"hello "),
            reply(DATA, b"world"),
            reply(DATA, b""),
            reply(STATUS, &0u64.to_le_bytes()),
        ]);
        let mut out = Vec::new();
        let mut seen = Vec::new();
        let done = afc
            .read_file("/a.txt", &mut out, &mut |n| {
                seen.push(n);
                true
            })
            .unwrap();
        assert_eq!(
            (done, out.as_slice(), seen),
            (11, &b"hello world"[..], vec![6, 11])
        );
        let close = &afc.stream.sent[4];
        assert_eq!(
            u64::from_le_bytes(close[32..40].try_into().unwrap()),
            FILE_CLOSE
        );
    }

    #[test]
    fn a_busy_lock_is_would_block_and_the_lock_names_its_handle() {
        let mut afc = device(vec![
            reply(STATUS, &19u64.to_le_bytes()),
            reply(STATUS, &0u64.to_le_bytes()),
        ]);
        let busy = afc.lock(4, LOCK_EXCLUSIVE).unwrap_err();
        assert_eq!(busy.kind(), io::ErrorKind::WouldBlock);
        afc.lock(4, UNLOCK).unwrap();
        let sent = &afc.stream.sent[1];
        let word = |at: usize| u64::from_le_bytes(sent[at..at + 8].try_into().unwrap());
        assert_eq!((word(32), word(40), word(48)), (FILE_LOCK, 4, UNLOCK));
    }

    #[test]
    fn afc_statuses_keep_their_meaning() {
        assert_eq!(afc_error(8).kind(), io::ErrorKind::NotFound);
        assert_eq!(afc_error(10).kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(afc_error(99).kind(), io::ErrorKind::Other);
    }
}
