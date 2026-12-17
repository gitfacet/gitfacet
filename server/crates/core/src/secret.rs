//! Secret value (upstream token, authorization header): never printed by `Debug` or
//! `Display` (SEC-25). The value only comes out through [`Secret::expose`], at the point
//! where it is sent.

use std::fmt::Write;
use std::sync::OnceLock;

/// Returns a process-local pseudonymous identifier for a sensitive log value.
///
/// The key is generated once per process, so identifiers are stable within one process while
/// remaining unlinkable across restarts. Only the first 64 bits of the keyed HMAC are logged.
pub fn log_id(value: &str) -> String {
    static KEY: OnceLock<ring::hmac::Key> = OnceLock::new();
    let key = KEY.get_or_init(|| {
        ring::hmac::Key::generate(ring::hmac::HMAC_SHA256, &ring::rand::SystemRandom::new())
            .expect("system random source unavailable")
    });
    let tag = ring::hmac::sign(key, value.as_bytes());
    let mut id = String::with_capacity(16);
    for byte in tag.as_ref().iter().take(8) {
        write!(&mut id, "{byte:02x}").expect("writing to String cannot fail");
    }
    id
}

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Secret(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

impl std::fmt::Display for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

/// External text (token, issuer, upstream) formatted safely for logs: escaped (`{:?}`, so
/// no newlines) and truncated to `max` characters.
pub fn loggable(text: &str, max: usize) -> String {
    let cut: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        format!("{cut:?}…")
    } else {
        format!("{cut:?}")
    }
}

/// `git` output destined for `debug` logs: URL credentials (`://user:token@` → `://…@`)
/// and any `Authorization` header value are redacted.
pub fn mask_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let lower = line.to_ascii_lowercase();
        if let Some(at) = lower.find("authorization") {
            out.push_str(&line[..at]);
            out.push_str("Authorization: ***");
            continue;
        }
        let mut rest = line;
        while let Some(i) = rest.find("://") {
            let (before, after) = rest.split_at(i + 3);
            out.push_str(before);
            let end = after
                .find(|c: char| c == '/' || c.is_whitespace())
                .unwrap_or(after.len());
            match after[..end].rfind('@') {
                Some(at) => {
                    out.push('…');
                    rest = &after[at..];
                }
                None => rest = after,
            }
        }
        out.push_str(rest);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_printed() {
        let s = Secret::new("Basic c3ZjOnNlY3JldA==");
        assert_eq!(format!("{s}"), "***");
        assert_eq!(format!("{s:?}"), "***");
        assert_eq!(format!("{:?}", Some(s.clone())), "Some(***)");
        assert_eq!(s.expose(), "Basic c3ZjOnNlY3JldA==");
    }

    #[test]
    fn loggable_escapes_and_truncates() {
        assert_eq!(loggable("k1\r\nINJECTED", 200), "\"k1\\r\\nINJECTED\"");
        assert_eq!(loggable("abcdef", 3), "\"abc\"…");
        assert!(!loggable("a\nb", 10).contains('\n'));
    }

    #[test]
    fn credentials_are_masked() {
        let raw = "fatal: unable to access 'http://svc:token-x@127.0.0.1:8000/o/r.git/'\n\
                   > Authorization: Basic c3ZjOnRva2Vu\nremote: Write access to repository not granted";
        let m = mask_credentials(raw);
        assert!(!m.contains("token-x") && !m.contains("c3ZjOnRva2Vu"), "{m}");
        assert!(m.contains("http://…@127.0.0.1:8000/o/r.git/"), "{m}");
        assert!(m.contains("Write access to repository not granted"));
        assert_eq!(
            mask_credentials("https://github.com/o/r"),
            "https://github.com/o/r"
        );
    }

    #[test]
    fn log_id_is_process_stable_keyed_and_fixed_width() {
        let value = "identity@example.test/secret-folder";
        let first = log_id(value);
        assert_eq!(first, log_id(value));
        assert_eq!(first.len(), 16);
        assert!(first
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_ne!(first, log_id("other@example.test/secret-folder"));
        assert_ne!(first, value);
        let unkeyed = ring::digest::digest(&ring::digest::SHA256, value.as_bytes());
        let unkeyed_hex: String = unkeyed
            .as_ref()
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_ne!(first, unkeyed_hex);
    }
}
