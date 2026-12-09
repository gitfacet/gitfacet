//! Compilation de l'ACL en filtre Josh pour un utilisateur (docs/permissions-spec.md §6).
//!
//! Seuls les `.permissions` et `.org/` sont nécessaires, pas la liste des fichiers :
//! la visibilité d'un chemin ne dépend que du `.permissions` le plus proche et des
//! entrées `files:`. Les règles appliquent l'ACL de `HEAD` à tout l'historique
//! (comportement `history_on_grant: full`, cf. docs/plan-passerelle-fetch.md §4).

use std::collections::BTreeMap;

use crate::model::Acl;
use crate::resolve::parent_dir;

/// Filtre qui sélectionne uniquement les règles : utilisé par la passerelle pour charger l'ACL.
pub const ACL_FILTER: &str = ":[::**/.permissions,::.org/]";

/// Filtre identité de Josh (tout le dépôt).
pub const ALL: &str = ":/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// Un chemin de règle contient un caractère qu'on ne sait pas écrire dans un filtre.
    UnsafePath(String),
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompileError::UnsafePath(p) => {
                write!(f, "chemin non représentable dans un filtre Josh : {p:?}")
            }
        }
    }
}

impl std::error::Error for CompileError {}

/// Un élément de la composition : un dossier ou un fichier inclus, avec ses exclusions.
struct Item {
    /// `""` pour la racine, `d/` pour un dossier, `d/f` pour un fichier.
    include: String,
    excludes: Vec<String>,
}

/// On refuse plutôt que d'échapper : un échappement raté pourrait élargir la vue.
fn check(path: &str) -> Result<(), CompileError> {
    let ok = path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'));
    if ok && !path.split('/').any(|s| s == "." || s == "..") {
        Ok(())
    } else {
        Err(CompileError::UnsafePath(path.to_string()))
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

impl Acl {
    /// Dossiers à `.permissions` dont le plus proche ancêtre à `.permissions` est `dir`.
    fn rule_children(&self) -> BTreeMap<&str, Vec<&str>> {
        let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for dir in self.perms.keys().filter(|d| !d.is_empty()) {
            let mut p = parent_dir(dir);
            while !p.is_empty() && !self.perms.contains_key(p) {
                p = parent_dir(p);
            }
            children.entry(p).or_default().push(dir);
        }
        children
    }

    /// Filtre Josh de la vue de `user`. `Ok(None)` : l'utilisateur ne voit rien.
    pub fn compile(&self, user: &str) -> Result<Option<String>, CompileError> {
        if self.is_admin(user) {
            return Ok(Some(ALL.to_string()));
        }
        let children = self.rule_children();
        let mut items = Vec::new();
        self.walk(user, "", None, &children, &mut items)?;
        Ok(render(&items))
    }

    /// `open` : index de l'élément qui inclut déjà ce dossier, s'il est visible par héritage de vue.
    fn walk(
        &self,
        user: &str,
        dir: &str,
        open: Option<usize>,
        children: &BTreeMap<&str, Vec<&str>>,
        items: &mut Vec<Item>,
    ) -> Result<(), CompileError> {
        let visible = self.dir_role(user, dir).is_some();
        let cur = match (visible, open) {
            (true, Some(i)) => Some(i),
            (true, None) => {
                let include = if dir.is_empty() {
                    String::new()
                } else {
                    format!("{dir}/")
                };
                check(&include)?;
                items.push(Item {
                    include,
                    excludes: vec![],
                });
                Some(items.len() - 1)
            }
            (false, Some(i)) => {
                let path = format!("{dir}/");
                check(&path)?;
                items[i].excludes.push(path);
                None
            }
            (false, None) => None,
        };

        if let Some(p) = self.perms.get(dir) {
            for name in p.files.keys() {
                let path = join(dir, name);
                let file_visible = self.file_role(user, &path).is_some();
                match cur {
                    Some(i) if !file_visible => {
                        check(&path)?;
                        items[i].excludes.push(path);
                    }
                    None if file_visible => {
                        check(&path)?;
                        items.push(Item {
                            include: path,
                            excludes: vec![],
                        });
                    }
                    _ => {}
                }
            }
        }

        for child in children.get(dir).into_iter().flatten() {
            self.walk(user, child, cur, children, items)?;
        }
        Ok(())
    }
}

fn render(items: &[Item]) -> Option<String> {
    let parts: Vec<String> = items
        .iter()
        .map(|it| {
            let base = if it.include.is_empty() {
                ALL.to_string()
            } else {
                format!("::{}", it.include)
            };
            if it.excludes.is_empty() {
                base
            } else {
                let ex: Vec<String> = it.excludes.iter().map(|e| format!("::{e}")).collect();
                format!("{base}:exclude[{}]", ex.join(","))
            }
        })
        .collect();
    match parts.len() {
        0 => None,
        1 => parts.into_iter().next(),
        _ => Some(format!(":[{}]", parts.join(","))),
    }
}
