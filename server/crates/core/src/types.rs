//! Types shared by the core, gateway, and modules (plan §2.2).

use std::collections::BTreeMap;
use std::sync::atomic::AtomicU8;
use std::sync::Arc;

use crate::maintenance::OpGuard;

/// Validated upstream heads for one repository generation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BranchSnapshot {
    pub heads: BTreeMap<String, String>,
}

impl BranchSnapshot {
    pub fn default_head(&self, branch: &str) -> Option<&str> {
        self.heads.get(branch).map(String::as_str)
    }
}

/// Hardening state of a josh process, as seen by the gateway.
pub const JOSH_UNKNOWN: u8 = 0;
pub const JOSH_HARDENED: u8 = 1;
pub const JOSH_UNSAFE: u8 = 2;

/// Maximum length of a repository path (bytes).
pub const MAX_REPO_PATH: usize = 255;
/// Maximum number of segments in a repository path.
pub const MAX_REPO_SEGMENTS: usize = 4;
/// Maximum length of a segment.
pub const MAX_SEGMENT: usize = 100;

/// Git request suffixes served after `<repo>.git`.
pub const GIT_SUFFIXES: &[&str] = &["/info/refs", "/git-upload-pack", "/git-receive-pack"];

/// Already-validated repository path (§2.3). Only constructor: [`RepoPath::parse`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepoPath(String);

impl RepoPath {
    /// `raw` = part of the HTTP path between the leading `/` and `.git`, undecoded.
    ///
    /// 1 to 4 `/`-separated segments, at most 255 bytes; each segment matches
    /// `^[A-Za-z0-9._-]{1,100}$`, is neither `.` nor `..`, does not start with `-`, and does
    /// not end with `.git`. Forbidden everywhere: `%`, `@`, `:`, `~`, `\`, space, `//`, and
    /// any byte outside printable ASCII (covered by the segment rule).
    pub fn parse(raw: &str) -> Option<RepoPath> {
        if raw.is_empty() || raw.len() > MAX_REPO_PATH {
            return None;
        }
        let mut n = 0;
        for seg in raw.split('/') {
            n += 1;
            if n > MAX_REPO_SEGMENTS || !valid_segment(seg) {
                return None;
            }
        }
        Some(RepoPath(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }
}

fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_SEGMENT
        && s != "."
        && s != ".."
        && !s.starts_with('-')
        && !s.ends_with(".git")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Splits a raw HTTP path `/<repo>.git<suffix>` into a validated repository path and suffix
/// (one of [`GIT_SUFFIXES`]). `None`: 404 before authentication.
pub fn parse_git_path(path: &str) -> Option<(RepoPath, &'static str)> {
    let rest = path.strip_prefix('/')?;
    let suffix = GIT_SUFFIXES.iter().copied().find(|s| rest.ends_with(s))?;
    let repo = rest[..rest.len() - suffix.len()].strip_suffix(".git")?;
    Some((RepoPath::parse(repo)?, suffix))
}

/// What the gateway knows about a request before making any decision.
pub struct RequestTarget<'a> {
    /// `Host` header, for logging only.
    pub host: &'a str,
    /// E.g. `acme/company-brain`.
    pub repo_path: &'a RepoPath,
}

/// Identity proven by the identity provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedIdentity {
    /// Identifier used in permission files. `^[a-z0-9][a-z0-9._-]*$`, without `agent-` prefix.
    pub person: String,
    /// Raw subject identifier at the provider (`sub` claim). Non-empty, at most 255 bytes, no
    /// control characters. Together with `issuer`, key in `.org/identities.yaml`.
    pub external_subject: String,
    /// Token issuer (`iss`). `None`: issuerless provider (`dev`, tests), whose `person` name
    /// is kept as-is.
    pub issuer: Option<String>,
    /// Verified email, lowercased, if present.
    pub email: Option<String>,
    /// Machine identity (machine token, `sub` = `mch_…`): only a service account of the directory matches it.
    pub machine: bool,
    /// Database secret record ID that minted this machine token, when applicable.
    pub secret_id: Option<String>,
}

/// Person identifier conforming to permission files.
pub fn is_person_id(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(x) if x.is_ascii_lowercase() || x.is_ascii_digit())
        && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || matches!(x, '.' | '_' | '-'))
        && !s.starts_with("agent-")
}

/// Longest name derived by [`person_id_from_email_local`] (the web app's `MAX_NAME`).
pub const MAX_DERIVED_PERSON_ID: usize = 64;

/// Name used when nothing usable is left of an email's local part (the web app's default).
pub const FALLBACK_PERSON_ID: &str = "member";

/// Readable person identifier derived from the local part of a verified email, already
/// lowercased. Always satisfies [`is_person_id`], so every address an issuer verifies gets a
/// name (issue #187: `jdoe2+qa` used to be refused).
///
/// Same rule as the web app's `personIdFromEmail`, checked on both
/// sides against `person_id_vectors.json`: every run of characters outside `[a-z0-9._-]` becomes
/// `-`, leading `.`, `_` and `-` are dropped, the result is cut to 64 characters, and it is
/// [`FALLBACK_PERSON_ID`] when empty or when it would start with `agent-`. A valid identifier of
/// at most 64 characters is returned unchanged, so existing names keep working.
///
/// The name is not unique (`a+b` and `a-b` both give `a-b`), and it never grants anything on its
/// own: an issuer-bound identity gets its rights from the directory entry matching its (`iss`,
/// `sub`) pair or its exact verified email. The derived name only feeds logs and the guard that
/// refuses an unlisted account whose name belongs to someone else.
pub fn person_id_from_email_local(local: &str) -> String {
    let mut out = String::with_capacity(local.len());
    let mut in_run = false;
    for c in local.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') {
            out.push(c);
            in_run = false;
        } else if !in_run {
            out.push('-');
            in_run = true;
        }
    }
    let mut name: String = out
        .trim_start_matches(['.', '_', '-'])
        .chars()
        .take(MAX_DERIVED_PERSON_ID)
        .collect();
    if name.is_empty() || name.starts_with("agent-") {
        name = FALLBACK_PERSON_ID.to_string();
    }
    name
}

/// Valid external subject: non-empty, at most 255 bytes, no control characters.
pub fn is_external_subject(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && !s.chars().any(char::is_control)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Person(AuthenticatedIdentity),
    /// → 401 + `WWW-Authenticate`; reason logged only.
    Refused(String),
    /// → 503 without `WWW-Authenticate`.
    Unavailable(String),
}

/// The served repository.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TenantContext {
    /// Workspace identifier. `^[a-z0-9][a-z0-9-]{0,63}$`. `default` in single-tenant mode,
    /// UUID in SaaS. Cache key and directory name.
    pub id: String,
    /// Repository path at josh and upstream, without `.git`.
    pub repo: String,
    /// Single served branch. Validated by [`valid_branch`](crate::valid_branch).
    pub branch: String,
}

impl TenantContext {
    /// Validated default branch at the tenant/session boundary. The field remains named
    /// `branch` for compatibility with the client-credentials migration and defaults to `main`
    /// in deployed single-tenant configurations.
    pub fn default_branch(&self) -> &str {
        &self.branch
    }

    /// Key for all core caches: `<id>\0<repo>`.
    pub fn cache_key(&self) -> RepoKey {
        RepoKey(Arc::from(format!("{}\u{0}{}", self.id, self.repo)))
    }
}

/// Valid workspace identifier (cache key and directory name).
pub fn valid_tenant_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepoKey(Arc<str>);

impl RepoKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Prepared upstream access, opaque to the core.
#[derive(Clone, Default)]
pub struct UpstreamAccess {
    /// Complete `Authorization` header value josh will send upstream. `None`: unauthenticated.
    pub authorization: Option<String>,
}

impl std::fmt::Debug for UpstreamAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = if self.authorization.is_some() {
            "<present>"
        } else {
            "<absent>"
        };
        write!(f, "UpstreamAccess {{ authorization: {state} }}")
    }
}

pub struct Resolution {
    pub tenant: TenantContext,
    pub upstream: UpstreamAccess,
}

#[derive(Debug)]
pub enum TenantError {
    /// → uniform 404.
    Unknown,
    /// → 503; reason logged only.
    Unavailable(String),
}

/// Discovery document (`/.well-known/oauth-protected-resource`): tells the `gfct` CLI
/// where to authenticate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtectedResourceMetadata {
    pub resource: String,
    pub authorization_servers: Vec<String>,
    pub gitfacet_cli_client_id: Option<String>,
    pub gitfacet_cli_client_secret: Option<String>,
    /// Client credentials token endpoint for service accounts (`GITFACET_TOKEN_ENDPOINT`).
    pub gitfacet_token_endpoint: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoshOp {
    /// Clone, fetch, reading rules.
    Read,
    /// Push.
    Write,
}

/// josh returned 401 or 403: upstream refused the supplied credentials. The gateway returns 502
/// (never 401: `git` would erase the user's token) and calls `tenants.upstream_denied`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpstreamDenied(pub u16);

impl std::fmt::Display for UpstreamDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "upstream refused access (josh returned {})", self.0)
    }
}

impl std::error::Error for UpstreamDenied {}

#[derive(Debug)]
pub enum JoshError {
    /// → 503 + `Retry-After: 5`.
    Busy,
    /// → 503.
    Unavailable(String),
}

/// Lease on a ready josh instance. While held: no process stop, no directory deletion,
/// and (for `Write`) no packfile repack.
pub struct JoshLease {
    /// E.g. `http://127.0.0.1:18003`, without trailing `/`.
    pub base_url: String,
    /// Hardening state of THIS josh process (unknown, verified, unsafe).
    pub hardening: Arc<AtomicU8>,
    op: Option<OpGuard>,
    release: Option<Box<dyn FnOnce() + Send + Sync>>,
}

impl JoshLease {
    pub fn new(base_url: String, hardening: Arc<AtomicU8>) -> Self {
        JoshLease {
            base_url: base_url.trim_end_matches('/').to_string(),
            hardening,
            op: None,
            release: None,
        }
    }

    pub fn with_op(mut self, guard: OpGuard) -> Self {
        self.op = Some(guard);
        self
    }

    pub fn on_release(mut self, f: Box<dyn FnOnce() + Send + Sync>) -> Self {
        self.release = Some(f);
        self
    }
}

impl Drop for JoshLease {
    fn drop(&mut self) {
        // First drop the op guard (operation finished, pack count updated), then release
        // the process.
        drop(self.op.take());
        if let Some(f) = self.release.take() {
            f();
        }
    }
}

impl std::fmt::Debug for JoshLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JoshLease")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

/// Everything needed to talk to josh about a repository during a request.
#[derive(Debug)]
pub struct RepoSession {
    pub tenant: TenantContext,
    pub upstream: UpstreamAccess,
    pub josh: JoshLease,
}

impl RepoSession {
    /// Creates a session for the native facet engine. The legacy lease field remains populated
    /// for compatibility with policy implementations that still inspect it on write paths.
    pub fn native(tenant: TenantContext, upstream: UpstreamAccess, upstream_base: String) -> Self {
        Self {
            tenant,
            upstream,
            josh: JoshLease::new(upstream_base, Arc::default()),
        }
    }

    /// Base URL associated with this session, normalized without a trailing slash.
    pub fn base_url(&self) -> &str {
        &self.josh.base_url
    }

    /// `{base}/{repo}.git`
    pub fn repo_url(&self) -> String {
        format!("{}/{}.git", self.base_url(), self.tenant.repo)
    }
    /// `{base}/{repo}.git@{head}{filter}.git`
    pub fn pinned_url(&self, head: &str, filter: &str) -> String {
        format!(
            "{}/{}.git@{}{}.git",
            self.josh.base_url, self.tenant.repo, head, filter
        )
    }
    /// `{base}/~/graphql/{repo}.git`
    pub fn graphql_url(&self) -> String {
        format!("{}/~/graphql/{}.git", self.josh.base_url, self.tenant.repo)
    }
    pub fn cache_key(&self) -> RepoKey {
        self.tenant.cache_key()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_path_accepts_ordinary_paths() {
        for ok in [
            "acme/company-brain",
            "private/depot",
            "a",
            "a/b/c/d",
            "Org.Name/repo_1",
            "x/.hidden",
            "x/a..b",
        ] {
            let p = RepoPath::parse(ok).unwrap_or_else(|| panic!("{ok}"));
            assert_eq!(p.as_str(), ok);
        }
        assert_eq!(
            RepoPath::parse("acme/brain")
                .unwrap()
                .segments()
                .collect::<Vec<_>>(),
            vec!["acme", "brain"]
        );
        let long = format!("{}/{}", "a".repeat(100), "b".repeat(100));
        assert!(RepoPath::parse(&long).is_some());
    }

    #[test]
    fn repo_path_refuses_every_forbidden_form() {
        let seg101 = "a".repeat(101);
        let too_long = ["a".repeat(100), "b".repeat(100), "c".repeat(60)].join("/");
        assert!(too_long.len() > 255);
        let bad = [
            "",
            "a/b@c",
            "a@0123/b",
            "a:b",
            "a/b:/x",
            "a/~/graphql",
            "~",
            "a%2fb",
            "a/%2e%2e",
            "a/..",
            "../a",
            "a/.",
            ".",
            "a//b",
            "/a",
            "a/",
            "a/b.git",
            "a.git/b",
            "a/b/c/d/e",
            "a/-b",
            "-a",
            "a b",
            "a\\b",
            "a\tb",
            "a\u{0}b",
            "\u{00e9}/b",
            "a/b\r\nX: 1",
            seg101.as_str(),
            too_long.as_str(),
        ];
        for b in bad {
            assert!(RepoPath::parse(b).is_none(), "{b:?} accepted");
        }
    }

    #[test]
    fn git_path_split() {
        let (p, s) = parse_git_path("/acme/brain.git/info/refs").unwrap();
        assert_eq!((p.as_str(), s), ("acme/brain", "/info/refs"));
        let (p, s) = parse_git_path("/a.git/git-upload-pack").unwrap();
        assert_eq!((p.as_str(), s), ("a", "/git-upload-pack"));
        assert!(parse_git_path("/a.git/git-receive-pack").is_some());
        for bad in [
            "/private/depot.git%2finfo/refs",
            "/private%2fdepot.git/info/refs",
            "/private/depot.git/./info/refs",
            "//private/depot.git/info/refs",
            "/private/depot.git/info/refs/",
            "/private/depot.git@abc:/.git/info/refs",
            "/private/depot.git:/rh.git/info/refs",
            "/private/depot/info/refs",
            "/private/depot.git/info/lfs",
            "/private/depot.git/HEAD",
            "/.git/info/refs",
            "private/depot.git/info/refs",
        ] {
            assert!(parse_git_path(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn cache_keys_separate_tenants() {
        let a = TenantContext {
            id: "a".into(),
            repo: "x/y".into(),
            branch: "main".into(),
        };
        let mut b = a.clone();
        b.id = "b".into();
        assert_ne!(a.cache_key(), b.cache_key());
        assert_eq!(a.cache_key().as_str(), "a\u{0}x/y");
    }

    #[test]
    fn tenant_ids() {
        assert!(valid_tenant_id("default"));
        assert!(valid_tenant_id("0b7c-12"));
        assert!(!valid_tenant_id(""));
        assert!(!valid_tenant_id("-a"));
        assert!(!valid_tenant_id("A"));
        assert!(!valid_tenant_id("a/b"));
        assert!(!valid_tenant_id(&"a".repeat(65)));
    }

    #[test]
    fn upstream_access_debug_never_prints_the_value() {
        let a = UpstreamAccess {
            authorization: Some("Basic c2VjcmV0".into()),
        };
        let s = format!("{a:?}");
        assert!(!s.contains("c2VjcmV0") && s.contains("present"), "{s}");
        assert!(format!("{:?}", UpstreamAccess::default()).contains("absent"));
    }

    #[test]
    fn session_urls() {
        let s = RepoSession {
            tenant: TenantContext {
                id: "default".into(),
                repo: "o/r".into(),
                branch: "main".into(),
            },
            upstream: UpstreamAccess::default(),
            josh: JoshLease::new("http://j:8000/".into(), Arc::default()),
        };
        assert_eq!(s.repo_url(), "http://j:8000/o/r.git");
        assert_eq!(
            s.pinned_url("abc", ":/x"),
            "http://j:8000/o/r.git@abc:/x.git"
        );
        assert_eq!(s.graphql_url(), "http://j:8000/~/graphql/o/r.git");
    }

    #[test]
    fn lease_release_runs_once_on_drop() {
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n2 = n.clone();
        let lease =
            JoshLease::new("http://j".into(), Arc::default()).on_release(Box::new(move || {
                n2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }));
        drop(lease);
        assert_eq!(n.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn person_and_subject() {
        assert!(is_person_id("alice"));
        assert!(!is_person_id("agent-x"));
        assert!(is_external_subject("user_2abc"));
        assert!(!is_external_subject(""));
        assert!(!is_external_subject("a\nb"));
        assert!(!is_external_subject(&"x".repeat(256)));
    }

    /// Shared with the web app's tests: both sides derive the same name.
    #[test]
    fn person_id_from_email_matches_the_shared_vectors() {
        let doc: serde_json::Value =
            serde_json::from_str(include_str!("person_id_vectors.json")).unwrap();
        let cases = doc["cases"].as_array().unwrap();
        assert!(cases.len() > 20);
        for case in cases {
            let email = case["email"].as_str().unwrap().trim().to_lowercase();
            let (local, _) = email.split_once('@').unwrap();
            let name = person_id_from_email_local(local);
            assert_eq!(name, case["name"].as_str().unwrap(), "{email}");
            assert!(is_person_id(&name), "{email} → {name}");
            assert!(name.len() <= MAX_DERIVED_PERSON_ID, "{email}");
        }
    }

    #[test]
    fn person_id_from_email_keeps_valid_names_and_always_gives_one() {
        for valid in ["alice", "j.dupont-2", "a-", "0", "x_y.z", "agent"] {
            assert_eq!(person_id_from_email_local(valid), valid);
        }
        for raw in [
            "", "+", "agent-", "agent-ci", "-agent-x", "é", "a b\tc", "\u{0}x",
        ] {
            let name = person_id_from_email_local(raw);
            assert!(is_person_id(&name), "{raw:?} → {name}");
        }
    }
}
