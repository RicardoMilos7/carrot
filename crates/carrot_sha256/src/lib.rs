//! SHA-256 (FIPS 180-4), for the checksums `carrot.lock` records and the release checksums the toolchain manager
//! verifies. Written out here so neither needs an external crate.

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
    0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
    0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
    0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
    0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
    0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
];

/// An incremental SHA-256 hasher.
pub struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    length: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Sha256::new()
    }
}

impl Sha256 {
    pub fn new() -> Sha256 {
        Sha256 {
            state: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            buffer: [0; 64],
            buffered: 0,
            length: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.length = self.length.wrapping_add(data.len() as u64);
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(data.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&data[..take]);
            self.buffered += take;
            data = &data[take..];
            if self.buffered < 64 {
                return;
            }
            let block = self.buffer;
            self.compress(&[block]);
            self.buffered = 0;
        }
        let (blocks, rest) = data.as_chunks::<64>();
        self.compress(blocks);
        self.buffer[..rest.len()].copy_from_slice(rest);
        self.buffered = rest.len();
    }

    pub fn finish(mut self) -> [u8; 32] {
        let bits = self.length.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buffered != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_be_bytes());
        let mut out = [0u8; 32];
        for (chunk, word) in out.chunks_mut(4).zip(self.state) {
            chunk.copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    /// The digest as lowercase hexadecimal.
    pub fn finish_hex(self) -> String {
        to_hex(&self.finish())
    }

    fn compress(&mut self, blocks: &[[u8; 64]]) {
        #[cfg(target_arch = "x86_64")]
        if x86::available() {
            // SAFETY: the processor has every feature the function is compiled for.
            unsafe { x86::compress(&mut self.state, blocks) };
            return;
        }
        #[cfg(target_arch = "aarch64")]
        if std::arch::is_aarch64_feature_detected!("sha2") {
            // SAFETY: the processor has the feature the function is compiled for.
            unsafe { aarch64::compress(&mut self.state, blocks) };
            return;
        }
        for block in blocks {
            compress_portably(&mut self.state, block);
        }
    }
}

/// The compression function as the standard writes it, for a processor without instructions for it.
fn compress_portably(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (i, chunk) in block.chunks(4).enumerate() {
        w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (state, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *state = state.wrapping_add(value);
    }
}

/// The SHA extensions of x86-64. A build hashes every source and every archive it links, and these are several times
/// faster than the portable code.
#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::K;
    use std::arch::x86_64::*;

    pub fn available() -> bool {
        is_x86_feature_detected!("sha") && is_x86_feature_detected!("ssse3") && is_x86_feature_detected!("sse4.1")
    }

    #[target_feature(enable = "sha,ssse3,sse4.1")]
    pub fn compress(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
        // The instructions keep the state as (a, b, e, f) and (c, d, g, h), the first in the highest lane.
        let [a, b, c, d, e, f, g, h] = state.map(u32::cast_signed);
        let mut abef = _mm_set_epi32(a, b, e, f);
        let mut cdgh = _mm_set_epi32(c, d, g, h);
        let big_endian = _mm_set_epi64x(0x0c0d_0e0f_0809_0a0b, 0x0405_0607_0001_0203);
        for block in blocks {
            let (before_abef, before_cdgh) = (abef, cdgh);
            // The last sixteen words of the message schedule, four to a vector.
            let mut w = [_mm_setzero_si128(); 4];
            for (words, bytes) in w.iter_mut().zip(block.as_chunks::<16>().0) {
                // SAFETY: `bytes` is 16 bytes, and the load needs no alignment.
                *words = _mm_shuffle_epi8(unsafe { _mm_loadu_si128(bytes.as_ptr().cast()) }, big_endian);
            }
            for (round, k) in K.as_chunks::<4>().0.iter().enumerate() {
                if round >= 4 {
                    let sum = _mm_add_epi32(_mm_sha256msg1_epu32(w[0], w[1]), _mm_alignr_epi8::<4>(w[3], w[2]));
                    w = [w[1], w[2], w[3], _mm_sha256msg2_epu32(sum, w[3])];
                }
                let [k0, k1, k2, k3] = k.map(u32::cast_signed);
                let wk = _mm_add_epi32(w[round.min(3)], _mm_set_epi32(k3, k2, k1, k0));
                cdgh = _mm_sha256rnds2_epu32(cdgh, abef, wk);
                abef = _mm_sha256rnds2_epu32(abef, cdgh, _mm_shuffle_epi32::<0x0e>(wk));
            }
            abef = _mm_add_epi32(abef, before_abef);
            cdgh = _mm_add_epi32(cdgh, before_cdgh);
        }
        *state = [
            _mm_extract_epi32::<3>(abef),
            _mm_extract_epi32::<2>(abef),
            _mm_extract_epi32::<3>(cdgh),
            _mm_extract_epi32::<2>(cdgh),
            _mm_extract_epi32::<1>(abef),
            _mm_extract_epi32::<0>(abef),
            _mm_extract_epi32::<1>(cdgh),
            _mm_extract_epi32::<0>(cdgh),
        ]
        .map(i32::cast_unsigned);
    }
}

/// The same with the SHA-2 instructions of AArch64.
#[cfg(target_arch = "aarch64")]
mod aarch64 {
    use super::K;
    use std::arch::aarch64::*;

    #[target_feature(enable = "neon,sha2")]
    pub fn compress(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
        let (halves, _) = state.as_chunks_mut::<4>();
        // SAFETY: each half is four words.
        let (mut abcd, mut efgh) = unsafe { (vld1q_u32(halves[0].as_ptr()), vld1q_u32(halves[1].as_ptr())) };
        for block in blocks {
            let (before_abcd, before_efgh) = (abcd, efgh);
            let mut w = [vdupq_n_u32(0); 4];
            for (words, bytes) in w.iter_mut().zip(block.as_chunks::<16>().0) {
                // SAFETY: `bytes` is 16 bytes.
                *words = vreinterpretq_u32_u8(vrev32q_u8(unsafe { vld1q_u8(bytes.as_ptr()) }));
            }
            for (round, k) in K.as_chunks::<4>().0.iter().enumerate() {
                if round >= 4 {
                    w = [w[1], w[2], w[3], vsha256su1q_u32(vsha256su0q_u32(w[0], w[1]), w[2], w[3])];
                }
                // SAFETY: `k` is four words.
                let wk = vaddq_u32(w[round.min(3)], unsafe { vld1q_u32(k.as_ptr()) });
                let abcd_before = abcd;
                abcd = vsha256hq_u32(abcd, efgh, wk);
                efgh = vsha256h2q_u32(efgh, abcd_before, wk);
            }
            abcd = vaddq_u32(abcd, before_abcd);
            efgh = vaddq_u32(efgh, before_efgh);
        }
        // SAFETY: as for the loads.
        unsafe {
            vst1q_u32(halves[0].as_mut_ptr(), abcd);
            vst1q_u32(halves[1].as_mut_ptr(), efgh);
        }
    }
}

/// `bytes` as lowercase hexadecimal.
pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The hexadecimal SHA-256 of `data`.
pub fn hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finish_hex()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_answers() {
        assert_eq!(hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(hex(&vec![b'a'; 1_000_000]), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }

    /// `known_answers` covers the code this processor uses; this says the other one gives the same.
    #[test]
    fn the_portable_code_and_the_instructions_agree() {
        let blocks: Vec<[u8; 64]> =
            (0..9u32).map(|i| std::array::from_fn(|j| ((i * 131 + j as u32 * 29 + 7) % 256) as u8)).collect();
        for count in 0..=blocks.len() {
            let mut hasher = Sha256::new();
            hasher.compress(&blocks[..count]);
            let mut state = Sha256::new().state;
            blocks[..count].iter().for_each(|block| compress_portably(&mut state, block));
            assert_eq!(hasher.state, state, "{count} blocks");
        }
    }

    #[test]
    fn incremental_updates_match_one_update() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 % 251) as u8).collect();
        for split in [0, 1, 55, 56, 63, 64, 65, 500, 1000] {
            let mut hasher = Sha256::new();
            hasher.update(&data[..split]);
            hasher.update(&data[split..]);
            assert_eq!(hasher.finish_hex(), hex(&data), "split at {split}");
        }
    }
}
