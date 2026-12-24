//! Streaming secret redactor with a bounded output.
//!
//! Raw bytes are redacted before the output limit applies, and the last `longest secret - 1` raw
//! bytes are held back until more input (or the end) decides them. A secret therefore cannot leak by
//! straddling a read boundary or the limit. Overlapping secrets are masked as one region.
use zeroize::Zeroizing;

/// Callback log limit of Runner Protocol v1, in UTF-8 bytes.
pub const LOG_LIMIT: usize = 1_048_576;
const MARKER: &[u8] = b"[REDACTED]";

pub struct Redactor {
    /// Secret lines indexed by first byte, longest first.
    by_first_byte: Vec<Vec<Zeroizing<Vec<u8>>>>,
    longest: usize,
    pending: Zeroizing<Vec<u8>>,
    /// Leading bytes of `pending` covered by a match that started earlier.
    covered: usize,
    /// Whether the previous byte was masked: one marker per masked region.
    masking: bool,
    out: Vec<u8>,
    limit: usize,
}

impl Redactor {
    /// Every non-empty line of every value is masked.
    pub fn new<'a>(values: impl IntoIterator<Item = &'a [u8]>, limit: usize) -> Self {
        let mut by_first_byte = vec![Vec::new(); 256];
        let mut longest = 0;
        for value in values {
            for line in value.split(|b| matches!(b, b'\n' | b'\r')) {
                if let Some(first) = line.first() {
                    longest = longest.max(line.len());
                    by_first_byte[usize::from(*first)].push(Zeroizing::new(line.to_vec()));
                }
            }
        }
        for lines in &mut by_first_byte {
            lines.sort_by_key(|line| std::cmp::Reverse(line.len()));
        }
        Self {
            by_first_byte,
            longest,
            pending: Zeroizing::new(Vec::new()),
            covered: 0,
            masking: false,
            out: Vec::new(),
            limit,
        }
    }

    /// Accepts any amount of input. Once the output is full, further input is discarded.
    pub fn push(&mut self, chunk: &[u8]) {
        if self.out.len() >= self.limit {
            return;
        }
        self.pending.extend_from_slice(chunk);
        let decided = (self.pending.len() + 1).saturating_sub(self.longest.max(1));
        self.scan(decided);
    }

    fn scan(&mut self, decided: usize) {
        for i in 0..decided {
            let rest = &self.pending[i..];
            if let Some(line) = self.by_first_byte[usize::from(rest[0])]
                .iter()
                .find(|line| rest.starts_with(line))
            {
                self.covered = self.covered.max(i + line.len());
            }
            if i >= self.covered {
                self.masking = false;
                self.out.push(rest[0]);
            } else if !self.masking {
                self.masking = true;
                self.out.extend_from_slice(MARKER);
            }
            if self.out.len() >= self.limit {
                self.pending.clear();
                return;
            }
        }
        self.pending.drain(..decided);
        self.covered = self.covered.saturating_sub(decided);
    }

    /// Flushes the held-back bytes and returns at most `limit` bytes of valid UTF-8.
    pub fn finish(mut self) -> String {
        self.scan(self.pending.len());
        // PostgreSQL text cannot hold NUL, and a binary dump must not lose the job's conclusion.
        let mut text = String::from_utf8_lossy(&self.out).replace('\0', "\u{fffd}");
        if text.len() > self.limit {
            let mut end = self.limit;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redact(secrets: &[&str], chunks: &[&[u8]], limit: usize) -> String {
        let mut r = Redactor::new(secrets.iter().map(|s| s.as_bytes()), limit);
        for chunk in chunks {
            r.push(chunk);
        }
        r.finish()
    }

    #[test]
    fn masks_across_every_possible_chunk_boundary() {
        let text = b"before s3cret-value after s3cret-value.";
        for split in 0..=text.len() {
            let out = redact(&["s3cret-value"], &[&text[..split], &text[split..]], 1000);
            assert_eq!(
                out, "before [REDACTED] after [REDACTED].",
                "split at {split}"
            );
        }
        let bytes: Vec<&[u8]> = text.chunks(1).collect();
        assert_eq!(
            redact(&["s3cret-value"], &bytes, 1000),
            "before [REDACTED] after [REDACTED]."
        );
    }

    #[test]
    fn masks_every_nonempty_line_of_a_multiline_secret() {
        let secret = "-----BEGIN KEY-----\r\nabcdef\n\nghijkl\n-----END KEY-----\n";
        let out = redact(
            &[secret],
            &[b"x abcdef y\nghijkl\n-----BEGIN KEY-----\nz"],
            1000,
        );
        assert_eq!(out, "x [REDACTED] y\n[REDACTED]\n[REDACTED]\nz");
    }

    #[test]
    fn masks_the_union_of_overlapping_secrets() {
        assert_eq!(
            redact(&["abcd", "cdef"], &[b"-abcdef-"], 100),
            "-[REDACTED]-"
        );
        assert_eq!(
            redact(&["ab", "abcd"], &[b"abc", b"d ab"], 100),
            "[REDACTED] [REDACTED]"
        );
    }

    #[test]
    fn masks_a_secret_whose_prefix_is_a_secret_across_a_read_boundary() {
        let (short, long) = ("postgres", "postgres://app:password@db.internal:5432/app");
        for before in 65_536 - long.len()..=65_536 {
            let mut input = vec![b'.'; before];
            input.extend_from_slice(format!("{long}|{short}").as_bytes());
            let chunks: Vec<&[u8]> = input.chunks(65_536).collect();
            let out = redact(&[short, long], &chunks, LOG_LIMIT);
            assert_eq!(
                out.trim_start_matches('.'),
                "[REDACTED]|[REDACTED]",
                "with {before} bytes before"
            );
        }
    }

    #[test]
    fn secret_straddling_the_output_limit_never_leaks() {
        let secret = "0123456789SECRET";
        for before in LOG_LIMIT - secret.len() - 1..=LOG_LIMIT + 1 {
            let mut input = vec![b'x'; before];
            input.extend_from_slice(secret.as_bytes());
            input.extend_from_slice(&[b'y'; 100]);
            let chunks: Vec<&[u8]> = input.chunks(65_536).collect();
            let out = redact(&[secret], &chunks, LOG_LIMIT);
            assert!(out.len() <= LOG_LIMIT);
            assert!(!out.contains("0123"), "leaked with {before} bytes before");
        }
    }

    #[test]
    fn output_is_bounded_valid_utf8_without_nul() {
        assert_eq!(redact(&[], &["aéé".as_bytes()], 4), "aé");
        let out = redact(&[], &[&[0xff; 100]], 10);
        assert_eq!(out, "\u{fffd}".repeat(3));
        assert_eq!(redact(&[], &[b"a\0b"], 100), "a\u{fffd}b");
    }
}
