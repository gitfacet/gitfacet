//! Git identity written on the commits and annotated tags a push, a merge or a signed web write adds
//! upstream (Q-67).
//!
//! The `author` and `committer` of a pushed commit, and the `tagger` of a pushed tag, are declared
//! by the client. GitFacet replaces them with the identity it authenticated, so that the upstream
//! history names who pushed.

use anyhow::{Context, Result};
use gitacl_core::FALLBACK_PERSON_ID;

/// Domain of the address written for an identity without a usable verified email (machine tokens,
/// `dev` provider). It belongs to GitFacet and receives no mail.
const NO_EMAIL_DOMAIN: &str = "users.noreply.gitfacet.com";

/// `Name <email>` of the authenticated caller: `person` is the name resolved from the directory
/// (machine tokens and unnamed users share generic names before that), `email` the verified
/// address. Always the same text for the same caller. An address that does not fit a commit
/// header is replaced as a whole: dropping characters could spell someone else's.
pub(super) fn canonical_identity(person: &str, email: Option<&str>) -> String {
    let printable = |c: char| c.is_ascii_graphic() && !matches!(c, '<' | '>');
    let mut name: String = person.chars().filter(|c| printable(*c)).collect();
    if name.is_empty() {
        name = FALLBACK_PERSON_ID.to_string();
    }
    match email.filter(|e| e.contains('@') && e.chars().all(printable)) {
        Some(email) => format!("{name} <{email}>"),
        None => format!("{name} <{name}@{NO_EMAIL_DOMAIN}>"),
    }
}

/// Splits the value of an `author`, `committer` or `tagger` header into the identity and
/// `<unix timestamp> <timezone>`.
pub(super) fn split_identity(value: &[u8]) -> Result<(&[u8], &[u8])> {
    let digits = |s: &[u8]| !s.is_empty() && s.iter().all(u8::is_ascii_digit);
    let split = || {
        let end = value.iter().rposition(|b| *b == b'>')? + 1;
        let date = value[end..].strip_prefix(b" ")?;
        let space = date.iter().position(|b| *b == b' ')?;
        let (sign, offset) = date[space + 1..].split_first()?;
        (digits(&date[..space]) && matches!(sign, b'+' | b'-') && digits(offset))
            .then_some((&value[..end], date))
    };
    split().context("invalid identity line")
}

/// Warning sent with an accepted push whose commits were recorded under `identity` instead of the
/// author or committer they declared: their ids differ from the client's.
pub(super) fn rewritten_warning(identity: &str) -> String {
    format!(
        "git-acl: warning: push accepted, but its commits were recorded with your authenticated \
         identity {identity} as author and committer: run gfct sync before your next push, and set \
         this name and email in your git config to keep your commit ids"
    )
}

/// The same warning for the annotated tag `tag`, recorded under `identity` instead of the tagger it
/// declared.
pub(super) fn rewritten_tagger_warning(identity: &str, tag: &str) -> String {
    format!(
        "git-acl: warning: push accepted, but the tag was recorded with your authenticated identity \
         {identity} as tagger: replace your local copy with git fetch --force origin tag {tag}, and \
         set this name and email in your git config to keep your tag ids"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_identity_uses_the_verified_email_or_a_fixed_address() {
        assert_eq!(
            canonical_identity("alice", Some("alice@example.test")),
            "alice <alice@example.test>"
        );
        assert_eq!(
            canonical_identity("deploy-bot", None),
            "deploy-bot <deploy-bot@users.noreply.gitfacet.com>"
        );
    }

    #[test]
    fn canonical_identity_cannot_inject_a_header() {
        let fallback = "alice <alice@users.noreply.gitfacet.com>";
        for email in [
            "",
            "alice",
            "a@x> 1 +0000\nparent 0",
            "a@x\r\ngpgsig x",
            "a<b@x",
            "a b@x",
            "é@x",
        ] {
            assert_eq!(
                canonical_identity("alice", Some(email)),
                fallback,
                "{email:?}"
            );
        }
        assert_eq!(
            canonical_identity("al\r\nice <x>", None),
            "alicex <alicex@users.noreply.gitfacet.com>"
        );
        assert_eq!(
            canonical_identity("\n", None),
            "member <member@users.noreply.gitfacet.com>"
        );
    }

    #[test]
    fn split_identity_keeps_the_date_and_rejects_malformed_lines() {
        let (who, date) = split_identity(b"A > B <a@x> 1700000000 -0930").unwrap();
        assert_eq!(who, b"A > B <a@x>");
        assert_eq!(date, b"1700000000 -0930");
        for bad in [
            &b"A <a@x>"[..],
            b"A <a@x> ",
            b"A a@x 1 +0000",
            b"A <a@x> 1",
            b"A <a@x> 1 0000",
            b"A <a@x> -1 +0000",
            b"A <a@x> 1 +00 0",
            b"A <a@x>1 +0000",
        ] {
            assert!(split_identity(bad).is_err(), "{bad:?}");
        }
    }
}
