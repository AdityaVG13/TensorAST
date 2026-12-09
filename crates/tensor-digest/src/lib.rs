//! Dependency-free SHA-256 shared by source identity, language files and root stores.

#![forbid(unsafe_code)]

#[allow(clippy::unreadable_literal)]
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

#[allow(clippy::unreadable_literal)]
const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// Streaming, allocation-free SHA-256 state.
#[derive(Clone, Debug)]
pub struct Hasher {
    state: [u32; 8],
    block: [u8; 64],
    used: usize,
    total: u64,
}

impl Default for Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Hasher {
    /// Fresh SHA-256 state.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: H0,
            block: [0; 64],
            used: 0,
            total: 0,
        }
    }

    /// Feed `data` into the digest state without heap allocation.
    pub fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.used > 0 {
            let need = 64 - self.used;
            if data.len() < need {
                self.block[self.used..self.used + data.len()].copy_from_slice(data);
                self.used += data.len();
                return;
            }
            self.block[self.used..].copy_from_slice(&data[..need]);
            compress(&mut self.state, &self.block);
            self.used = 0;
            data = &data[need..];
        }
        let full = data.len() / 64;
        for chunk in data[..full * 64].as_chunks::<64>().0 {
            compress(&mut self.state, chunk);
        }
        let rem = &data[full * 64..];
        if !rem.is_empty() {
            self.block[..rem.len()].copy_from_slice(rem);
            self.used = rem.len();
        }
    }

    /// Finalize FIPS 180-4 padding and return the 32-byte digest.
    #[must_use]
    pub fn finish(mut self) -> [u8; 32] {
        let bit_len = self.total.wrapping_mul(8);
        let mut tail = [0u8; 128];
        tail[..self.used].copy_from_slice(&self.block[..self.used]);
        tail[self.used] = 0x80;
        let tail_len = if self.used + 9 <= 64 { 64 } else { 128 };
        tail[tail_len - 8..tail_len].copy_from_slice(&bit_len.to_be_bytes());
        for chunk in tail[..tail_len].as_chunks::<64>().0 {
            compress(&mut self.state, chunk);
        }
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

/// Compute the SHA-256 digest of `data`.
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Hasher::new();
    hasher.update(data);
    hasher.finish()
}

/// Lowercase hexadecimal spelling of `bytes`.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for &byte in bytes {
        out.push(hex_nibble(byte >> 4));
        out.push(hex_nibble(byte & 0x0f));
    }
    out
}

fn hex_nibble(nibble: u8) -> char {
    if nibble < 10 {
        char::from(b'0' + nibble)
    } else {
        char::from(b'a' + (nibble - 10))
    }
}

#[inline]
#[allow(clippy::many_single_char_names)]
fn compress(h: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 16];
    for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
        w[i] = u32::from_be_bytes(*word);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;

    macro_rules! rounds8 {
        ($w:expr, $k:expr, $i0:expr, $a:expr, $b:expr, $c:expr, $d:expr,
         $e:expr, $f:expr, $g:expr, $hh:expr) => {{
            let mut r = 0usize;
            while r < 8 {
                let i = $i0 + r;
                if i >= 16 {
                    let i16 = i & 15;
                    let w15 = $w[(i16 + 1) & 15];
                    let w2 = $w[(i16 + 14) & 15];
                    let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
                    let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
                    $w[i16] = $w[i16]
                        .wrapping_add(s0)
                        .wrapping_add($w[(i16 + 9) & 15])
                        .wrapping_add(s1);
                }
                let wi = $w[i & 15];
                let s1 = $e.rotate_right(6) ^ $e.rotate_right(11) ^ $e.rotate_right(25);
                let ch = ($e & $f) ^ ((!$e) & $g);
                let t1 = $hh
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add($k[i])
                    .wrapping_add(wi);
                let s0 = $a.rotate_right(2) ^ $a.rotate_right(13) ^ $a.rotate_right(22);
                let maj = ($a & $b) ^ ($a & $c) ^ ($b & $c);
                let t2 = s0.wrapping_add(maj);
                $hh = $g;
                $g = $f;
                $f = $e;
                $e = $d.wrapping_add(t1);
                $d = $c;
                $c = $b;
                $b = $a;
                $a = t1.wrapping_add(t2);
                r += 1;
            }
        }};
    }

    rounds8!(w, K, 0, a, b, c, d, e, f, g, hh);
    rounds8!(w, K, 8, a, b, c, d, e, f, g, hh);
    rounds8!(w, K, 16, a, b, c, d, e, f, g, hh);
    rounds8!(w, K, 24, a, b, c, d, e, f, g, hh);
    rounds8!(w, K, 32, a, b, c, d, e, f, g, hh);
    rounds8!(w, K, 40, a, b, c, d, e, f, g, hh);
    rounds8!(w, K, 48, a, b, c, d, e, f, g, hh);
    rounds8!(w, K, 56, a, b, c, d, e, f, g, hh);

    h[0] = h[0].wrapping_add(a);
    h[1] = h[1].wrapping_add(b);
    h[2] = h[2].wrapping_add(c);
    h[3] = h[3].wrapping_add(d);
    h[4] = h[4].wrapping_add(e);
    h[5] = h[5].wrapping_add(f);
    h[6] = h[6].wrapping_add(g);
    h[7] = h[7].wrapping_add(hh);
}
