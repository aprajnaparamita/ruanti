/// The random generator of the reference (PCG32), number for number. Seed it from the
/// browser's random source; star fields with a seed sent by the server depend on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng {
    state: u64,
    inc: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self::with_sequence(seed, 0xda3e_39cb_94b9_5bdb)
    }

    fn with_sequence(seed: u64, sequence: u64) -> Self {
        let mut r = Rng { state: 0, inc: (sequence << 1) | 1 };
        r.next_u32();
        r.state = r.state.wrapping_add(seed);
        r.next_u32();
        r
    }

    pub fn next_u32(&mut self) -> u32 {
        let old = self.state;
        self.state = old.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(self.inc);
        let xorshifted = (((old >> 18) ^ old) >> 27) as u32;
        xorshifted.rotate_right((old >> 59) as u32)
    }

    /// Both ends included.
    pub(crate) fn range(&mut self, min: i32, max: i32) -> i32 {
        let bound = (max as i64 - min as i64 + 1) as u32;
        if bound == 1 {
            return min;
        }
        // The first few numbers are skipped so that all results are equally likely.
        // A bound of 0 stands for the full range.
        let threshold = bound.wrapping_neg().checked_rem(bound).unwrap_or(0);
        loop {
            let r = self.next_u32();
            if r >= threshold {
                return (r.checked_rem(bound).unwrap_or(r) as i32).wrapping_add(min);
            }
        }
    }

    /// 0 to 1, both included.
    pub fn unit(&mut self) -> f32 {
        self.next_u32() as f32 / u32::MAX as f32
    }

    pub(crate) fn range_f(&mut self, min: f32, max: f32) -> f32 {
        (max - min) * self.unit() + min
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The start of `expected_pcgrandom_results` in the reference's test_random.cpp.
    #[test]
    fn same_numbers_as_the_reference() {
        let expected = [
            0x48c5_93f8, 0x054f_59f5, 0x0d06_2dc1, 0x2385_2a23, 0x7fbb_c97b, 0x1f9f_141e,
            0x364e_6ed8, 0x995b_ba58, 0xc930_7dc0, 0x73fb_34c4, 0xcd8d_e88d, 0x52e8_ce08,
            0x1c4a_78e4, 0x25c0_882e, 0x8a82_e2e0, 0xe3bc_3311,
        ];
        let mut r = Rng::with_sequence(814_538, 998_877);
        assert_eq!(expected.map(|_: u32| r.next_u32()), expected);
    }
}
