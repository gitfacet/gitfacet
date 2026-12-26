//! What `gfct` shares with other GitFacet command-line tools: the credential store, sign-in, and
//! the client of the control-plane API. The commands themselves live in the binary.

pub mod api;
mod client_credentials;
pub mod credential;
pub mod login;
pub mod store;
#[cfg(test)]
mod test_env;
