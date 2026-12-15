//! lockdownd on port 62078: values about the device, and the session that starts a service
//! (research/iphone/NOTES.md §2). Fushi only reads values and starts the services in `ALLOWED`: it never pairs,
//! activates or sets a value.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

use super::crypto;
use super::plist::{self, Value};
use super::tls::Tls;
use super::usbmux;

const PORT: u16 = 62078;
const LABEL: &str = "fushi";
const MAX_MESSAGE: usize = 1 << 22;
/// The only services Fushi starts: the media files (AFC) and an app's shared files (house_arrest).
pub const ALLOWED: [&str; 2] = ["com.apple.afc", "com.apple.mobile.house_arrest"];

/// lockdownd's refusal, by its error string (`PasswordProtected`, `InvalidHostID`…).
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(formatter, "lockdownd: {}", self.0)
    }
}

impl std::error::Error for Refused {}

/// The refusal inside `error`, if lockdownd refused.
pub fn refusal(error: &io::Error) -> Option<&str> {
    error
        .get_ref()?
        .downcast_ref::<Refused>()
        .map(|refused| refused.0.as_str())
}

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

/// A connection to lockdownd, plain until a session turns TLS on.
pub struct Lockdown {
    stream: Box<dyn Stream>,
}

/// One message: a 4-byte big-endian length, then an XML plist.
pub fn frame(message: &Value) -> Vec<u8> {
    let body = plist::to_xml(message);
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend(body);
    out
}

/// A request as lockdownd wants it: `Label`, `Request`, then the fields.
pub fn request(kind: &str, fields: Vec<(String, Value)>) -> Value {
    let mut pairs = vec![
        ("Label".to_owned(), Value::from(LABEL)),
        ("Request".to_owned(), Value::from(kind)),
    ];
    pairs.extend(fields);
    Value::Dict(pairs)
}

/// The reply, or its `Error` as a `Refused`.
pub fn checked(reply: Value) -> io::Result<Value> {
    match reply.str("Error") {
        Some(code) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            Refused(code.to_owned()),
        )),
        None => Ok(reply),
    }
}

impl Lockdown {
    /// lockdownd on `device`, checked to be lockdownd.
    pub fn connect(device: i64) -> io::Result<Self> {
        let stream = usbmux::connect(device, PORT)?;
        let mut lockdown = Lockdown {
            stream: Box::new(stream),
        };
        let reply = lockdown.request("QueryType", Vec::new())?;
        match reply.str("Type") {
            Some("com.apple.mobile.lockdown") => Ok(lockdown),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "not lockdownd")),
        }
    }

    /// Sends one request and reads its reply.
    pub fn request(&mut self, kind: &str, fields: Vec<(String, Value)>) -> io::Result<Value> {
        self.stream.write_all(&frame(&request(kind, fields)))?;
        let mut length = [0; 4];
        self.stream.read_exact(&mut length)?;
        let length = u32::from_be_bytes(length) as usize;
        if length > MAX_MESSAGE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "lockdownd reply too long",
            ));
        }
        let mut body = vec![0; length];
        self.stream.read_exact(&mut body)?;
        checked(
            plist::parse(&body)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unreadable reply"))?,
        )
    }

    /// GetValue: one key of a domain, a whole domain with no key, or the main domain with neither.
    pub fn value(&mut self, domain: Option<&str>, key: Option<&str>) -> io::Result<Value> {
        let mut fields = Vec::new();
        if let Some(domain) = domain {
            fields.push(("Domain".to_owned(), Value::from(domain)));
        }
        if let Some(key) = key {
            fields.push(("Key".to_owned(), Value::from(key)));
        }
        let reply = self.request("GetValue", fields)?;
        reply
            .get("Value")
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "GetValue without Value"))
    }

    /// StartSession with the host's pair record, turning TLS on when the device asks.
    pub fn start_session(self, pair: &Value, buid: &str) -> io::Result<Self> {
        let mut plain = self;
        let host_id = pair.str("HostID").ok_or_else(|| missing("HostID"))?;
        let reply = plain.request(
            "StartSession",
            vec![
                ("HostID".to_owned(), Value::from(host_id)),
                ("SystemBUID".to_owned(), Value::from(buid)),
            ],
        )?;
        if reply.bool("EnableSessionSSL") != Some(true) {
            return Ok(plain);
        }
        let pem = |key: &str| {
            pair.data(key)
                .and_then(crypto::pem)
                .ok_or_else(|| missing(key))
        };
        let certificate = pem("HostCertificate")?;
        let key = crypto::private_key(&pem("HostPrivateKey")?)
            .ok_or_else(|| missing("HostPrivateKey"))?;
        let device = pem("DeviceCertificate")?;
        let tls = Tls::connect(plain.stream, &certificate, &key, &device)?;
        Ok(Lockdown {
            stream: Box::new(tls),
        })
    }

    /// StartService for one of `ALLOWED`: the device port it listens on and whether that port speaks TLS.
    pub fn start_service(
        &mut self,
        service: &str,
        escrow: Option<&[u8]>,
    ) -> io::Result<(u16, bool)> {
        if !ALLOWED.contains(&service) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Fushi does not start this service",
            ));
        }
        let mut fields = vec![("Service".to_owned(), Value::from(service))];
        if let Some(bag) = escrow {
            fields.push(("EscrowBag".to_owned(), Value::Data(bag.to_vec())));
        }
        let reply = self.request("StartService", fields)?;
        let port = reply.int("Port").ok_or_else(|| missing("Port"))?;
        Ok((port as u16, reply.bool("EnableServiceSSL") == Some(true)))
    }
}

fn missing(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("missing {what}"))
}

/// The stream type a service connection is, plain or over TLS.
pub type ServiceStream = Box<dyn ReadWrite>;

/// Read + Write + Send, boxable.
pub trait ReadWrite: Read + Write + Send {}
impl<T: Read + Write + Send> ReadWrite for T {}

/// A connection to `service` on `device`: a session started and dropped on its own lockdownd connection, then the
/// service's port, over TLS when the device wants it there too.
pub fn service(device: i64, udid: &str, service: &str) -> io::Result<ServiceStream> {
    let pair = usbmux::pair_record(udid)?;
    let buid = usbmux::buid()?;
    let mut session = Lockdown::connect(device)?.start_session(&pair, &buid)?;
    let (port, tls) = session.start_service(service, None)?;
    drop(session);
    let stream: UnixStream = usbmux::connect(device, port)?;
    if !tls {
        return Ok(Box::new(stream));
    }
    let pem = |key: &str| {
        pair.data(key)
            .and_then(crypto::pem)
            .ok_or_else(|| missing(key))
    };
    let key =
        crypto::private_key(&pem("HostPrivateKey")?).ok_or_else(|| missing("HostPrivateKey"))?;
    Ok(Box::new(Tls::connect(
        stream,
        &pem("HostCertificate")?,
        &key,
        &pem("DeviceCertificate")?,
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_framed_with_its_label_first() {
        let bytes = frame(&request(
            "GetValue",
            vec![("Key".to_owned(), Value::from("ProductVersion"))],
        ));
        let length = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert_eq!(length, bytes.len() - 4);
        let Value::Dict(pairs) = plist::parse(&bytes[4..]).unwrap() else {
            panic!()
        };
        let keys: Vec<&str> = pairs.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["Label", "Request", "Key"]);
    }

    #[test]
    fn an_error_reply_becomes_a_refusal() {
        let reply = Value::dict([
            ("Request", "StartSession".into()),
            ("Error", "PasswordProtected".into()),
        ]);
        let error = checked(reply).unwrap_err();
        assert_eq!(refusal(&error), Some("PasswordProtected"));
        assert!(checked(Value::dict([("Value", "7.1.2".into())])).is_ok());
    }
}
