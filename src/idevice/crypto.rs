//! Minimal crypto for the lockdownd TLS client: hashes, HMAC, TLS PRFs, AES-CBC, RSA, DER/PEM.
//! Not constant-time: the peer is a local USB device, so timing side channels are out of scope.

use std::io::Read;

// ---------- hashes ----------

/// Merkle-Damgard padding with a 64-bit bit length (big-endian for SHA, little-endian for MD5).
fn md_blocks(data: &[u8], little_endian: bool, mut compress: impl FnMut(&[u8; 64])) {
    let bits = (data.len() as u64).wrapping_mul(8);
    let mut tail = data[data.len() / 64 * 64..].to_vec();
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    tail.extend(if little_endian {
        bits.to_le_bytes()
    } else {
        bits.to_be_bytes()
    });
    data.as_chunks::<64>()
        .0
        .iter()
        .chain(tail.as_chunks::<64>().0)
        .for_each(&mut compress);
}

/// SHA-1 (FIPS 180-4).
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    md_blocks(data, false, |block| {
        let mut w = [0u32; 80];
        for (i, c) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*c);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i / 20 {
                0 => ((b & c) | (!b & d), 0x5A827999),
                1 => (b ^ c ^ d, 0x6ED9EBA1),
                2 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    });
    let mut out = [0u8; 20];
    for (o, x) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *o = x.to_be_bytes();
    }
    out
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// SHA-256 (FIPS 180-4).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    md_blocks(data, false, |block| {
        let mut w = [0u32; 64];
        for (i, c) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*c);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for (&k, &wi) in SHA256_K.iter().zip(&w) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            (hh, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    });
    let mut out = [0u8; 32];
    for (o, x) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *o = x.to_be_bytes();
    }
    out
}

/// MD5 (RFC 1321).
pub fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 16] = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];
    let k: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32)
        .collect();
    let mut h: [u32; 4] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
    md_blocks(data, true, |block| {
        let m: Vec<u32> = block
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| u32::from_le_bytes(c))
            .collect();
        let [mut a, mut b, mut c, mut d] = h;
        for (i, &ki) in k.iter().enumerate() {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let s = S[i / 16 * 4 + i % 4];
            let t = a
                .wrapping_add(f)
                .wrapping_add(ki)
                .wrapping_add(m[g])
                .rotate_left(s);
            (a, d, c, b) = (d, c, b, b.wrapping_add(t));
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d]) {
            *x = x.wrapping_add(y);
        }
    });
    let mut out = [0u8; 16];
    for (o, x) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *o = x.to_le_bytes();
    }
    out
}

// ---------- HMAC and PRF ----------

/// HMAC (RFC 2104) over a 64-byte-block hash.
fn hmac<const N: usize>(hash: fn(&[u8]) -> [u8; N], key: &[u8], data: &[u8]) -> [u8; N] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..N].copy_from_slice(&hash(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(data);
    let mut outer: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&hash(&inner));
    hash(&outer)
}

/// HMAC-SHA1.
pub fn hmac_sha1(key: &[u8], data: &[u8]) -> [u8; 20] {
    hmac(sha1, key, data)
}

/// HMAC-SHA256.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    hmac(sha256, key, data)
}

/// HMAC-MD5.
pub fn hmac_md5(key: &[u8], data: &[u8]) -> [u8; 16] {
    hmac(md5, key, data)
}

/// P_hash (RFC 5246 §5) over `seed` (label already prepended).
fn p_hash<const N: usize>(
    mac: fn(&[u8], &[u8]) -> [u8; N],
    secret: &[u8],
    seed: &[u8],
    len: usize,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + N);
    let mut a = mac(secret, seed).to_vec();
    while out.len() < len {
        out.extend_from_slice(&mac(secret, &[&a[..], seed].concat()));
        a = mac(secret, &a).to_vec();
    }
    out.truncate(len);
    out
}

/// TLS 1.2 PRF (RFC 5246 §5, P_SHA256).
pub fn prf12(secret: &[u8], label: &[u8], seed: &[u8], len: usize) -> Vec<u8> {
    p_hash(hmac_sha256, secret, &[label, seed].concat(), len)
}

/// TLS 1.0/1.1 PRF (RFC 2246 §5: P_MD5 xor P_SHA1 over the two secret halves, odd length shares the middle byte).
pub fn prf10(secret: &[u8], label: &[u8], seed: &[u8], len: usize) -> Vec<u8> {
    let half = secret.len().div_ceil(2);
    let seed = [label, seed].concat();
    let a = p_hash(hmac_md5, &secret[..half], &seed, len);
    let b = p_hash(hmac_sha1, &secret[secret.len() - half..], &seed, len);
    a.iter().zip(&b).map(|(x, y)| x ^ y).collect()
}

// ---------- AES ----------

fn xtime(a: u8) -> u8 {
    (a << 1) ^ if a & 0x80 != 0 { 0x1b } else { 0 }
}

fn gmul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0;
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        a = xtime(a);
        b >>= 1;
    }
    r
}

/// An expanded AES-128/256 key (byte-oriented, tables built at construction).
pub struct Aes {
    round_keys: Vec<[u8; 16]>,
    sbox: [u8; 256],
    inv_sbox: [u8; 256],
}

impl Aes {
    /// 16- or 32-byte key (AES-128/256); None otherwise.
    pub fn new(key: &[u8]) -> Option<Aes> {
        let nk = match key.len() {
            16 => 4,
            32 => 8,
            _ => return None,
        };
        // S-box from the multiplicative inverse (p walks powers of 3, q its inverse) plus the affine map.
        let mut sbox = [0x63u8; 256];
        let (mut p, mut q) = (1u8, 1u8);
        loop {
            p ^= xtime(p);
            q ^= q << 1;
            q ^= q << 2;
            q ^= q << 4;
            if q & 0x80 != 0 {
                q ^= 0x09;
            }
            sbox[p as usize] = q
                ^ q.rotate_left(1)
                ^ q.rotate_left(2)
                ^ q.rotate_left(3)
                ^ q.rotate_left(4)
                ^ 0x63;
            if p == 1 {
                break;
            }
        }
        let mut inv_sbox = [0u8; 256];
        for (i, &s) in sbox.iter().enumerate() {
            inv_sbox[s as usize] = i as u8;
        }
        let total = 4 * (nk + 7);
        let mut w: Vec<[u8; 4]> = key.as_chunks::<4>().0.to_vec();
        let mut rcon = 1u8;
        for i in nk..total {
            let mut t = w[i - 1];
            if i % nk == 0 {
                t = [
                    sbox[t[1] as usize] ^ rcon,
                    sbox[t[2] as usize],
                    sbox[t[3] as usize],
                    sbox[t[0] as usize],
                ];
                rcon = xtime(rcon);
            } else if nk > 6 && i % nk == 4 {
                t = t.map(|b| sbox[b as usize]);
            }
            let prev = w[i - nk];
            w.push([
                prev[0] ^ t[0],
                prev[1] ^ t[1],
                prev[2] ^ t[2],
                prev[3] ^ t[3],
            ]);
        }
        let round_keys = w
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| c.as_flattened().try_into().unwrap())
            .collect();
        Some(Aes {
            round_keys,
            sbox,
            inv_sbox,
        })
    }

    fn add_key(block: &mut [u8; 16], key: &[u8; 16]) {
        block.iter_mut().zip(key).for_each(|(b, k)| *b ^= k);
    }

    /// Encrypts one block in place.
    pub fn encrypt_block(&self, block: &mut [u8; 16]) {
        let last = self.round_keys.len() - 1;
        Self::add_key(block, &self.round_keys[0]);
        for (round, key) in self.round_keys.iter().enumerate().skip(1) {
            // SubBytes + ShiftRows: state is column-major, byte r + 4c.
            let s = *block;
            for (i, b) in block.iter_mut().enumerate() {
                let (r, c) = (i % 4, i / 4);
                *b = self.sbox[s[r + 4 * ((c + r) % 4)] as usize];
            }
            if round != last {
                for col in block.as_chunks_mut::<4>().0 {
                    let [a0, a1, a2, a3] = [col[0], col[1], col[2], col[3]];
                    let all = a0 ^ a1 ^ a2 ^ a3;
                    col[0] ^= all ^ xtime(a0 ^ a1);
                    col[1] ^= all ^ xtime(a1 ^ a2);
                    col[2] ^= all ^ xtime(a2 ^ a3);
                    col[3] ^= all ^ xtime(a3 ^ a0);
                }
            }
            Self::add_key(block, key);
        }
    }

    /// Decrypts one block in place.
    pub fn decrypt_block(&self, block: &mut [u8; 16]) {
        let last = self.round_keys.len() - 1;
        Self::add_key(block, &self.round_keys[last]);
        for round in (0..last).rev() {
            let s = *block;
            for (i, &v) in s.iter().enumerate() {
                let (r, c) = (i % 4, i / 4);
                block[r + 4 * ((c + r) % 4)] = self.inv_sbox[v as usize];
            }
            Self::add_key(block, &self.round_keys[round]);
            if round != 0 {
                for col in block.as_chunks_mut::<4>().0 {
                    let a = [col[0], col[1], col[2], col[3]];
                    for (r, out) in col.iter_mut().enumerate() {
                        *out = gmul(a[r], 14)
                            ^ gmul(a[(r + 1) % 4], 11)
                            ^ gmul(a[(r + 2) % 4], 13)
                            ^ gmul(a[(r + 3) % 4], 9);
                    }
                }
            }
        }
    }
}

/// CBC over whole blocks (data.len() % 16 == 0, else None); no padding.
pub fn cbc_encrypt(aes: &Aes, iv: &[u8; 16], data: &[u8]) -> Option<Vec<u8>> {
    if !data.len().is_multiple_of(16) {
        return None;
    }
    let mut prev = *iv;
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.as_chunks::<16>().0 {
        prev.iter_mut().zip(chunk).for_each(|(p, d)| *p ^= d);
        aes.encrypt_block(&mut prev);
        out.extend_from_slice(&prev);
    }
    Some(out)
}

/// CBC decryption over whole blocks (data.len() % 16 == 0, else None); no padding removal.
pub fn cbc_decrypt(aes: &Aes, iv: &[u8; 16], data: &[u8]) -> Option<Vec<u8>> {
    if !data.len().is_multiple_of(16) {
        return None;
    }
    let mut prev = *iv;
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.as_chunks::<16>().0 {
        let mut block = *chunk;
        aes.decrypt_block(&mut block);
        block.iter_mut().zip(&prev).for_each(|(b, p)| *b ^= p);
        out.extend_from_slice(&block);
        prev = *chunk;
    }
    Some(out)
}

// ---------- big integers: little-endian u64 limbs ----------

fn from_be(bytes: &[u8]) -> Vec<u64> {
    let mut limbs: Vec<u64> = bytes
        .rchunks(8)
        .map(|c| c.iter().fold(0u64, |acc, &b| (acc << 8) | b as u64))
        .collect();
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
    limbs
}

/// Big-endian bytes, left-padded (or truncated from the left) to `len`.
fn to_be(limbs: &[u64], len: usize) -> Vec<u8> {
    let bytes: Vec<u8> = limbs.iter().rev().flat_map(|l| l.to_be_bytes()).collect();
    let mut out = vec![0u8; len.saturating_sub(bytes.len())];
    out.extend_from_slice(&bytes[bytes.len().saturating_sub(len)..]);
    out
}

fn big_cmp(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
    let n = a.len().max(b.len());
    (0..n)
        .rev()
        .map(|i| a.get(i).unwrap_or(&0).cmp(b.get(i).unwrap_or(&0)))
        .find(|o| o.is_ne())
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// a -= b, wrapping; returns the borrow out.
fn sub_assign(a: &mut [u64], b: &[u64]) -> bool {
    let mut borrow = false;
    for (i, x) in a.iter_mut().enumerate() {
        let (d1, b1) = x.overflowing_sub(*b.get(i).unwrap_or(&0));
        let (d2, b2) = d1.overflowing_sub(borrow as u64);
        *x = d2;
        borrow = b1 || b2;
    }
    borrow
}

fn big_add(a: &[u64], b: &[u64]) -> Vec<u64> {
    let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
    let mut carry = 0u128;
    for i in 0..a.len().max(b.len()) {
        let s = *a.get(i).unwrap_or(&0) as u128 + *b.get(i).unwrap_or(&0) as u128 + carry;
        out.push(s as u64);
        carry = s >> 64;
    }
    out.push(carry as u64);
    out
}

fn big_mul(a: &[u64], b: &[u64]) -> Vec<u64> {
    let mut out = vec![0u64; a.len() + b.len()];
    for (i, &x) in a.iter().enumerate() {
        let mut carry = 0u128;
        for (o, &y) in out[i..].iter_mut().zip(b) {
            let s = *o as u128 + x as u128 * y as u128 + carry;
            *o = s as u64;
            carry = s >> 64;
        }
        out[i + b.len()] = carry as u64;
    }
    out
}

/// r = (2r + bit) mod m, given r < m.
fn double_mod(r: &mut [u64], bit: u64, m: &[u64]) {
    let mut carry = bit;
    for x in r.iter_mut() {
        let next = *x >> 63;
        *x = (*x << 1) | carry;
        carry = next;
    }
    if carry != 0 || big_cmp(r, m).is_ge() {
        sub_assign(r, m);
    }
}

/// a mod m by shift-and-subtract; the result has m.len() limbs.
fn big_rem(a: &[u64], m: &[u64]) -> Vec<u64> {
    let mut r = vec![0u64; m.len()];
    for &limb in a.iter().rev() {
        for bit in (0..64).rev() {
            double_mod(&mut r, (limb >> bit) & 1, m);
        }
    }
    r
}

/// Montgomery product a*b/R mod n (CIOS); a, b < n, all n.len() limbs.
fn mont_mul(a: &[u64], b: &[u64], n: &[u64], n0: u64) -> Vec<u64> {
    let k = n.len();
    let mut t = vec![0u64; k + 2];
    for &bi in b {
        let mut c = 0u128;
        for (tj, &aj) in t.iter_mut().zip(a) {
            let s = *tj as u128 + aj as u128 * bi as u128 + c;
            *tj = s as u64;
            c = s >> 64;
        }
        let s = t[k] as u128 + c;
        t[k] = s as u64;
        t[k + 1] = (s >> 64) as u64;
        let m = t[0].wrapping_mul(n0);
        let mut c = (t[0] as u128 + m as u128 * n[0] as u128) >> 64;
        for j in 1..k {
            let s = t[j] as u128 + m as u128 * n[j] as u128 + c;
            t[j - 1] = s as u64;
            c = s >> 64;
        }
        let s = t[k] as u128 + c;
        t[k - 1] = s as u64;
        t[k] = t[k + 1] + (s >> 64) as u64;
        t[k + 1] = 0;
    }
    if t[k] != 0 || big_cmp(&t[..k], n).is_ge() {
        sub_assign(&mut t[..=k], n);
    }
    t.truncate(k);
    t
}

/// base^exp mod n for odd n, 4-bit fixed window; `exp` is big-endian bytes.
fn mod_exp(base: &[u64], exp: &[u8], n: &[u64]) -> Vec<u64> {
    let k = n.len();
    // n0 = -n^-1 mod 2^64 by Newton iteration (each step doubles the correct low bits).
    let mut inv = 1u64;
    for _ in 0..6 {
        inv = inv.wrapping_mul(2u64.wrapping_sub(n[0].wrapping_mul(inv)));
    }
    let n0 = inv.wrapping_neg();
    let mut r = vec![0u64; k];
    r[0] = 1;
    r = big_rem(&r, n);
    for _ in 0..64 * k {
        double_mod(&mut r, 0, n);
    }
    let one = r.clone(); // R mod n
    for _ in 0..64 * k {
        double_mod(&mut r, 0, n);
    }
    let table: Vec<Vec<u64>> = std::iter::successors(Some(one.clone()), |prev| {
        Some(mont_mul(
            prev,
            &mont_mul(&big_rem(base, n), &r, n, n0),
            n,
            n0,
        ))
    })
    .take(16)
    .collect();
    let mut acc = one;
    for nibble in exp.iter().flat_map(|b| [b >> 4, b & 15]) {
        for _ in 0..4 {
            acc = mont_mul(&acc, &acc, n, n0);
        }
        if nibble != 0 {
            acc = mont_mul(&acc, &table[nibble as usize], n, n0);
        }
    }
    let mut unit = vec![0u64; k];
    unit[0] = 1;
    mont_mul(&acc, &unit, n, n0)
}

fn strip(bytes: &[u8]) -> &[u8] {
    &bytes[bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len())..]
}

// ---------- RSA ----------

/// An RSA public key (big-endian, no leading zeros required).
pub struct RsaPublic {
    pub n: Vec<u8>,
    pub e: Vec<u8>,
}

impl RsaPublic {
    /// RSAES-PKCS1-v1_5 (RFC 8017 §7.2.1) with nonzero random padding from `random`.
    pub fn encrypt(&self, message: &[u8], random: &mut dyn FnMut(&mut [u8])) -> Option<Vec<u8>> {
        let k = strip(&self.n).len();
        if message.len() + 11 > k {
            return None;
        }
        let mut ps = vec![0u8; k - 3 - message.len()];
        random(&mut ps);
        for b in ps.iter_mut() {
            while *b == 0 {
                let mut one = [0u8];
                random(&mut one);
                *b = one[0];
            }
        }
        Some(self.raw(&[&[0, 2], &ps[..], &[0], message].concat()))
    }

    /// Raw m^e mod n, output padded to the modulus length (used by tests to verify signatures).
    pub fn raw(&self, input: &[u8]) -> Vec<u8> {
        to_be(
            &mod_exp(&from_be(input), &self.e, &from_be(&self.n)),
            strip(&self.n).len(),
        )
    }
}

/// An RSA private key's modulus and CRT parameters (big-endian); signing needs no more.
pub struct RsaPrivate {
    pub n: Vec<u8>,
    pub p: Vec<u8>,
    pub q: Vec<u8>,
    pub dp: Vec<u8>,
    pub dq: Vec<u8>,
    pub qinv: Vec<u8>,
}

impl RsaPrivate {
    /// RSASSA-PKCS1-v1_5 type-1 padding of `t` then m^d mod n (CRT if you like); `t` is a DigestInfo (TLS 1.2) or the raw 36-byte MD5||SHA1 (TLS 1.0).
    pub fn sign(&self, t: &[u8]) -> Option<Vec<u8>> {
        let k = strip(&self.n).len();
        if t.len() + 11 > k {
            return None;
        }
        self.raw(&[&[0, 1], &vec![0xff; k - 3 - t.len()][..], &[0], t].concat())
    }

    /// Raw c^d mod n via CRT (Garner), padded to the modulus length; None if c >= n.
    pub fn raw(&self, input: &[u8]) -> Option<Vec<u8>> {
        let (n, p, q) = (from_be(&self.n), from_be(&self.p), from_be(&self.q));
        let c = from_be(input);
        if big_cmp(&c, &n).is_ge() {
            return None;
        }
        let m1 = mod_exp(&c, &self.dp, &p);
        let m2 = mod_exp(&c, &self.dq, &q);
        let mut diff = big_add(&m1, &p);
        sub_assign(&mut diff, &big_rem(&m2, &p));
        let h = big_rem(&big_mul(&from_be(&self.qinv), &diff), &p);
        Some(to_be(&big_add(&big_mul(&h, &q), &m2), strip(&self.n).len()))
    }
}

/// DER DigestInfo for SHA-256 (RFC 8017 §9.2 note 1 prefix) followed by the hash.
pub fn digest_info_sha256(hash: &[u8; 32]) -> Vec<u8> {
    let prefix = [
        0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
        0x05, 0x00, 0x04, 0x20,
    ];
    [&prefix[..], hash].concat()
}

/// DER DigestInfo for SHA-1 (RFC 8017 §9.2 note 1 prefix) followed by the hash.
#[cfg(test)]
pub fn digest_info_sha1(hash: &[u8; 20]) -> Vec<u8> {
    let prefix = [
        0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2b, 0x0e, 0x03, 0x02, 0x1a, 0x05, 0x00, 0x04, 0x14,
    ];
    [&prefix[..], hash].concat()
}

// ---------- DER / PEM ----------

/// One TLV: (tag, contents, rest). Definite lengths only.
fn tlv(d: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, d) = d.split_first()?;
    let (&first, mut d) = d.split_first()?;
    let len = if first < 0x80 {
        first as usize
    } else {
        let count = (first & 0x7f) as usize;
        if count == 0 || count > 4 || d.len() < count {
            return None;
        }
        let len = d[..count]
            .iter()
            .fold(0usize, |acc, &b| (acc << 8) | b as usize);
        d = &d[count..];
        len
    };
    (d.len() >= len).then(|| (tag, &d[..len], &d[len..]))
}

/// The contents of a TLV with `tag`, and the rest.
fn expect(d: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (t, contents, rest) = tlv(d)?;
    (t == tag).then_some((contents, rest))
}

/// An INTEGER's magnitude without leading zeros, and the rest.
fn integer(d: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let (contents, rest) = expect(d, 0x02)?;
    Some((strip(contents).to_vec(), rest))
}

/// The DER bytes of the first PEM block in `text` (any label), base64 decoded; None if malformed.
pub fn pem(text: &[u8]) -> Option<Vec<u8>> {
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);
    let begin = find(text, b"-----BEGIN")?;
    let body_start = begin + text[begin..].iter().position(|&b| b == b'\n')? + 1;
    let body = &text[body_start..];
    let body = &body[..find(body, b"-----END")?];
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for &c in body {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

const RSA_ENCRYPTION: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];

/// The RSA key of an X.509 certificate's subjectPublicKeyInfo (DER).
pub fn certificate_key(der: &[u8]) -> Option<RsaPublic> {
    let (cert, _) = expect(der, 0x30)?;
    let (mut tbs, _) = expect(cert, 0x30)?;
    if tbs.first() == Some(&0xa0) {
        tbs = tlv(tbs)?.2;
    }
    for _ in 0..5 {
        tbs = tlv(tbs)?.2; // serial, signature, issuer, validity, subject
    }
    let (spki, _) = expect(tbs, 0x30)?;
    let (alg, rest) = expect(spki, 0x30)?;
    if expect(alg, 0x06)?.0 != RSA_ENCRYPTION {
        return None;
    }
    let (bits, _) = expect(rest, 0x03)?;
    let (key, _) = expect(bits.get(1..)?, 0x30)?;
    let (n, key) = integer(key)?;
    let (e, _) = integer(key)?;
    Some(RsaPublic { n, e })
}

/// An RSA private key from DER: PKCS#1 RSAPrivateKey or PKCS#8 PrivateKeyInfo wrapping one.
pub fn private_key(der: &[u8]) -> Option<RsaPrivate> {
    let (seq, _) = expect(der, 0x30)?;
    let (_version, mut d) = integer(seq)?;
    if d.first() == Some(&0x30) {
        let (alg, rest) = expect(d, 0x30)?;
        if expect(alg, 0x06)?.0 != RSA_ENCRYPTION {
            return None;
        }
        return private_key(expect(rest, 0x04)?.0);
    }
    let mut next = || {
        let (v, rest) = integer(d)?;
        d = rest;
        Some(v)
    };
    Some(RsaPrivate {
        // The public and private exponents are skipped: CRT signs with p, q, dp, dq and qinv.
        n: next().and_then(|n| Some((n, next()?, next()?)))?.0,
        p: next()?,
        q: next()?,
        dp: next()?,
        dq: next()?,
        qinv: next()?,
    })
}

/// Fills `buf` from /dev/urandom (Linux and macOS).
pub fn random(buf: &mut [u8]) {
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(buf))
        .expect("/dev/urandom unreadable");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(s: &str) -> Vec<u8> {
        let s: Vec<u8> = s.bytes().filter(|b| b.is_ascii_hexdigit()).collect();
        s.chunks(2)
            .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
            .collect()
    }

    const ABC56: &[u8] = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";

    #[test]
    fn hashes() {
        assert_eq!(
            sha1(b"").to_vec(),
            h("da39a3ee5e6b4b0d3255bfef95601890afd80709")
        );
        assert_eq!(
            sha1(b"abc").to_vec(),
            h("a9993e364706816aba3e25717850c26c9cd0d89d")
        );
        assert_eq!(
            sha1(ABC56).to_vec(),
            h("84983e441c3bd26ebaae4aa1f95129e5e54670f1")
        );
        assert_eq!(
            sha256(b"").to_vec(),
            h("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert_eq!(
            sha256(b"abc").to_vec(),
            h("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(
            sha256(ABC56).to_vec(),
            h("248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1")
        );
        assert_eq!(md5(b"").to_vec(), h("d41d8cd98f00b204e9800998ecf8427e"));
        assert_eq!(md5(b"abc").to_vec(), h("900150983cd24fb0d6963f7d28e17f72"));
        assert_eq!(md5(ABC56).to_vec(), h("8215ef0796a20bcaaae116d3876c664a"));
    }

    #[test]
    fn hmacs() {
        let k = [0x0b; 20];
        let jefe: (&[u8], &[u8]) = (b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hmac_sha256(&k, b"Hi There").to_vec(),
            h("b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7")
        );
        assert_eq!(
            hmac_sha256(jefe.0, jefe.1).to_vec(),
            h("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843")
        );
        assert_eq!(
            hmac_sha1(&k, b"Hi There").to_vec(),
            h("b617318655057264e28bc0b6fb378c8ef146be00")
        );
        assert_eq!(
            hmac_sha1(jefe.0, jefe.1).to_vec(),
            h("effcdf6ae5eb2fa2d27416d5f184df9c259a7c79")
        );
        assert_eq!(
            hmac_md5(&k[..16], b"Hi There").to_vec(),
            h("9294727a3638bb1c13f48ef8158bfc9d")
        );
        assert_eq!(
            hmac_md5(jefe.0, jefe.1).to_vec(),
            h("750c783e6ab0b503eaa86e310a5db738")
        );
    }

    #[test]
    fn prfs() {
        let out = prf12(
            &h("9bbe436ba940f017b17652849a71db35"),
            b"test label",
            &h("a0ba9f936cda311827a6f796ffd5198c"),
            100,
        );
        let expected = "e3f229ba727be17b8d122620557cd453c2aab21d07c3d495329b52d4e61edb5a6b301791e90d35c9c9a46b4e14baf9af\
            0fa022f7077def17abfd3797c0564bab4fbc91666e9def9b97fce34f796789baa48082d122ee42c5a72e5a5110fff70187347b66";
        assert_eq!(out, h(expected));
        // Reference computed with Python hmac/hashlib: 21-byte secret, halves share byte 11.
        let secret: Vec<u8> = (1..22).collect();
        let out = prf10(&secret, b"key expansion", b"seedbytes", 37);
        assert_eq!(
            out,
            h("f76a45da6c512af596bd30cd7fb542726b59ed34521ec39970dc72d3c26f58232befe7f340")
        );
    }

    #[test]
    fn aes_blocks() {
        let pt: [u8; 16] = h("00112233445566778899aabbccddeeff").try_into().unwrap();
        for (key, ct) in [
            (
                "000102030405060708090a0b0c0d0e0f",
                "69c4e0d86a7b0430d8cdb78070b4c55a",
            ),
            (
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
                "8ea2b7ca516745bfeafc49904b496089",
            ),
        ] {
            let aes = Aes::new(&h(key)).unwrap();
            let mut b = pt;
            aes.encrypt_block(&mut b);
            assert_eq!(b.to_vec(), h(ct));
            aes.decrypt_block(&mut b);
            assert_eq!(b, pt);
        }
        assert!(Aes::new(&[0; 24]).is_none());
    }

    #[test]
    fn cbc() {
        let aes = Aes::new(&h("2b7e151628aed2a6abf7158809cf4f3c")).unwrap();
        let iv: [u8; 16] = h("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let pt = h(
            "6bc1bee22e409f96e93d7e117393172a ae2d8a571e03ac9c9eb76fac45af8e51 \
            30c81c46a35ce411e5fbc1191a0a52ef f69f2445df4f9b17ad2b417be66c3710",
        );
        let ct = h(
            "7649abac8119b246cee98e9b12e9197d 5086cb9b507219ee95db113a917678b2 \
            73bed6b8e3c1743b7116e69e22229516 3ff1caa1681fac09120eca307586e1a7",
        );
        assert_eq!(cbc_encrypt(&aes, &iv, &pt).unwrap(), ct);
        assert_eq!(cbc_decrypt(&aes, &iv, &ct).unwrap(), pt);
        assert!(cbc_encrypt(&aes, &iv, &[0; 15]).is_none());
    }

    // 2048-bit key and self-signed certificate made once with LibreSSL; SIG is
    // `openssl dgst -sha256 -sign key.pem` over "abc".
    const KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQDQNiZXoP9otlur\n\
MViBUgWitQRlbvqDF4V8hPmz4GBh9JnvIUjONnFP+D7L5jy9tyXObI/cfmiuQl0h\n\
2NQ1gU0C51Sl73iOrTaZYDLJn3VzezwPwc/gMDekZy5TOq5+f8XZkmtHVBne3rto\n\
jeCmybxSdJIA/DwBMl5FzYzMawuPnMnZQ+0oXYdVpDgt1WYc+1aTGeAv9n1KJwko\n\
H2cAZVoUP32BfLucYo9f86WoJzNHjVophrLoNu6k9Clzqh86yQ9G2XClPKlPZJJl\n\
ZUr0x7NDYYRhh+c4ERbow5gj9en4XO6hFSVho0cGmb7Nb5f/+oFaZZ0WvVA+25oQ\n\
WZAPRggVAgMBAAECggEBALb7n97LQyvHd/CPwXSFnSZNZ7utOMQU299/DeQjgREV\n\
YmNiIRX5isP5K1cO1Lr2RmePyS7CeUUMVcT1RipvpDq1CxN5zb22RJGulXPUi+gd\n\
mb9PWV1xgrUdaP0ESW4q5Lo9j8J0CvhvTsyoQ5LRIIxmnhn3ktSKa4d1ChRszxA5\n\
57BDiRNKozgZ5KBL4JPIvhW5GAC5RDTvzbX0mphmlqDTPU+Jjh9aEBKCPf+5uGRq\n\
D+kSw5NQ5yiNCsoCnnD5KKjQdWUeUb/OWUazHDyBE8x6qIYP2mCQC6iz/bHb3OLZ\n\
Im8EpR5LtfOsAZ6Vi4QIwkoIaLQQlZIwywEHvctA/oECgYEA+aHrqw1guyhn9fvd\n\
DrH9ndiXtCmUaINAfJd+cj3Az9iFDc1JujxUWj7Fg6+NjKeZKrvUIhN3ncGRzUZy\n\
JONc3bCD3+vag4vuO8NUDhNIEB4bfIqj2WcKRbVqZnX5fYpXHYoLa8og9RhXam4D\n\
25VdlW4qdlorIAQBVK5ZAAlzUu0CgYEA1YXA72KIETNPlMTbqPjF2gSGsqzTGSQL\n\
dt3i0yvaigXHR/SZkKuGzh2PjzbhnqsJe6szdfCfaM/zbAWeWPIH3AafG3btPN3m\n\
MvtDTukVmhbTedpftH4u9hIoE+jKxbjBt6pSy81gM3XQu9XHiZjWUdZi7bea4AQ1\n\
C5xXOQRIHMkCgYBT3BFPZS8ZsHk8KWAZj7GjVR+hZlZ0xaLkOABCYHxlVldcS5p4\n\
9ctghbXUhyUGG0dZE8Avslp8pIpWa1PtEHQiBSpIDvNZPajKatPR5qhOwc56CBkC\n\
75qD0G3t/bPSeKbLRZSQoVZw/7xeBJdHLOZDTL73A1N5bd8Ek41SddpIAQKBgBZM\n\
TYWySHtjXGAw3q+aqy7FYjuuiK0LcpcLPPDIl53qVJFTHeZZw04rEB7ooE8tlWPw\n\
0QL0CfGsJcOWIp8vR1rW5i68ELJWif+w9ap79OGOmK8U+wGiW80ewEiz+tkDHlfL\n\
1bGq1O0K1K2I+bmI2HjbZqFklyvlxJRd004FAHLhAoGBAN5/ukLaSR4bbO9v9faD\n\
2bcLXMWdEc0mie1GXJMdY05AlFqOnPX3w6Oaq/MiAJVPRFJIB7uTnE154HFJhlYB\n\
cRruym5vSEJZJtAt8mXRkWnKjNzfVWCPkO0y++D8IM1knwTUkq1l1j6cOa0gysKv\n\
+Q7ByrW+x6ND4WpJTK6HdaAr\n\
-----END PRIVATE KEY-----";
    const CERT_PEM: &str = "-----BEGIN CERTIFICATE-----\n\
MIIClDCCAXwCCQC/a2nREOyeEDANBgkqhkiG9w0BAQsFADAMMQowCAYDVQQDDAF0\n\
MB4XDTI2MTIxNTA3MTI1NFoXDTM2MTIxMjA3MTI1NFowDDEKMAgGA1UEAwwBdDCC\n\
ASIwDQYJKoZIhvcNAQEBBQADggEPADCCAQoCggEBANA2Jleg/2i2W6sxWIFSBaK1\n\
BGVu+oMXhXyE+bPgYGH0me8hSM42cU/4PsvmPL23Jc5sj9x+aK5CXSHY1DWBTQLn\n\
VKXveI6tNplgMsmfdXN7PA/Bz+AwN6RnLlM6rn5/xdmSa0dUGd7eu2iN4KbJvFJ0\n\
kgD8PAEyXkXNjMxrC4+cydlD7Shdh1WkOC3VZhz7VpMZ4C/2fUonCSgfZwBlWhQ/\n\
fYF8u5xij1/zpagnM0eNWimGsug27qT0KXOqHzrJD0bZcKU8qU9kkmVlSvTHs0Nh\n\
hGGH5zgRFujDmCP16fhc7qEVJWGjRwaZvs1vl//6gVplnRa9UD7bmhBZkA9GCBUC\n\
AwEAATANBgkqhkiG9w0BAQsFAAOCAQEAmuHajPCFZH+QPfSIiKgZsh2E/V8/puSd\n\
S8k25K+kPL5e7xklpZYcSCio7d9jlC5uzvmbLABCKNTGfTofOcqBwREn+DjDdInL\n\
fFBAMNbe8P6JvXa0XTqkZ5uFyWFD6Q+hMb/VhLaJaGZRjQ67XSZJH4XZdaN7GYDc\n\
687kXD7o9Ri+5SMk6tKsSJtunLBgxIrBOrxeKJbbT46R047XOVJOaaEUKwFWQH6Y\n\
5D3ek6oTs2IuwC6y9G4uvPjx0YuBV+U/DWsqgg0RuNm/7Ho5a01it84Rjj4h+Bg4\n\
OJgOOXmHeMWRSZ1pd/+W/Kql6IaEGPD1ftV729WYAJvFf6sztA4IyA==\n\
-----END CERTIFICATE-----";
    const SIG: &str = "9a30f6a29ced7c7e81251e0f308ff4334014847045a134ea9eb32ecd9500e1ccb5ca9b9eb890d62f40f32aeff16542b4\
8f8fa9cfb35fe6e7b5c5333105cf0b6ff3109b0efca752b65e3bdeb119fcfe8c8e72f755a31c8d0609148e8dc8503a96\
379848c47f5fc5f6d47a3924d0dbc28be78a2555a3dbd31df36ffb7212e650864209a990c0d73107a886b81c9a1a4077\
ae33cdce6c14ecc3269726c759b009f0f092b56797e543021f94e4ca0a355bfdea5f20c5ec659758fb44bfbb4e089a0c\
d02445d910d00c7e73917e36f0750116737e76b778d33063eadfa19df1fec5b8b05fd2aae23c1cd8cda271e7ec985094\
acc7836cb9c4c8f1a84e4cccc39a827f";

    #[test]
    fn rsa() {
        let der = pem(KEY_PEM.as_bytes()).unwrap();
        let key = private_key(&der).unwrap();
        // The same key as bare PKCS#1: the OCTET STRING inside the PKCS#8 wrapper.
        let (seq, _) = expect(&der, 0x30).unwrap();
        let pkcs1 = expect(tlv(tlv(seq).unwrap().2).unwrap().2, 0x04).unwrap().0;
        assert_eq!(private_key(pkcs1).unwrap().qinv, key.qinv);
        assert_eq!(key.n.len(), 256);

        let cert = certificate_key(&pem(CERT_PEM.as_bytes()).unwrap()).unwrap();
        assert_eq!(cert.n, key.n);
        assert_eq!(cert.e, vec![1, 0, 1]);

        let t = digest_info_sha256(&sha256(b"abc"));
        let start = std::time::Instant::now();
        let sig = key.sign(&t).unwrap();
        println!("2048-bit sign: {:?}", start.elapsed());
        assert_eq!(sig, h(SIG));
        let block = cert.raw(&sig);
        assert_eq!(&block[..2], &[0, 1]);
        assert!(block[2..256 - t.len() - 1].iter().all(|&b| b == 0xff));
        assert_eq!(&block[256 - t.len() - 1..], &[&[0][..], &t].concat()[..]);

        let ct = cert.encrypt(b"premaster", &mut random).unwrap();
        let em = key.raw(&ct).unwrap();
        assert_eq!(&em[..2], &[0, 2]);
        assert!(!em[2..256 - 10].contains(&0));
        assert_eq!(&em[256 - 10..], b"\0premaster");
        assert!(cert.encrypt(&[0; 246], &mut random).is_none());
        assert_eq!(digest_info_sha1(&sha1(b"")).len(), 35);
    }
}
