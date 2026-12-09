//! Règles d'accès git-acl : parsing des `.permissions` / `.org/`, résolution des rôles
//! et compilation en filtre Josh. Pur, sans I/O : la passerelle fournit les fichiers.

mod compile;
mod model;
mod parse;
mod resolve;

pub use compile::{CompileError, ACL_FILTER, ALL};
pub use model::{Acl, HistoryOnGrant, PermFile, PushMode, Role, Scope};
pub use parse::{is_valid_name, parse_permissions, permissions_dir, AclErrors};
pub use resolve::{base_name, parent_dir};
