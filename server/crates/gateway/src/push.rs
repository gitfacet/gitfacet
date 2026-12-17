//! Native push route placeholder for Wave 2A.
use crate::proxy::{text, App};
use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use gitacl_core::{
    AuthenticatedIdentity, FacetStore, IdentityProvider, PolicyStore, RepoSession, TenantResolver,
};
#[allow(dead_code)]
pub(crate) const KEEPALIVE: &[u8] = b"0000";
pub async fn receive_advertise<T, I, P, F>(
    _app: &App<T, I, P, F>,
    _s: &RepoSession,
    _i: &AuthenticatedIdentity,
) -> Response<Body>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    F: FacetStore + 'static,
{
    text(
        StatusCode::NOT_IMPLEMENTED,
        "git-acl: native pushes are not enabled yet",
    )
}
pub async fn receive<T, I, P, F>(
    _app: &App<T, I, P, F>,
    _s: RepoSession,
    _i: AuthenticatedIdentity,
    _r: Request<Body>,
) -> Response<Body>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    F: FacetStore + 'static,
{
    text(
        StatusCode::NOT_IMPLEMENTED,
        "git-acl: native pushes are not enabled yet",
    )
}
