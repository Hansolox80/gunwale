//! Hash shared by `build.rs`, which writes the public suffix table, and
//! `src/public_suffix.rs`, which reads it.

/// How a rule applies.
#[derive(Clone, Copy)]
pub enum Rule {
    /// `co.uk`: the name itself is a suffix.
    Exact = 0,
    /// `*.ck`: every direct child of the name is a suffix.
    Wildcard = 1,
    /// `!www.ck`: the name is not a suffix even though a wildcard says so.
    Exception = 2,
}

/// FNV-1a over the name read right to left, so each label extends the hash of
/// the shorter suffix instead of starting over.
#[derive(Clone, Copy)]
pub struct SuffixHash(u64);

impl SuffixHash {
    pub const fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    pub const fn push(self, byte: u8) -> Self {
        Self((self.0 ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3))
    }

    /// 40-bit table key for `rule`. With about 9,000 rules, an unrelated name
    /// matches by accident once in a hundred million lookups.
    pub const fn key(self, rule: Rule) -> u64 {
        ((self.0 ^ rule as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)) >> 24
    }
}
