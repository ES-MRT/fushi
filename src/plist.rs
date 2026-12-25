//! Property lists: XML both ways, binary read only. usbmuxd and lockdownd speak them, the device's services answer
//! in binary ones, a backup keeps XML ones, and a `.savedSearch` is either. Apple's format: <https://opensource.apple.com/source/CF/CF-1153.18/CFBinaryPList.c>.

use std::cell::Cell;

/// One plist value. A dictionary keeps its keys in the order read or written.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Real(f64),
    String(String),
    Data(Vec<u8>),
    /// Seconds since 2001-01-01, as Core Foundation stores a date.
    Date(f64),
    Array(Vec<Value>),
    Dict(Vec<(String, Value)>),
}

impl Value {
    /// A dictionary from string pairs, as the tests write replies.
    #[cfg(test)]
    pub fn dict<const N: usize>(pairs: [(&str, Value); N]) -> Value {
        Value::Dict(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::String(text) => Some(text),
            _ => None,
        }
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Value::Int(n) => Some(*n),
            Value::Real(n) => Some(*n as i64),
            _ => None,
        }
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn data(&self, key: &str) -> Option<&[u8]> {
        match self.get(key)? {
            Value::Data(bytes) => Some(bytes),
            _ => None,
        }
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Value::String(text.to_owned())
    }
}

/// The value as an XML plist document.
pub fn to_xml(value: &Value) -> Vec<u8> {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n",
    );
    write_xml(value, &mut out);
    out.push_str("\n</plist>\n");
    out.into_bytes()
}

fn write_xml(value: &Value, out: &mut String) {
    match value {
        Value::Bool(b) => out.push_str(if *b { "<true/>" } else { "<false/>" }),
        Value::Int(n) => out.push_str(&format!("<integer>{n}</integer>")),
        Value::Real(n) => out.push_str(&format!("<real>{n}</real>")),
        Value::String(text) => out.push_str(&format!("<string>{}</string>", escape(text))),
        Value::Data(bytes) => out.push_str(&format!("<data>{}</data>", base64(bytes))),
        Value::Date(seconds) => out.push_str(&format!("<date>{}</date>", iso_date(*seconds))),
        Value::Array(items) => {
            out.push_str("<array>");
            items.iter().for_each(|item| write_xml(item, out));
            out.push_str("</array>");
        }
        Value::Dict(pairs) => {
            out.push_str("<dict>");
            for (key, value) in pairs {
                out.push_str(&format!("<key>{}</key>", escape(key)));
                write_xml(value, out);
            }
            out.push_str("</dict>");
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// An XML or binary plist; None when it is neither or is malformed.
pub fn parse(bytes: &[u8]) -> Option<Value> {
    if bytes.starts_with(b"bplist00") {
        return parse_binary(bytes);
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let body = &text[text.find("<plist")?..];
    let mut reader = Xml {
        text: &body[body.find('>')? + 1..],
    };
    reader.value(0)
}

// A reader over the plist body: tags, text and self-closing tags, nothing else XML allows.
struct Xml<'a> {
    text: &'a str,
}

impl<'a> Xml<'a> {
    // The next tag's name and whether it closes itself, skipping whitespace and comments.
    fn tag(&mut self) -> Option<(&'a str, bool)> {
        loop {
            self.text = self.text.trim_start();
            if let Some(rest) = self.text.strip_prefix("<!--") {
                self.text = &rest[rest.find("-->")? + 3..];
                continue;
            }
            let rest = self.text.strip_prefix('<')?;
            let end = rest.find('>')?;
            let inner = &rest[..end];
            self.text = &rest[end + 1..];
            return Some(match inner.strip_suffix('/') {
                Some(name) => (name.trim(), true),
                None => (inner.trim(), false),
            });
        }
    }

    // The text up to `</name>`, consumed.
    fn text_until(&mut self, name: &str) -> Option<String> {
        let close = format!("</{name}>");
        let end = self.text.find(&close)?;
        let text = unescape(&self.text[..end]);
        self.text = &self.text[end + close.len()..];
        Some(text)
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        let (name, empty) = self.tag()?;
        self.value_of(name, empty, depth)
    }

    // `depth` stops a reply nested deep enough to overflow the stack.
    fn value_of(&mut self, name: &str, empty: bool, depth: usize) -> Option<Value> {
        if depth > 64 {
            return None;
        }
        let text = |me: &mut Self| match empty {
            true => Some(String::new()),
            false => me.text_until(name),
        };
        Some(match name {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "integer" => Value::Int(parse_int(text(self)?.trim())?),
            "real" => Value::Real(text(self)?.trim().parse().ok()?),
            "string" => Value::String(text(self)?),
            "data" => Value::Data(unbase64(&text(self)?)?),
            "date" => Value::Date(parse_iso_date(text(self)?.trim())?),
            "array" if empty => Value::Array(Vec::new()),
            "dict" if empty => Value::Dict(Vec::new()),
            "array" => {
                let mut items = Vec::new();
                loop {
                    match self.tag()? {
                        ("/array", _) => break Value::Array(items),
                        (name, empty) => items.push(self.value_of(name, empty, depth + 1)?),
                    }
                }
            }
            "dict" => {
                let mut pairs = Vec::new();
                loop {
                    match self.tag()? {
                        ("/dict", _) => break Value::Dict(pairs),
                        ("key", false) => {
                            let key = self.text_until("key")?;
                            pairs.push((key, self.value(depth + 1)?));
                        }
                        ("key", true) => pairs.push((String::new(), self.value(depth + 1)?)),
                        _ => return None,
                    }
                }
            }
            _ => return None,
        })
    }
}

// Unsigned 64-bit values (a capacity in bytes past i64 never happens, but a device ID can) wrap rather than fail.
fn parse_int(text: &str) -> Option<i64> {
    text.parse::<i64>()
        .ok()
        .or_else(|| text.parse::<u64>().ok().map(|n| n as i64))
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(match i <= chunk.len() {
                true => ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char,
                false => '=',
            });
        }
    }
    out
}

/// Base64 that skips whitespace (XML wraps it in lines).
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut bits, mut count) = (0u32, 0);
    for byte in text
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
    {
        let value = ALPHABET.iter().position(|a| *a == byte)? as u32;
        bits = bits << 6 | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

// Seconds since 2001-01-01T00:00:00Z ↔ ISO 8601 `YYYY-MM-DDTHH:MM:SSZ` (civil-from-days, Howard Hinnant's algorithm).
const EPOCH_2001: i64 = 978_307_200;

fn iso_date(seconds: f64) -> String {
    let unix = (seconds as i64).saturating_add(EPOCH_2001);
    let (days, rest) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

fn parse_iso_date(text: &str) -> Option<f64> {
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + hour * 3600 + minute * 60 + second - EPOCH_2001) as f64)
}

fn parse_binary(bytes: &[u8]) -> Option<Value> {
    let trailer = bytes.get(bytes.len().checked_sub(32)?..)?;
    let offset_size = trailer[6] as usize;
    let ref_size = trailer[7] as usize;
    let count = be(&trailer[8..16]) as usize;
    let top = be(&trailer[16..24]) as usize;
    let table = be(&trailer[24..32]) as usize;
    // Each object takes a byte at least, and a size past 8 bytes does not fit the u64 it encodes.
    if !(1..=8).contains(&offset_size) || !(1..=8).contains(&ref_size) || count > bytes.len() {
        return None;
    }
    let offsets = (0..count)
        .map(|i| {
            let at = table.checked_add(i * offset_size)?;
            Some(be(bytes.get(at..at.checked_add(offset_size)?)?) as usize)
        })
        .collect::<Option<Vec<_>>>()?;
    let reader = Binary {
        bytes,
        offsets,
        ref_size,
        visits: Cell::new(bytes.len()),
        copies: Cell::new(bytes.len().saturating_add(64 << 20)),
    };
    reader.object(top, 0)
}

fn be(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |n, b| n << 8 | *b as u64)
}

struct Binary<'a> {
    bytes: &'a [u8],
    offsets: Vec<usize>,
    ref_size: usize,
    // Apple's writer shares no array or dictionary (_flattenPlist), so a real file visits each reference once; a
    // crafted one whose containers share children would expand exponentially.
    visits: Cell<usize>,
    // Strings and data are shared, and each reference copies them: the copies pass the file's size by 64 MB at most.
    copies: Cell<usize>,
}

impl Binary<'_> {
    // `depth` stops a crafted file whose objects refer to each other.
    fn object(&self, index: usize, depth: usize) -> Option<Value> {
        if depth > 64 || self.visits.get() == 0 {
            return None;
        }
        self.visits.set(self.visits.get() - 1);
        let at = *self.offsets.get(index)?;
        let marker = *self.bytes.get(at)?;
        let (kind, info) = (marker >> 4, (marker & 15) as usize);
        let slice = |from: usize, len: usize| self.bytes.get(from..from.checked_add(len)?);
        // A length of 15 means the real length follows as an int object.
        let length = || -> Option<(usize, usize)> {
            if info != 15 {
                return Some((info, at + 1));
            }
            let size = 1usize << (*self.bytes.get(at + 1)? & 15);
            Some((be(slice(at + 2, size)?) as usize, at + 2 + size))
        };
        Some(match kind {
            0 => match marker {
                8 => Value::Bool(false),
                9 => Value::Bool(true),
                _ => return None,
            },
            1 => {
                let raw = be(slice(at + 1, 1 << info)?);
                Value::Int(raw as i64)
            }
            2 => match info {
                2 => Value::Real(f32::from_bits(be(slice(at + 1, 4)?) as u32) as f64),
                3 => Value::Real(f64::from_bits(be(slice(at + 1, 8)?))),
                _ => return None,
            },
            3 => Value::Date(f64::from_bits(be(slice(at + 1, 8)?))),
            4 => {
                let (len, from) = length()?;
                self.copy(len)?;
                Value::Data(slice(from, len)?.to_vec())
            }
            5 => {
                let (len, from) = length()?;
                self.copy(len)?;
                Value::String(String::from_utf8_lossy(slice(from, len)?).into_owned())
            }
            6 => {
                let (len, from) = length()?;
                self.copy(len.checked_mul(2)?)?;
                let units: Vec<u16> = slice(from, len.checked_mul(2)?)?
                    .chunks(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                    .collect();
                Value::String(String::from_utf16_lossy(&units))
            }
            10 => {
                let (len, from) = length()?;
                Value::Array(
                    (0..len)
                        .map(|i| self.object(self.reference(from, i)?, depth + 1))
                        .collect::<Option<_>>()?,
                )
            }
            13 => {
                let (len, from) = length()?;
                let pairs = (0..len)
                    .map(|i| {
                        let key = match self.object(self.reference(from, i)?, depth + 1)? {
                            Value::String(key) => key,
                            _ => return None,
                        };
                        let value =
                            self.object(self.reference(from, len.checked_add(i)?)?, depth + 1)?;
                        Some((key, value))
                    })
                    .collect::<Option<_>>()?;
                Value::Dict(pairs)
            }
            _ => return None,
        })
    }

    fn copy(&self, len: usize) -> Option<()> {
        self.copies.set(self.copies.get().checked_sub(len)?);
        Some(())
    }

    fn reference(&self, from: usize, i: usize) -> Option<usize> {
        let at = from.checked_add(i.checked_mul(self.ref_size)?)?;
        Some(be(self.bytes.get(at..at.checked_add(self.ref_size)?)?) as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_round_trips_every_kind() {
        let value = Value::dict([
            ("MessageType", "Listen".into()),
            ("Count", Value::Int(-3)),
            ("Big", Value::Int(i64::MAX)),
            ("Ratio", Value::Real(0.5)),
            ("Yes", Value::Bool(true)),
            ("Bytes", Value::Data(vec![0, 1, 2, 250, 251])),
            ("When", Value::Date(0.0)),
            ("Escaped", "a < b & c".into()),
            ("List", Value::Array(vec![Value::Bool(false), "x".into()])),
            ("Empty", Value::Dict(Vec::new())),
        ]);
        let xml = to_xml(&value);
        assert!(String::from_utf8_lossy(&xml).contains("<date>2001-01-01T00:00:00Z</date>"));
        assert_eq!(parse(&xml), Some(value));
    }

    #[test]
    fn reads_the_xml_lockdownd_sends() {
        let reply = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
            \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Key</key>\n\t\
            <string>ProductVersion</string>\n\t<key>Request</key>\n\t<string>GetValue</string>\n\t<key>Value</key>\n\t\
            <string>7.1.2</string>\n\t<key>Blob</key>\n\t<data>\n\tTGl\n\tuZQ==\n\t</data>\n\t<key>Free</key>\n\t\
            <integer>18446744073709551615</integer>\n</dict>\n</plist>\n";
        let value = parse(reply).unwrap();
        assert_eq!(value.str("Value"), Some("7.1.2"));
        assert_eq!(value.get("Blob"), Some(&Value::Data(b"Line".to_vec())));
        assert_eq!(value.get("Free"), Some(&Value::Int(-1)));
    }

    #[test]
    fn a_deeply_nested_reply_is_refused() {
        let deep = format!(
            "<plist version=\"1.0\">{}{}</plist>",
            "<array>".repeat(100_000),
            "</array>".repeat(100_000)
        );
        assert_eq!(parse(deep.as_bytes()), None);
        let shallow = "<plist><array><array><true/></array></array></plist>";
        assert!(parse(shallow.as_bytes()).is_some());
    }

    #[test]
    fn base64_matches_rfc_4648() {
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), coded);
            assert_eq!(unbase64(coded).unwrap(), plain.as_bytes());
        }
    }

    #[test]
    fn dates_convert_both_ways() {
        for seconds in [0.0, 1.0e9, -86_400.0, 410_227_200.0] {
            assert_eq!(parse_iso_date(&iso_date(seconds)), Some(seconds));
        }
        assert_eq!(iso_date(410_227_200.0), "2014-01-01T00:00:00Z");
    }

    #[test]
    fn reads_a_binary_plist() {
        // {"HostID": "AB", "N": 300, "D": <01 02>, "L": [true]} written by hand as CFBinaryPList lays it out.
        let mut file = b"bplist00".to_vec();
        let objects: Vec<Vec<u8>> = vec![
            vec![0xD4, 1, 2, 3, 4, 5, 6, 7, 8],
            b"\x56HostID".to_vec(),
            b"\x51N".to_vec(),
            b"\x51D".to_vec(),
            b"\x51L".to_vec(),
            b"\x52AB".to_vec(),
            vec![0x11, 0x01, 0x2C],
            vec![0x42, 1, 2],
            vec![0xA1, 9],
            vec![0x09],
        ];
        let mut offsets = Vec::new();
        for object in &objects {
            offsets.push(file.len() as u8);
            file.extend(object);
        }
        let table = file.len() as u64;
        file.extend(&offsets);
        file.extend([0, 0, 0, 0, 0, 0, 1, 1]);
        file.extend((objects.len() as u64).to_be_bytes());
        file.extend(0u64.to_be_bytes());
        file.extend(table.to_be_bytes());
        let value = parse(&file).unwrap();
        assert_eq!(value.str("HostID"), Some("AB"));
        assert_eq!(value.get("N"), Some(&Value::Int(300)));
        assert_eq!(value.get("D"), Some(&Value::Data(vec![1, 2])));
        assert_eq!(value.get("L"), Some(&Value::Array(vec![Value::Bool(true)])));
        assert_eq!(parse(&file[..40]), None);
    }

    fn binary(objects: &[Vec<u8>], offset_size: u8, count: u64) -> Vec<u8> {
        let mut file = b"bplist00".to_vec();
        let mut offsets = Vec::new();
        for object in objects {
            offsets.push(file.len() as u8);
            file.extend(object);
        }
        let table = file.len() as u64;
        file.extend(&offsets);
        file.extend([0, 0, 0, 0, 0, 0, offset_size, 1]);
        file.extend(count.to_be_bytes());
        file.extend(0u64.to_be_bytes());
        file.extend(table.to_be_bytes());
        file
    }

    #[test]
    fn a_crafted_trailer_or_shared_containers_read_as_nothing() {
        assert_eq!(parse(&binary(&[vec![0x09]], 0, u64::MAX)), None);
        // Arrays 0..=40 each hold the next one twice: 2^40 visits if shared children were followed.
        let mut objects: Vec<Vec<u8>> = (1..=41u8).map(|next| vec![0xA2, next, next]).collect();
        objects.push(vec![0x09]);
        assert_eq!(parse(&binary(&objects, 1, objects.len() as u64)), None);
    }

    #[test]
    fn one_large_object_is_not_copied_per_reference() {
        // An array of `refs` references to one megabyte of data.
        let shared = |refs: u8| {
            let mut array = vec![0xAF, 0x10, refs];
            array.resize(3 + refs as usize, 1);
            let mut data = vec![0x4F, 0x12, 0, 0x10, 0, 0];
            data.resize(6 + (1 << 20), 0);
            parse(&binary(&[array, data], 1, 2))
        };
        assert!(matches!(shared(3), Some(Value::Array(items)) if items.len() == 3));
        assert_eq!(shared(70), None);
    }
}
