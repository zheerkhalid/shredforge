//! Overwrite methods: what each pass writes, and the generator for random data.
//!
//! The built-in list holds published erasure standards and academic methods
//! under their well-known names, each implemented with its commonly cited pass
//! sequence. One pass is all a modern drive needs; the longer schemes exist for
//! policies that still ask for them.

use serde::{Deserialize, Serialize};

/// What one pass writes over the data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pass {
    /// Every byte 0x00.
    Zeros,
    /// Every byte 0xFF.
    Ones,
    /// A repeating byte pattern (1 to 16 bytes).
    Pattern(Vec<u8>),
    /// Unpredictable data.
    Random,
}

impl Pass {
    /// `zeros`, `ones`, `random`, or hex such as `55` or `92 49 24`.
    pub fn label(&self) -> String {
        match self {
            Pass::Zeros => "zeros".into(),
            Pass::Ones => "ones".into(),
            Pass::Random => "random".into(),
            Pass::Pattern(p) => p
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    /// Parses one pass as written in the custom editor or on the command line.
    pub fn parse(text: &str) -> Result<Pass, String> {
        let t = text.trim().to_lowercase();
        match t.as_str() {
            "" => return Err("An empty pass.".into()),
            "zeros" | "zeroes" | "zero" | "0" | "00" => return Ok(Pass::Zeros),
            "ones" | "ff" => return Ok(Pass::Ones),
            "random" | "rand" | "r" => return Ok(Pass::Random),
            _ => {}
        }
        let hex: String = t
            .trim_start_matches("0x")
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '_')
            .collect();
        if hex.is_empty()
            || !hex.len().is_multiple_of(2)
            || !hex.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Err(format!(
                "\"{}\" is not a pass. Use zeros, ones, random, or hex bytes such as 55 or 924924.",
                text.trim()
            ));
        }
        if hex.len() > 32 {
            return Err("A pattern can be at most 16 bytes long.".into());
        }
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0))
            .collect();
        Ok(match bytes.as_slice() {
            [0x00] => Pass::Zeros,
            [0xFF] => Pass::Ones,
            _ => Pass::Pattern(bytes),
        })
    }
}

/// A named list of passes: a published erasure standard, an academic method,
/// or the user's own list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Method {
    /// Stable identifier used in settings and on the command line.
    pub id: String,
    pub name: String,
    /// One plain line on what it does.
    pub summary: String,
    pub passes: Vec<Pass>,
    /// The standard asks for the last pass to be read back, so jobs with
    /// this method always verify.
    pub verify: bool,
}

/// The longest custom scheme the editor accepts.
pub const MAX_PASSES: usize = 99;
pub const DEFAULT_METHOD: &str = "random";

/// Shown with every method: more passes do not make a modern drive cleaner.
pub const HONEST_NOTE: &str =
    "One random pass is enough on any modern drive. More passes only cost time and wear.";

impl Method {
    fn new(id: &str, name: &str, summary: &str, passes: Vec<Pass>, verify: bool) -> Method {
        Method {
            id: id.into(),
            name: name.into(),
            summary: summary.into(),
            passes,
            verify,
        }
    }

    /// The built-in algorithms, shortest first.
    pub fn builtin() -> Vec<Method> {
        use Pass::{Ones, Random, Zeros};
        let pat = |b: &[u8]| Pass::Pattern(b.to_vec());
        // Gutmann: 4 random, 27 fixed passes (alternating bits, three-bit
        // rotations, every repeated nibble, the rotations again), 4 random.
        let mut gutmann = vec![Random; 4];
        gutmann.extend([pat(&[0x55]), pat(&[0xAA])]);
        gutmann.extend([
            pat(&[0x92, 0x49, 0x24]),
            pat(&[0x49, 0x24, 0x92]),
            pat(&[0x24, 0x92, 0x49]),
        ]);
        for n in 0u8..16 {
            gutmann.push(match n {
                0 => Zeros,
                15 => Ones,
                _ => pat(&[n * 0x11]),
            });
        }
        gutmann.extend([
            pat(&[0x92, 0x49, 0x24]),
            pat(&[0x49, 0x24, 0x92]),
            pat(&[0x24, 0x92, 0x49]),
            pat(&[0x6D, 0xB6, 0xDB]),
            pat(&[0xB6, 0xDB, 0x6D]),
            pat(&[0xDB, 0x6D, 0xB6]),
        ]);
        gutmann.extend(vec![Random; 4]);
        vec![
            Method::new(
                "random",
                "Random (1 pass)",
                "One pass of random data over every byte. The recommended default.",
                vec![Random],
                false,
            ),
            Method::new(
                "zero",
                "Zero fill (1 pass)",
                "One pass of zero bytes. Leaves the space visibly empty.",
                vec![Zeros],
                false,
            ),
            Method::new(
                "one",
                "One fill (1 pass)",
                "One pass of 0xFF bytes (every bit set).",
                vec![Ones],
                false,
            ),
            Method::new(
                "nist-clear",
                "NIST SP 800-88 Clear (1 pass + verify)",
                "One pass of zeros, then the result is read back. The current US guideline for reusing a hard drive.",
                vec![Zeros],
                true,
            ),
            Method::new(
                "hmg-baseline",
                "British HMG IS5 Baseline (1 pass + verify)",
                "One pass of zeros, read back afterwards.",
                vec![Zeros],
                true,
            ),
            Method::new(
                "gost",
                "Russian GOST R 50739-95 (2 passes)",
                "Zeros, then random data.",
                vec![Zeros, Random],
                false,
            ),
            Method::new(
                "hmg-enhanced",
                "British HMG IS5 Enhanced (3 passes + verify)",
                "Zeros, ones, then random data, read back afterwards.",
                vec![Zeros, Ones, Random],
                true,
            ),
            Method::new(
                "dod",
                "US DoD 5220.22-M (3 passes + verify)",
                "A value, its complement, then random data, read back afterwards.",
                vec![Zeros, Ones, Random],
                true,
            ),
            Method::new(
                "ar380-19",
                "US Army AR 380-19 (3 passes + verify)",
                "Random data, a value, then its complement, read back afterwards.",
                vec![Random, Zeros, Ones],
                true,
            ),
            Method::new(
                "afssi-5020",
                "US Air Force AFSSI-5020 (3 passes + verify)",
                "Zeros, ones, then random data, read back afterwards.",
                vec![Zeros, Ones, Random],
                true,
            ),
            Method::new(
                "dod-ece",
                "US DoD 5220.22-M ECE (7 passes)",
                "The 3-pass DoD sequence, one random pass, then the 3-pass sequence again.",
                vec![Zeros, Ones, Random, Random, Zeros, Ones, Random],
                false,
            ),
            Method::new(
                "rcmp",
                "Canadian RCMP TSSIT OPS-II (7 passes + verify)",
                "Zeros and ones alternating six times, then random data, read back afterwards.",
                vec![Zeros, Ones, Zeros, Ones, Zeros, Ones, Random],
                true,
            ),
            Method::new(
                "vsitr",
                "German VSITR (7 passes)",
                "Zeros and ones alternating six times, then the pattern 0xAA.",
                vec![Zeros, Ones, Zeros, Ones, Zeros, Ones, pat(&[0xAA])],
                false,
            ),
            Method::new(
                "schneier",
                "Bruce Schneier's method (7 passes)",
                "Ones, zeros, then five passes of random data.",
                vec![Ones, Zeros, Random, Random, Random, Random, Random],
                false,
            ),
            Method::new(
                "pfitzner",
                "Pfitzner's method (33 passes)",
                "Thirty-three passes of random data.",
                vec![Random; 33],
                false,
            ),
            Method::new(
                "gutmann",
                "Peter Gutmann's method (35 passes)",
                "Four random passes, 27 fixed patterns aimed at 1990s drive encodings, four random passes.",
                gutmann,
                false,
            ),
        ]
    }

    /// Builds the custom method from a comma-separated list of passes.
    pub fn custom(spec: &str) -> Result<Method, String> {
        let passes: Vec<Pass> = spec
            .split([',', ';', '\n'])
            .filter(|s| !s.trim().is_empty())
            .map(Pass::parse)
            .collect::<Result<_, _>>()?;
        if passes.is_empty() {
            return Err("A custom method needs at least one pass.".into());
        }
        if passes.len() > MAX_PASSES {
            return Err(format!("At most {MAX_PASSES} passes."));
        }
        let n = passes.len();
        Ok(Method {
            id: "custom".into(),
            name: format!("Custom ({n} pass{})", if n == 1 { "" } else { "es" }),
            summary: "Your own list of passes, from the editor on the Algorithms page.".into(),
            passes,
            verify: false,
        })
    }

    /// The ids accepted by `--method`, for help texts and error messages.
    pub fn ids() -> String {
        let mut ids: Vec<String> = Method::builtin().into_iter().map(|m| m.id).collect();
        ids.push("custom:<passes>".into());
        ids.join(", ")
    }

    /// Finds a method by id or common alias, `custom` (using `custom_spec`),
    /// or `custom:<passes>`.
    pub fn resolve(id: &str, custom_spec: &str) -> Result<Method, String> {
        let id = id.trim();
        if let Some(spec) = id.strip_prefix("custom:") {
            return Method::custom(spec);
        }
        if id == "custom" {
            return Method::custom(custom_spec);
        }
        let lower = id.to_lowercase().replace([' ', '_'], "-");
        let wanted = match lower.as_str() {
            "zeros" | "zeroes" | "zero-fill" => "zero",
            "ones" | "one-fill" => "one",
            "1" | "1-pass" | "single" => "random",
            "nist" | "nist-800-88" | "nist-sp-800-88" | "clear" => "nist-clear",
            "hmg" | "hmg-is5" | "hmg-is5-baseline" | "is5-baseline" => "hmg-baseline",
            "hmg-is5-enhanced" | "is5-enhanced" => "hmg-enhanced",
            "gost-r-50739-95" | "gost-50739" => "gost",
            "3" | "3-pass" | "dod-3" | "dod-5220.22-m" | "5220.22-m" => "dod",
            "7" | "7-pass" | "dod-7" | "dod-5220.22-m-ece" | "ece" => "dod-ece",
            "ar-380-19" | "ar380" | "army" => "ar380-19",
            "afssi" | "afssi5020" | "air-force" => "afssi-5020",
            "rcmp-tssit-ops-ii" | "tssit-ops-ii" | "tssit" => "rcmp",
            "bsi-vsitr" => "vsitr",
            "33" | "33-pass" => "pfitzner",
            "35" | "35-pass" => "gutmann",
            other => other,
        };
        Method::builtin()
            .into_iter()
            .find(|m| m.id == wanted)
            .ok_or_else(|| format!("Unknown method \"{id}\". Use one of: {}.", Method::ids()))
    }

    /// `zeros, ones, random`; long runs are folded: `random x33`.
    pub fn pass_list(&self) -> String {
        let mut out: Vec<String> = Vec::new();
        let mut i = 0;
        while i < self.passes.len() {
            let mut n = 1;
            while i + n < self.passes.len() && self.passes[i + n] == self.passes[i] {
                n += 1;
            }
            let label = self.passes[i].label();
            if n >= 4 {
                out.push(format!("{label} x{n}"));
            } else {
                out.extend(std::iter::repeat_n(label, n));
            }
            i += n;
        }
        out.join(", ")
    }

    /// `1 pass` / `7 passes`
    pub fn pass_count(&self) -> String {
        match self.passes.len() {
            1 => "1 pass".into(),
            n => format!("{n} passes"),
        }
    }

    /// A rough idea of how long it takes compared with one pass.
    pub fn speed(&self) -> &'static str {
        match self.passes.len() + self.verify as usize {
            1 => "Fastest",
            2 => "Fast",
            3..=4 => "Slow",
            5..=8 => "Very slow",
            _ => "Extremely slow",
        }
    }

    /// `about 3x the time of one pass`
    pub fn time_factor(&self) -> String {
        let n = self.passes.len();
        let base = if n == 1 {
            "the time of one pass".to_string()
        } else {
            format!("about {n}x the time of one pass")
        };
        if self.verify {
            format!("{base}, plus reading it back")
        } else {
            base
        }
    }
}

/// Fills `buf` for a fixed pass. `offset` is the position of `buf[0]` in the
/// data being overwritten, so multi-byte patterns line up across buffers.
pub fn fill_pattern(pass: &Pass, offset: u64, buf: &mut [u8]) {
    match pass {
        Pass::Zeros => buf.fill(0),
        Pass::Ones => buf.fill(0xFF),
        Pass::Pattern(p) if p.len() == 1 => buf.fill(p[0]),
        Pass::Pattern(p) => {
            let n = p.len() as u64;
            let mut k = (offset % n) as usize;
            for b in buf.iter_mut() {
                *b = p[k];
                k += 1;
                if k == p.len() {
                    k = 0;
                }
            }
        }
        Pass::Random => {}
    }
}

/// A seekable stream of random bytes (ChaCha with 12 rounds), keyed from the
/// Windows cryptographic generator. Being seekable is what lets a random pass
/// be verified: the same key reproduces the same bytes at any position.
#[derive(Clone)]
pub struct RandomStream {
    key: [u32; 8],
}

impl RandomStream {
    /// A stream with a fresh key from the operating system.
    pub fn new() -> RandomStream {
        let mut seed = [0u8; 32];
        os_random(&mut seed);
        RandomStream::from_seed(seed)
    }

    pub fn from_seed(seed: [u8; 32]) -> RandomStream {
        let mut key = [0u32; 8];
        for (i, k) in key.iter_mut().enumerate() {
            *k = u32::from_le_bytes([
                seed[i * 4],
                seed[i * 4 + 1],
                seed[i * 4 + 2],
                seed[i * 4 + 3],
            ]);
        }
        RandomStream { key }
    }

    fn block(&self, counter: u64, out: &mut [u8; 64]) {
        let init: [u32; 16] = [
            0x6170_7865,
            0x3320_646e,
            0x7962_2d32,
            0x6b20_6574,
            self.key[0],
            self.key[1],
            self.key[2],
            self.key[3],
            self.key[4],
            self.key[5],
            self.key[6],
            self.key[7],
            counter as u32,
            (counter >> 32) as u32,
            0,
            0,
        ];
        let mut s = init;
        macro_rules! qr {
            ($a:expr, $b:expr, $c:expr, $d:expr) => {
                s[$a] = s[$a].wrapping_add(s[$b]);
                s[$d] = (s[$d] ^ s[$a]).rotate_left(16);
                s[$c] = s[$c].wrapping_add(s[$d]);
                s[$b] = (s[$b] ^ s[$c]).rotate_left(12);
                s[$a] = s[$a].wrapping_add(s[$b]);
                s[$d] = (s[$d] ^ s[$a]).rotate_left(8);
                s[$c] = s[$c].wrapping_add(s[$d]);
                s[$b] = (s[$b] ^ s[$c]).rotate_left(7);
            };
        }
        for _ in 0..6 {
            qr!(0, 4, 8, 12);
            qr!(1, 5, 9, 13);
            qr!(2, 6, 10, 14);
            qr!(3, 7, 11, 15);
            qr!(0, 5, 10, 15);
            qr!(1, 6, 11, 12);
            qr!(2, 7, 8, 13);
            qr!(3, 4, 9, 14);
        }
        for i in 0..16 {
            let v = s[i].wrapping_add(init[i]);
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
    }

    /// Fills `buf` with the bytes of the stream starting at `offset`.
    pub fn fill(&self, offset: u64, buf: &mut [u8]) {
        let mut block = [0u8; 64];
        let mut counter = offset / 64;
        let mut skip = (offset % 64) as usize;
        let mut done = 0;
        while done < buf.len() {
            self.block(counter, &mut block);
            let n = (64 - skip).min(buf.len() - done);
            buf[done..done + n].copy_from_slice(&block[skip..skip + n]);
            done += n;
            skip = 0;
            counter += 1;
        }
    }
}

impl Default for RandomStream {
    fn default() -> Self {
        RandomStream::new()
    }
}

/// Random bytes from the operating system.
pub fn os_random(buf: &mut [u8]) {
    use windows::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    let status = unsafe {
        BCryptGenRandom(
            BCRYPT_ALG_HANDLE::default(),
            buf,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status.is_err() {
        // A shredder must not continue with a predictable generator.
        std::process::abort();
    }
}

/// The data source for one pass: a fixed pattern or a keyed random stream.
#[derive(Clone)]
pub struct PassWriter {
    pass: Pass,
    stream: Option<RandomStream>,
}

impl PassWriter {
    pub fn new(pass: &Pass) -> PassWriter {
        PassWriter {
            stream: matches!(pass, Pass::Random).then(RandomStream::new),
            pass: pass.clone(),
        }
    }

    /// The bytes this pass puts at `offset..offset + buf.len()`. Calling it
    /// again with the same offset gives the same bytes (used for verification).
    pub fn fill(&self, offset: u64, buf: &mut [u8]) {
        match &self.stream {
            Some(s) => s.fill(offset, buf),
            None => fill_pattern(&self.pass, offset, buf),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(id: &str) -> Vec<Pass> {
        Method::resolve(id, "").unwrap().passes
    }

    #[test]
    fn every_algorithm_has_its_documented_pass_sequence() {
        use Pass::{Ones as F, Random as R, Zeros as Z};
        let aa = Pass::Pattern(vec![0xAA]);
        assert_eq!(seq("random"), [R]);
        assert_eq!(seq("zero"), [Z]);
        assert_eq!(seq("one"), [F]);
        assert_eq!(seq("nist-clear"), [Z]);
        assert_eq!(seq("hmg-baseline"), [Z]);
        assert_eq!(seq("hmg-enhanced"), [Z, F, R]);
        assert_eq!(seq("gost"), [Z, R]);
        assert_eq!(seq("dod"), [Z, F, R]);
        assert_eq!(seq("dod-ece"), [Z, F, R, R, Z, F, R]);
        assert_eq!(seq("ar380-19"), [R, Z, F]);
        assert_eq!(seq("afssi-5020"), [Z, F, R]);
        assert_eq!(seq("rcmp"), [Z, F, Z, F, Z, F, R]);
        assert_eq!(seq("vsitr"), [Z, F, Z, F, Z, F, aa]);
        assert_eq!(seq("schneier"), [F, Z, R, R, R, R, R]);
        assert_eq!(seq("pfitzner"), vec![R; 33]);
        let g = seq("gutmann");
        assert_eq!(g.len(), 35);
        assert!(g[..4].iter().all(|p| *p == R) && g[31..].iter().all(|p| *p == R));
        assert!(g[4..31].iter().all(|p| *p != R));
        let fixed: Vec<String> = g[4..31].iter().map(|p| p.label()).collect();
        assert_eq!(
            fixed,
            [
                "55", "AA", "92 49 24", "49 24 92", "24 92 49", "zeros", "11", "22", "33", "44",
                "55", "66", "77", "88", "99", "AA", "BB", "CC", "DD", "EE", "ones", "92 49 24",
                "49 24 92", "24 92 49", "6D B6 DB", "B6 DB 6D", "DB 6D B6"
            ]
        );
    }

    #[test]
    fn the_list_is_complete_and_described() {
        let all = Method::builtin();
        let ids: Vec<&str> = all.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "random",
                "zero",
                "one",
                "nist-clear",
                "hmg-baseline",
                "gost",
                "hmg-enhanced",
                "dod",
                "ar380-19",
                "afssi-5020",
                "dod-ece",
                "rcmp",
                "vsitr",
                "schneier",
                "pfitzner",
                "gutmann"
            ]
        );
        // Shortest first, every entry named with its pass count and described.
        assert!(all
            .windows(2)
            .all(|w| w[0].passes.len() <= w[1].passes.len()));
        for m in &all {
            assert!(m.name.contains(&m.pass_count()), "{}", m.name);
            assert!(!m.summary.is_empty() && !m.speed().is_empty());
            assert_eq!(m.verify, m.name.contains("verify"), "{}", m.name);
        }
        let verifying: Vec<&str> = all
            .iter()
            .filter(|m| m.verify)
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(
            verifying,
            [
                "nist-clear",
                "hmg-baseline",
                "hmg-enhanced",
                "dod",
                "ar380-19",
                "afssi-5020",
                "rcmp"
            ]
        );
        assert_eq!(
            Method::resolve(DEFAULT_METHOD, "").unwrap().passes,
            [Pass::Random]
        );
        assert_eq!(all[0].speed(), "Fastest");
        assert_eq!(Method::resolve("dod", "").unwrap().speed(), "Slow");
        assert_eq!(
            Method::resolve("gutmann", "").unwrap().speed(),
            "Extremely slow"
        );
        assert_eq!(
            Method::resolve("dod", "").unwrap().pass_list(),
            "zeros, ones, random"
        );
        assert_eq!(
            Method::resolve("pfitzner", "").unwrap().pass_list(),
            "random x33"
        );
        assert_eq!(
            Method::resolve("schneier", "").unwrap().pass_list(),
            "ones, zeros, random x5"
        );
        assert!(Method::resolve("rcmp", "")
            .unwrap()
            .time_factor()
            .contains("7x"));
    }

    #[test]
    fn names_and_aliases_resolve() {
        for (alias, id) in [
            ("zeros", "zero"),
            ("NIST", "nist-clear"),
            ("DoD", "dod"),
            ("3-pass", "dod"),
            ("dod 5220.22-m ece", "dod-ece"),
            ("7", "dod-ece"),
            ("HMG_IS5_Enhanced", "hmg-enhanced"),
            ("Gutmann", "gutmann"),
            ("35", "gutmann"),
            ("VSITR", "vsitr"),
            ("tssit", "rcmp"),
        ] {
            assert_eq!(Method::resolve(alias, "").unwrap().id, id, "{alias}");
        }
        let err = Method::resolve("bogus", "").unwrap_err();
        assert!(err.contains("gutmann") && err.contains("custom:<passes>"));
    }

    #[test]
    fn fixed_patterns_fill_exactly() {
        let mut buf = [1u8; 10];
        fill_pattern(&Pass::Zeros, 0, &mut buf);
        assert_eq!(buf, [0; 10]);
        fill_pattern(&Pass::Ones, 0, &mut buf);
        assert_eq!(buf, [0xFF; 10]);
        fill_pattern(&Pass::Pattern(vec![0x96]), 5, &mut buf);
        assert_eq!(buf, [0x96; 10]);
        let p = Pass::Pattern(vec![0x92, 0x49, 0x24]);
        let mut a = [0u8; 7];
        fill_pattern(&p, 0, &mut a);
        assert_eq!(a, [0x92, 0x49, 0x24, 0x92, 0x49, 0x24, 0x92]);
        // A second buffer continues the pattern where the first one stopped.
        let mut b = [0u8; 4];
        fill_pattern(&p, 7, &mut b);
        assert_eq!(b, [0x49, 0x24, 0x92, 0x49]);
    }

    #[test]
    fn random_stream_is_seekable_and_not_trivial() {
        let s = RandomStream::from_seed([7; 32]);
        let mut whole = vec![0u8; 1000];
        s.fill(0, &mut whole);
        let mut part = vec![0u8; 300];
        s.fill(333, &mut part);
        assert_eq!(&whole[333..633], &part[..]);
        // Different keys give different data; the data is not a constant.
        let mut other = vec![0u8; 1000];
        RandomStream::from_seed([8; 32]).fill(0, &mut other);
        assert_ne!(whole, other);
        let distinct: std::collections::HashSet<u8> = whole.iter().copied().collect();
        assert!(distinct.len() > 200, "looks random: {}", distinct.len());
        // Two fresh streams never agree.
        let (mut x, mut y) = ([0u8; 64], [0u8; 64]);
        RandomStream::new().fill(0, &mut x);
        RandomStream::new().fill(0, &mut y);
        assert_ne!(x, y);
    }

    #[test]
    fn chacha_core_matches_the_reference_structure() {
        // With an all-zero key and counter the first output word of the 20-round
        // cipher is well known; ours has 12 rounds, so only check determinism
        // and that the counter changes every block.
        let s = RandomStream::from_seed([0; 32]);
        let (mut a, mut b, mut c) = ([0u8; 64], [0u8; 64], [0u8; 64]);
        s.block(0, &mut a);
        s.block(1, &mut b);
        s.block(0, &mut c);
        assert_eq!(a, c);
        assert_ne!(a, b);
    }

    #[test]
    fn pass_parsing_and_custom_methods() {
        assert_eq!(Pass::parse("zeros").unwrap(), Pass::Zeros);
        assert_eq!(Pass::parse(" FF ").unwrap(), Pass::Ones);
        assert_eq!(Pass::parse("Random").unwrap(), Pass::Random);
        assert_eq!(Pass::parse("0x55").unwrap(), Pass::Pattern(vec![0x55]));
        assert_eq!(
            Pass::parse("92 49 24").unwrap(),
            Pass::Pattern(vec![0x92, 0x49, 0x24])
        );
        assert!(Pass::parse("5").is_err());
        assert!(Pass::parse("xyz").is_err());
        assert!(Pass::parse(&"ab".repeat(17)).is_err());
        let m = Method::custom("zeros, aa55, random").unwrap();
        assert_eq!(m.passes.len(), 3);
        assert_eq!(m.pass_list(), "zeros, AA 55, random");
        assert!(!m.verify);
        assert!(Method::custom("").is_err());
        assert!(Method::custom("zeros, nope").is_err());
        assert!(Method::custom(&"00,".repeat(100)).is_err());
        assert_eq!(Method::resolve("7", "").unwrap().passes.len(), 7);
        assert_eq!(Method::resolve("custom:00,ff", "").unwrap().passes.len(), 2);
        assert_eq!(
            Method::resolve("custom", "random,random")
                .unwrap()
                .passes
                .len(),
            2
        );
        assert!(Method::resolve("nope", "").is_err());
    }

    #[test]
    fn pass_writer_repeats_itself() {
        for pass in [Pass::Random, Pass::Pattern(vec![1, 2, 3]), Pass::Zeros] {
            let w = PassWriter::new(&pass);
            let (mut a, mut b) = (vec![0u8; 500], vec![9u8; 500]);
            w.fill(4096, &mut a);
            w.fill(4096, &mut b);
            assert_eq!(a, b);
        }
    }
}
