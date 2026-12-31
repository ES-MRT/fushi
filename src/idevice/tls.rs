//! The TLS client lockdownd's session needs: TLS 1.2 down to 1.0, RSA key exchange, AES-CBC with HMAC-SHA1, and the
//! host certificate from the pair record as the client certificate (RFC 5246, RFC 2246). An iPhone 4 on iOS 7 offers
//! nothing newer that a small client could share (docs/ios-devices.md). The device's certificate is pinned to
//! the pair record's, so no chain or name check is needed.

use std::io::{self, Read, Write};

use super::crypto::{self, Aes, RsaPrivate};
use super::lockdown::read_whole;

const CHANGE_CIPHER_SPEC: u8 = 20;
const ALERT: u8 = 21;
const HANDSHAKE: u8 = 22;
const APPLICATION_DATA: u8 = 23;

const CLIENT_HELLO: u8 = 1;
const SERVER_HELLO: u8 = 2;
const CERTIFICATE: u8 = 11;
const CERTIFICATE_REQUEST: u8 = 13;
const SERVER_HELLO_DONE: u8 = 14;
const CERTIFICATE_VERIFY: u8 = 15;
const CLIENT_KEY_EXCHANGE: u8 = 16;
const FINISHED: u8 = 20;

const TLS10: u16 = 0x0301;
const TLS12: u16 = 0x0303;
// TLS_RSA_WITH_AES_128_CBC_SHA and TLS_RSA_WITH_AES_256_CBC_SHA, which every SecureTransport since iOS 3 speaks.
const SUITES: [(u16, usize); 2] = [(0x002F, 16), (0x0035, 32)];
const MAC: usize = 20;
const MAX_RECORD: usize = 16_384 + 2048;

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("TLS: {what}"))
}

// One direction's keys and sequence number.
struct Cipher {
    aes: Aes,
    mac_key: Vec<u8>,
    // TLS 1.0 chains each record's IV from the last block before it; 1.1 and later send one per record.
    iv: Option<[u8; 16]>,
    sequence: u64,
}

/// A TLS connection over `S`; reads and writes application data.
pub struct Tls<S> {
    inner: S,
    version: u16,
    write: Option<Cipher>,
    read: Option<Cipher>,
    // Decrypted application data not yet read.
    pending: Vec<u8>,
    // Handshake bytes read but not yet consumed: one record can hold several messages, or part of one.
    handshake: Vec<u8>,
}

impl<S: Read + Write> Tls<S> {
    /// The handshake as the client: `certificate` (DER) and `key` answer the device's certificate request, and
    /// `server` (DER) is the only certificate the device may show.
    pub fn connect(
        inner: S,
        certificate: &[u8],
        key: &RsaPrivate,
        server: &[u8],
    ) -> io::Result<Self> {
        let mut tls = Tls {
            inner,
            version: TLS12,
            write: None,
            read: None,
            pending: Vec::new(),
            handshake: Vec::new(),
        };
        let mut transcript = Vec::new();
        let mut client_random = [0; 32];
        crypto::random(&mut client_random);
        let hello = client_hello(&client_random);
        tls.send_handshake(CLIENT_HELLO, &hello, &mut transcript)?;

        let (kind, body) = tls.next_handshake(&mut transcript)?;
        if kind != SERVER_HELLO || body.len() < 38 {
            return Err(bad("expected ServerHello"));
        }
        let version = u16::from_be_bytes([body[0], body[1]]);
        if !(TLS10..=TLS12).contains(&version) {
            return Err(bad("the device chose an unknown version"));
        }
        tls.version = version;
        let server_random: [u8; 32] = body[2..34].try_into().unwrap();
        let session = body[34] as usize;
        let suite_at = 35 + session;
        let suite = body
            .get(suite_at..suite_at + 2)
            .map(|id| u16::from_be_bytes([id[0], id[1]]))
            .ok_or_else(|| bad("short ServerHello"))?;
        let key_length = SUITES
            .iter()
            .find(|(id, _)| *id == suite)
            .map(|(_, length)| *length)
            .ok_or_else(|| bad("the device chose an unknown cipher suite"))?;

        let mut device_key = None;
        let mut asked_certificate = false;
        loop {
            let (kind, body) = tls.next_handshake(&mut transcript)?;
            match kind {
                CERTIFICATE => {
                    let first = first_certificate(&body).ok_or_else(|| bad("empty Certificate"))?;
                    if first != server {
                        return Err(bad("the device's certificate is not the one paired"));
                    }
                    device_key = crypto::certificate_key(first);
                }
                CERTIFICATE_REQUEST => asked_certificate = true,
                SERVER_HELLO_DONE => break,
                _ => return Err(bad("unexpected handshake message")),
            }
        }
        let device_key = device_key.ok_or_else(|| bad("no device certificate"))?;

        if asked_certificate {
            let mut message = u24(certificate.len() + 3).to_vec();
            message.extend(u24(certificate.len()));
            message.extend(certificate);
            tls.send_handshake(CERTIFICATE, &message, &mut transcript)?;
        }
        let mut premaster = [0u8; 48];
        crypto::random(&mut premaster[2..]);
        premaster[..2].copy_from_slice(&TLS12.to_be_bytes());
        let encrypted = device_key
            .encrypt(&premaster, &mut |buf: &mut [u8]| crypto::random(buf))
            .ok_or_else(|| bad("RSA encryption failed"))?;
        let mut exchange = (encrypted.len() as u16).to_be_bytes().to_vec();
        exchange.extend(encrypted);
        tls.send_handshake(CLIENT_KEY_EXCHANGE, &exchange, &mut transcript)?;

        if asked_certificate {
            let signature = match version {
                TLS12 => key.sign(&crypto::digest_info_sha256(&crypto::sha256(&transcript))),
                _ => key.sign(&md5_sha1(&transcript)),
            }
            .ok_or_else(|| bad("RSA signing failed"))?;
            // TLS 1.2 names the algorithm: rsa_pkcs1_sha256.
            let mut verify = match version {
                TLS12 => vec![4, 1],
                _ => Vec::new(),
            };
            verify.extend((signature.len() as u16).to_be_bytes());
            verify.extend(signature);
            tls.send_handshake(CERTIFICATE_VERIFY, &verify, &mut transcript)?;
        }

        let randoms = [client_random, server_random].concat();
        let master = tls.prf(&premaster, b"master secret", &randoms, 48);
        let iv_length = if version == TLS10 { 16 } else { 0 };
        let block = tls.prf(
            &master,
            b"key expansion",
            &[server_random, client_random].concat(),
            2 * (MAC + key_length + iv_length),
        );
        let (client_mac, rest) = block.split_at(MAC);
        let (server_mac, rest) = rest.split_at(MAC);
        let (client_key, rest) = rest.split_at(key_length);
        let (server_key, rest) = rest.split_at(key_length);
        let cipher = |mac: &[u8], key: &[u8], iv: Option<&[u8]>| Cipher {
            aes: Aes::new(key).expect("16- or 32-byte key"),
            mac_key: mac.to_vec(),
            iv: iv.map(|iv| iv.try_into().unwrap()),
            sequence: 0,
        };
        let (client_iv, server_iv) = match version {
            TLS10 => (Some(&rest[..16]), Some(&rest[16..32])),
            _ => (None, None),
        };

        tls.send_record(CHANGE_CIPHER_SPEC, &[1])?;
        tls.write = Some(cipher(client_mac, client_key, client_iv));
        let mut finished = tls.prf(
            &master,
            b"client finished",
            &tls.transcript_hash(&transcript),
            12,
        );
        let mut message = vec![FINISHED];
        message.extend(u24(12));
        message.append(&mut finished);
        transcript.extend(&message);
        tls.send_record(HANDSHAKE, &message)?;

        let (kind, body) = tls.read_record()?;
        if kind != CHANGE_CIPHER_SPEC || body != [1] {
            return Err(bad("expected ChangeCipherSpec"));
        }
        tls.read = Some(cipher(server_mac, server_key, server_iv));
        let expected = tls.prf(
            &master,
            b"server finished",
            &tls.transcript_hash(&transcript),
            12,
        );
        let (kind, body) = tls.next_handshake(&mut Vec::new())?;
        if kind != FINISHED || body != expected {
            return Err(bad("the device's Finished does not match"));
        }
        Ok(tls)
    }

    fn prf(&self, secret: &[u8], label: &[u8], seed: &[u8], length: usize) -> Vec<u8> {
        match self.version {
            TLS12 => crypto::prf12(secret, label, seed, length),
            _ => crypto::prf10(secret, label, seed, length),
        }
    }

    fn transcript_hash(&self, transcript: &[u8]) -> Vec<u8> {
        match self.version {
            TLS12 => crypto::sha256(transcript).to_vec(),
            _ => md5_sha1(transcript),
        }
    }

    fn send_handshake(
        &mut self,
        kind: u8,
        body: &[u8],
        transcript: &mut Vec<u8>,
    ) -> io::Result<()> {
        let mut message = vec![kind];
        message.extend(u24(body.len()));
        message.extend(body);
        transcript.extend(&message);
        self.send_record(HANDSHAKE, &message)
    }

    // The next whole handshake message, added to `transcript`.
    fn next_handshake(&mut self, transcript: &mut Vec<u8>) -> io::Result<(u8, Vec<u8>)> {
        loop {
            if self.handshake.len() >= 4 {
                let length = be24(&self.handshake[1..4]);
                if self.handshake.len() >= 4 + length {
                    let message: Vec<u8> = self.handshake.drain(..4 + length).collect();
                    transcript.extend(&message);
                    return Ok((message[0], message[4..].to_vec()));
                }
            }
            let (kind, body) = self.read_record()?;
            if kind != HANDSHAKE {
                return Err(bad("expected a handshake record"));
            }
            self.handshake.extend(body);
        }
    }

    fn send_record(&mut self, kind: u8, body: &[u8]) -> io::Result<()> {
        // The first ClientHello says TLS 1.0 on the record so an old device reads it (RFC 5246 Appendix E.1).
        let version = if self.write.is_none() && kind == HANDSHAKE && body[0] == CLIENT_HELLO {
            TLS10
        } else {
            self.version
        };
        let payload = match self.write.as_mut() {
            Some(cipher) => seal(cipher, kind, version, body),
            None => body.to_vec(),
        };
        let mut record = vec![kind];
        record.extend(version.to_be_bytes());
        record.extend((payload.len() as u16).to_be_bytes());
        record.extend(payload);
        self.inner.write_all(&record)?;
        self.inner.flush()
    }

    fn read_record(&mut self) -> io::Result<(u8, Vec<u8>)> {
        let mut header = [0; 5];
        // Between records a silent device answers at its first timeout, so Stop ends a wait for its next message.
        let begun = match self.read.is_some() {
            true => match self.inner.read(&mut header)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                begun => begun,
            },
            false => 0,
        };
        read_whole(&mut self.inner, &mut header[begun..])?;
        let length = u16::from_be_bytes([header[3], header[4]]) as usize;
        if length > MAX_RECORD {
            return Err(bad("record too long"));
        }
        let mut payload = vec![0; length];
        read_whole(&mut self.inner, &mut payload)?;
        let version = u16::from_be_bytes([header[1], header[2]]);
        let body = match self.read.as_mut() {
            Some(cipher) => {
                open(cipher, header[0], version, &payload).ok_or_else(|| bad("bad record MAC"))?
            }
            None => payload,
        };
        if header[0] == ALERT {
            // close_notify (0) ends the stream; any other alert is a failure.
            return match body.get(1) {
                Some(0) => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "TLS closed")),
                code => Err(bad(&format!("alert {code:?}"))),
            };
        }
        Ok((header[0], body))
    }
}

impl<S: Read + Write> Read for Tls<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.pending.is_empty() {
            match self.read_record() {
                Ok((APPLICATION_DATA, body)) => self.pending = body,
                Ok(_) => return Err(bad("unexpected record after the handshake")),
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(0),
                Err(error) => return Err(error),
            }
        }
        let count = buf.len().min(self.pending.len());
        buf[..count].copy_from_slice(&self.pending[..count]);
        self.pending.drain(..count);
        Ok(count)
    }
}

impl<S: Read + Write> Write for Tls<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let count = buf.len().min(16_384);
        self.send_record(APPLICATION_DATA, &buf[..count])?;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn client_hello(random: &[u8; 32]) -> Vec<u8> {
    let mut hello = TLS12.to_be_bytes().to_vec();
    hello.extend(random);
    hello.push(0);
    hello.extend(((SUITES.len() * 2) as u16).to_be_bytes());
    SUITES
        .iter()
        .for_each(|(id, _)| hello.extend(id.to_be_bytes()));
    hello.extend([1, 0]);
    // signature_algorithms: rsa_pkcs1_sha256, rsa_pkcs1_sha1; renegotiation_info, empty (RFC 5746).
    let extensions = [0, 13, 0, 6, 0, 4, 4, 1, 2, 1, 0xFF, 1, 0, 1, 0];
    hello.extend((extensions.len() as u16).to_be_bytes());
    hello.extend(extensions);
    hello
}

fn first_certificate(body: &[u8]) -> Option<&[u8]> {
    let length = be24(body.get(3..6)?);
    body.get(6..6 + length)
}

fn md5_sha1(data: &[u8]) -> Vec<u8> {
    [crypto::md5(data).as_slice(), crypto::sha1(data).as_slice()].concat()
}

fn u24(n: usize) -> [u8; 3] {
    [(n >> 16) as u8, (n >> 8) as u8, n as u8]
}

fn be24(bytes: &[u8]) -> usize {
    (bytes[0] as usize) << 16 | (bytes[1] as usize) << 8 | bytes[2] as usize
}

fn mac(cipher: &Cipher, kind: u8, version: u16, body: &[u8]) -> [u8; MAC] {
    let mut input = cipher.sequence.to_be_bytes().to_vec();
    input.push(kind);
    input.extend(version.to_be_bytes());
    input.extend((body.len() as u16).to_be_bytes());
    input.extend(body);
    crypto::hmac_sha1(&cipher.mac_key, &input)
}

// MAC-then-encrypt with CBC padding (RFC 5246 §6.2.3.2).
fn seal(cipher: &mut Cipher, kind: u8, version: u16, body: &[u8]) -> Vec<u8> {
    let mut plain = body.to_vec();
    plain.extend(mac(cipher, kind, version, body));
    let pad = 15 - plain.len() % 16;
    plain.extend(std::iter::repeat_n(pad as u8, pad + 1));
    cipher.sequence += 1;
    let (iv, mut out) = match cipher.iv {
        Some(iv) => (iv, Vec::new()),
        None => {
            let mut iv = [0; 16];
            crypto::random(&mut iv);
            (iv, iv.to_vec())
        }
    };
    let sealed = crypto::cbc_encrypt(&cipher.aes, &iv, &plain).expect("padded to whole blocks");
    if cipher.iv.is_some() {
        cipher.iv = Some(sealed[sealed.len() - 16..].try_into().unwrap());
    }
    out.extend(sealed);
    out
}

fn open(cipher: &mut Cipher, kind: u8, version: u16, payload: &[u8]) -> Option<Vec<u8>> {
    let (iv, data) = match cipher.iv {
        Some(iv) => (iv, payload),
        None => (payload.get(..16)?.try_into().ok()?, payload.get(16..)?),
    };
    if data.is_empty() || data.len() % 16 != 0 {
        return None;
    }
    let mut plain = crypto::cbc_decrypt(&cipher.aes, &iv, data)?;
    if cipher.iv.is_some() {
        cipher.iv = Some(data[data.len() - 16..].try_into().ok()?);
    }
    let pad = *plain.last()? as usize;
    let body_end = plain.len().checked_sub(pad + 1 + MAC)?;
    if plain[plain.len() - pad - 1..]
        .iter()
        .any(|b| *b as usize != pad)
    {
        return None;
    }
    let tag: [u8; MAC] = plain[body_end..body_end + MAC].try_into().ok()?;
    plain.truncate(body_end);
    let expected = mac(cipher, kind, version, &plain);
    cipher.sequence += 1;
    (tag == expected).then_some(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(version_iv: bool) -> (Cipher, Cipher) {
        let make = || Cipher {
            aes: Aes::new(&[7; 16]).unwrap(),
            mac_key: vec![9; MAC],
            iv: version_iv.then_some([3; 16]),
            sequence: 0,
        };
        (make(), make())
    }

    #[test]
    fn records_seal_and_open_in_both_iv_modes() {
        for chained in [true, false] {
            let (mut sender, mut receiver) = pair(chained);
            for body in [&b""[..], b"hello", &[0xAB; 100]] {
                let sealed = seal(&mut sender, APPLICATION_DATA, TLS12, body);
                assert_eq!(sealed.len() % 16, 0);
                assert_eq!(
                    open(&mut receiver, APPLICATION_DATA, TLS12, &sealed).as_deref(),
                    Some(body)
                );
            }
        }
    }

    #[test]
    fn a_tampered_record_is_refused() {
        let (mut sender, mut receiver) = pair(false);
        let mut sealed = seal(&mut sender, APPLICATION_DATA, TLS12, b"plist");
        let last = sealed.len() - 20;
        sealed[last] ^= 1;
        assert_eq!(open(&mut receiver, APPLICATION_DATA, TLS12, &sealed), None);
    }

    #[test]
    fn a_silent_device_answers_at_the_first_timeout_between_records_and_is_waited_for_inside_one() {
        // Each read gives one byte of a record, or a timeout before it.
        struct Slow(std::collections::VecDeque<Option<u8>>, usize);
        impl Read for Slow {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.1 += 1;
                buf[0] = (self.0.pop_front().flatten()).ok_or(io::ErrorKind::WouldBlock)?;
                Ok(1)
            }
        }
        impl Write for Slow {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (mut sender, receiver) = pair(false);
        let sealed = seal(&mut sender, APPLICATION_DATA, TLS12, b"plist");
        let mut bytes = std::collections::VecDeque::from([None]);
        bytes.extend([APPLICATION_DATA, 3, 3, 0, sealed.len() as u8].map(Some));
        bytes.extend([None, None]);
        bytes.extend(sealed.into_iter().map(Some));
        let mut tls = Tls {
            inner: Slow(bytes, 0),
            version: TLS12,
            write: None,
            read: Some(receiver),
            pending: Vec::new(),
            handshake: Vec::new(),
        };
        let mut buffer = [0; 16];
        let silent = tls.read(&mut buffer).unwrap_err();
        assert_eq!((silent.kind(), tls.inner.1), (io::ErrorKind::WouldBlock, 1));
        assert_eq!(tls.read(&mut buffer).unwrap(), 5);
        assert_eq!(&buffer[..5], b"plist");
    }

    #[test]
    fn a_short_server_hello_is_an_error() {
        // A 38-byte ServerHello whose session id claims 2 bytes leaves no room for the suite.
        let mut body = vec![3, 3];
        body.extend([0; 32]);
        body.extend([2, 0, 0, 0]);
        let mut message = vec![SERVER_HELLO];
        message.extend(u24(body.len()));
        message.extend(body);
        let mut record = vec![HANDSHAKE, 3, 3];
        record.extend((message.len() as u16).to_be_bytes());
        record.extend(message);
        let device = (io::Cursor::new(record), Vec::new());
        let key = RsaPrivate {
            n: Vec::new(),
            p: Vec::new(),
            q: Vec::new(),
            dp: Vec::new(),
            dq: Vec::new(),
            qinv: Vec::new(),
        };
        assert!(Tls::connect(Pipe(device), &[], &key, &[]).is_err());
    }

    // A device that answers from `.0` and takes what is sent into `.1`.
    struct Pipe((io::Cursor<Vec<u8>>, Vec<u8>));

    impl Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.0.read(buf)
        }
    }

    impl Write for Pipe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.1.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_hello_offers_the_cbc_suites_and_no_session() {
        let hello = client_hello(&[0; 32]);
        assert_eq!(&hello[..2], &[3, 3]);
        assert_eq!(hello[34], 0);
        assert_eq!(&hello[35..41], &[0, 4, 0, 0x2F, 0, 0x35]);
    }
}
