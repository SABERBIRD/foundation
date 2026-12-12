//! The two random generators the Python code uses, reproduced bit for bit, so the same seed picks the same
//! random pairs on both sides (checked against Python in `tests/python_parity.rs`).
//!
//! - [`PyRandom`] is Python's `random.Random(seed)` (Mersenne Twister) with `randrange`.
//! - [`NumpyRng`] is numpy's `np.random.default_rng(seed)` (PCG64 seeded through `SeedSequence`) with
//!   `integers(0, n)` as `Generator.choice(array, size)` uses it.

/// Python's `random.Random(seed)` for a non-negative integer seed.
pub struct PyRandom {
    mt: [u32; 624],
    index: usize,
}

impl PyRandom {
    pub fn new(seed: u64) -> Self {
        let mut key = Vec::new();
        let mut rest = seed;
        loop {
            key.push((rest & 0xffff_ffff) as u32);
            rest >>= 32;
            if rest == 0 {
                break;
            }
        }
        let mut rng = PyRandom {
            mt: [0; 624],
            index: 624,
        };
        rng.init_genrand(19_650_218);
        let (mut i, mut j) = (1usize, 0usize);
        let n = 624;
        let mut k = n.max(key.len());
        while k > 0 {
            let prev = rng.mt[i - 1] ^ (rng.mt[i - 1] >> 30);
            rng.mt[i] = (rng.mt[i] ^ prev.wrapping_mul(1_664_525))
                .wrapping_add(key[j])
                .wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= n {
                rng.mt[0] = rng.mt[n - 1];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
            k -= 1;
        }
        k = n - 1;
        while k > 0 {
            let prev = rng.mt[i - 1] ^ (rng.mt[i - 1] >> 30);
            rng.mt[i] = (rng.mt[i] ^ prev.wrapping_mul(1_566_083_941)).wrapping_sub(i as u32);
            i += 1;
            if i >= n {
                rng.mt[0] = rng.mt[n - 1];
                i = 1;
            }
            k -= 1;
        }
        rng.mt[0] = 0x8000_0000;
        rng
    }

    fn init_genrand(&mut self, s: u32) {
        self.mt[0] = s;
        for i in 1..624 {
            self.mt[i] = 1_812_433_253u32
                .wrapping_mul(self.mt[i - 1] ^ (self.mt[i - 1] >> 30))
                .wrapping_add(i as u32);
        }
        self.index = 624;
    }

    fn next_u32(&mut self) -> u32 {
        if self.index >= 624 {
            for k in 0..624 {
                let y = (self.mt[k] & 0x8000_0000) | (self.mt[(k + 1) % 624] & 0x7fff_ffff);
                let mut v = self.mt[(k + 397) % 624] ^ (y >> 1);
                if y & 1 == 1 {
                    v ^= 0x9908_b0df;
                }
                self.mt[k] = v;
            }
            self.index = 0;
        }
        let mut y = self.mt[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    /// `getrandbits(k)` for 1 ≤ k ≤ 64.
    fn getrandbits(&mut self, k: u32) -> u64 {
        if k <= 32 {
            return (self.next_u32() >> (32 - k)) as u64;
        }
        let low = self.next_u32() as u64;
        let high = (self.next_u32() >> (64 - k)) as u64;
        low | (high << 32)
    }

    /// `randrange(n)` for n ≥ 1.
    pub fn randrange(&mut self, n: u64) -> u64 {
        let k = 64 - n.leading_zeros();
        loop {
            let r = self.getrandbits(k);
            if r < n {
                return r;
            }
        }
    }
}

/// numpy's `default_rng(seed)`.
pub struct NumpyRng {
    state: u128,
    inc: u128,
    buffered: Option<u32>,
}

const PCG_MULT: u128 = 0x2360_ED05_1FC6_5DA4_4385_DF64_9FCC_F645;

impl NumpyRng {
    pub fn new(seed: u64) -> Self {
        let words = seed_sequence(seed, 8);
        let word = |k: usize| (words[2 * k] as u64) | ((words[2 * k + 1] as u64) << 32);
        let initstate = ((word(0) as u128) << 64) | word(1) as u128;
        let initseq = ((word(2) as u128) << 64) | word(3) as u128;
        let mut rng = NumpyRng {
            state: 0,
            inc: (initseq << 1) | 1,
            buffered: None,
        };
        rng.step();
        rng.state = rng.state.wrapping_add(initstate);
        rng.step();
        rng
    }

    fn step(&mut self) {
        self.state = self.state.wrapping_mul(PCG_MULT).wrapping_add(self.inc);
    }

    fn next_u64(&mut self) -> u64 {
        self.step();
        let s = self.state;
        let value = ((s >> 64) as u64) ^ (s as u64);
        value.rotate_right((s >> 122) as u32)
    }

    fn next_u32(&mut self) -> u32 {
        if let Some(v) = self.buffered.take() {
            return v;
        }
        let next = self.next_u64();
        self.buffered = Some((next >> 32) as u32);
        next as u32
    }

    /// `integers(0, n)` for 1 ≤ n ≤ 2³², by Lemire's method as numpy does it.
    pub fn below(&mut self, n: u64) -> u64 {
        let rng = n - 1;
        if rng == 0 {
            return 0;
        }
        assert!(rng <= 0xffff_ffff, "only 32-bit ranges are supported");
        if rng == 0xffff_ffff {
            return self.next_u32() as u64;
        }
        let excl = rng + 1;
        let mut m = self.next_u32() as u64 * excl;
        let mut leftover = m & 0xffff_ffff;
        if leftover < excl {
            let threshold = (0xffff_ffffu64 - rng) % excl;
            while leftover < threshold {
                m = self.next_u32() as u64 * excl;
                leftover = m & 0xffff_ffff;
            }
        }
        m >> 32
    }

    /// `choice(pool, size)` with replacement: `size` items of `pool`.
    pub fn choice<T: Copy>(&mut self, pool: &[T], size: usize) -> Vec<T> {
        (0..size)
            .map(|_| pool[self.below(pool.len() as u64) as usize])
            .collect()
    }
}

/// numpy's `SeedSequence(seed).generate_state(n_words, uint32)`.
fn seed_sequence(seed: u64, n_words: usize) -> Vec<u32> {
    const INIT_A: u32 = 0x43b0_d7e5;
    const MULT_A: u32 = 0x931e_8875;
    const INIT_B: u32 = 0x8b51_f9dd;
    const MULT_B: u32 = 0x58f3_8ded;
    const MIX_L: u32 = 0xca01_f9dd;
    const MIX_R: u32 = 0x4973_f715;
    let mut entropy = vec![(seed & 0xffff_ffff) as u32];
    if seed >> 32 != 0 {
        entropy.push((seed >> 32) as u32);
    }
    let mut hash_const = INIT_A;
    let mut hashmix = |value: u32| {
        let mut v = value ^ hash_const;
        hash_const = hash_const.wrapping_mul(MULT_A);
        v = v.wrapping_mul(hash_const);
        v ^ (v >> 16)
    };
    let mix = |x: u32, y: u32| {
        let r = MIX_L.wrapping_mul(x).wrapping_sub(MIX_R.wrapping_mul(y));
        r ^ (r >> 16)
    };
    let mut pool = [0u32; 4];
    for (i, slot) in pool.iter_mut().enumerate() {
        *slot = hashmix(entropy.get(i).copied().unwrap_or(0));
    }
    for src in 0..4 {
        for dst in 0..4 {
            if src != dst {
                let h = hashmix(pool[src]);
                pool[dst] = mix(pool[dst], h);
            }
        }
    }
    for &extra in entropy.iter().skip(4) {
        for slot in pool.iter_mut() {
            let h = hashmix(extra);
            *slot = mix(*slot, h);
        }
    }
    let mut hash_b = INIT_B;
    (0..n_words)
        .map(|i| {
            let mut v = pool[i % 4] ^ hash_b;
            hash_b = hash_b.wrapping_mul(MULT_B);
            v = v.wrapping_mul(hash_b);
            v ^ (v >> 16)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_random_matches_known_values() {
        // python3 -c "import random; r=random.Random(1); print([r.randrange(1000) for _ in range(5)])"
        let mut r = PyRandom::new(1);
        let got: Vec<u64> = (0..5).map(|_| r.randrange(1000)).collect();
        assert_eq!(got, vec![137, 582, 867, 821, 782]);
        let mut r = PyRandom::new(5);
        let got: Vec<u64> = (0..4).map(|_| r.randrange(70000)).collect();
        assert_eq!(got, vec![33481, 46993, 69473, 3801]);
    }

    #[test]
    fn numpy_rng_matches_known_values() {
        // python3 -c "import numpy as np; print(np.random.default_rng(7).integers(0, 1000, 5))"
        let mut r = NumpyRng::new(7);
        let got: Vec<u64> = (0..5).map(|_| r.below(1000)).collect();
        assert_eq!(got, vec![944, 625, 684, 897, 578]);
        // g = np.random.default_rng(7); g.choice(np.arange(300), 6), g.choice(np.arange(300), 6)
        let pool: Vec<u32> = (0..300).collect();
        let mut r = NumpyRng::new(7);
        assert_eq!(r.choice(&pool, 6), vec![283, 187, 205, 269, 173, 232]);
        assert_eq!(r.choice(&pool, 6), vec![250, 67, 16, 90, 85, 262]);
    }
}
