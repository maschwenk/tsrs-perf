//! What every arm shares and nothing about memory: the slice's enums, the workload's random shapes and sizes, and
//! the kernel driver. No `unsafe` here.

/// The slice's node kinds (a subset of tsrs `Kind`, same `repr`). Discriminants are contiguous from 0.
#[repr(i16)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Unknown = 0,
    Identifier,
    PlusToken,
    MinusToken,
    AsteriskToken,
    QuestionDotToken,
    BinaryExpression,
    CallExpression,
    Block,
    Count,
}

impl Kind {
    pub const TOKENS: [Kind; 3] = [Kind::PlusToken, Kind::MinusToken, Kind::AsteriskToken];
}

/// Which data struct follows a node's header (tsrs `NodeDataTag`, `repr(u8)`).
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeDataTag {
    Token = 0,
    Identifier,
    BinaryExpression,
    CallExpression,
    Block,
}

impl NodeDataTag {
    pub const COUNT: u8 = 5;
}

/// Type flags used by the slice (bits of tsrs `TypeFlags`).
pub mod type_flags {
    pub const TYPE_PARAMETER: u32 = 1 << 18;
    pub const UNION: u32 = 1 << 20;
    pub const OBJECT: u32 = 1 << 19;
    pub const PRIMITIVE: u32 = 1 << 2;
}

pub mod node_flags {
    pub const BOUND: u32 = 1 << 10;
    pub const HAS_SYMBOL: u32 = 1 << 11;
}

pub mod symbol_flags {
    pub const VARIABLE: u32 = 1 << 1;
    pub const REFERENCED: u32 = 1 << 20;
}

/// splitmix64: the same sequence in every arm, so every arm builds the same shapes.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9e37_79b9_7f4a_7c15)
    }
    #[inline]
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    #[inline]
    pub fn below(&mut self, n: u32) -> u32 {
        ((self.next() >> 32) * u64::from(n) >> 32) as u32
    }
}

/// Sizes of one run. `small` is the Miri size.
#[derive(Clone, Copy, Debug)]
pub struct Sizes {
    /// Files built by K1 and read by K2.
    pub files: u32,
    /// Statements per file.
    pub statements: u32,
    /// Expression depth of a statement.
    pub depth: u32,
    /// Distinct names per file (symbols).
    pub names: u32,
    /// Threads for K1 and K2.
    pub threads: u32,
    /// K2 passes over the tree per thread.
    pub read_passes: u32,
    /// K3 instantiations.
    pub instantiations: u32,
    /// K3 type parameters and base union size.
    pub type_params: u32,
    /// K4 cycles, files per program, files rebuilt per cycle.
    pub cycles: u32,
    pub program_files: u32,
    pub changed_files: u32,
}

impl Sizes {
    pub fn full(threads: u32) -> Sizes {
        Sizes {
            files: 64,
            statements: 400,
            depth: 6,
            names: 300,
            threads,
            read_passes: 16,
            instantiations: 2_000_000,
            type_params: 24,
            cycles: 1000,
            program_files: 40,
            changed_files: 4,
        }
    }
    pub fn small(threads: u32) -> Sizes {
        Sizes {
            files: 4,
            statements: 16,
            depth: 3,
            names: 20,
            threads,
            read_passes: 1,
            instantiations: 60,
            type_params: 6,
            cycles: 6,
            program_files: 5,
            changed_files: 1,
        }
    }
    pub fn from_env() -> Sizes {
        let threads = std::env::var("LAB_THREADS").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
        if std::env::var_os("LAB_SMALL").is_some() { Sizes::small(threads) } else { Sizes::full(threads) }
    }
}

/// Peak resident set (kB) from /proc/self/status, 0 where unavailable.
pub fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(0)
}

/// Every arm's binary: `<arm> K1|K2|K3|K4`, prints `kernel checksum peak_rss_kb`.
pub fn main_with(arm: &str, run: impl Fn(&str, Sizes) -> u64) {
    let kernel = std::env::args().nth(1).unwrap_or_else(|| "K2".to_string());
    let sizes = Sizes::from_env();
    let sum = run(&kernel, sizes);
    println!("{arm} {kernel} checksum={sum:#x} peak_rss_kb={}", peak_rss_kb());
}
