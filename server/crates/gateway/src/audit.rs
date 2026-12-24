//! Audit event: who wrote to the upstream repository, and with what result.
//!
//! The author and committer of a pushed commit are rewritten with the authenticated identity
//! (`push/author.rs`). This event is the second, independent record of who wrote: it also covers
//! refused writes, deletions, tags and commits that were already upstream. It is the single
//! exception to the pseudonymised standard output (`log_id`): it names the person and the
//! repository on purpose. It never holds an e-mail field, a branch or tag name, a path, a message
//! or file content (`docs/observability.md`).
//!
//! The gateway only emits the event. Retention and immutability belong to the operator's log sink.

use acl::push_policy::Code;
use gitacl_core::{AuthenticatedIdentity, TenantContext};

pub(crate) struct Write<'a> {
    /// `push` for a branch, `tag_push` for a tag, `merge` for a pull request, `commit` and
    /// `onboarding` for the signed writes of the web app (`internal_repo.rs`).
    pub(crate) operation: &'static str,
    /// `merged`, `refused` or `pending` for a merge; `accepted`, `refused` or `unknown` otherwise.
    pub(crate) result: &'static str,
    pub(crate) tenant: &'a TenantContext,
    pub(crate) identity: &'a AuthenticatedIdentity,
    /// Name in the directory, the one the permissions were checked for. `None`: not listed.
    pub(crate) person: Option<&'a str>,
    /// `None`: a tag, or refused before the ref command was read.
    pub(crate) default_branch: Option<bool>,
    pub(crate) head_before: Option<&'a str>,
    /// Set only when the write is confirmed upstream.
    pub(crate) head_after: Option<&'a str>,
    /// Codes only: the type keeps a refusal's path and explanation out of the event.
    pub(crate) refusals: Vec<Code>,
}

impl Write<'_> {
    pub(crate) fn record(&self) {
        let mut codes: Vec<&str> = self.refusals.iter().map(|code| code.as_str()).collect();
        codes.sort_unstable();
        codes.dedup();
        tracing::info!(
            target: "gitfacet::audit",
            operation = self.operation,
            result = self.result,
            person = self.person,
            subject = self.identity.external_subject,
            tenant = self.tenant.id,
            repo = self.tenant.repo,
            default_branch = self.default_branch,
            head_before = self.head_before,
            head_after = self.head_after,
            refusal_codes = (!codes.is_empty()).then(|| codes.join(",")),
            "repository write"
        );
    }
}
