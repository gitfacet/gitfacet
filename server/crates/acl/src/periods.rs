//! Coupure dans le temps : filtre par périodes d'une identité, calculé sur l'historique des
//! états des droits de `main` (openspec/changes/mvp-phase-1/design.md, section 7).
//!
//! Règle : un chemin est visible dans un commit si l'identité a le droit de le lire dans
//! l'état des droits de ce commit **et** dans tous les états suivants jusqu'à la tête H.
//! Le calcul se fait par cellule (dossier à droits propres dans au moins un état, moins ses
//! sous-dossiers à droits propres ; ou fichier qui a une entrée `files:` dans au moins un état) :
//! tous les chemins d'une cellule ont le même rôle dans un état donné.
//!
//! Début de période d'une cellule : le plus ancien état G tel qu'elle est lisible dans tous les
//! états de G à H. Les bornes du filtre sont les débuts de période distincts, de la plus
//! ancienne à la plus récente ; chaque période garde les cellules dont le début est atteint.
//! Forme : `:~(history="no-splice")[:rev(<B1:F0,<B2:F1,…,_:Fk)]` (formes vérifiées par
//! `tests/phase0`, scénarios 06, 13, 14 et 21). Sans borne, le filtre simple de l'état de H.
//!
//! Non traité ici : les fichiers déplacés (D28), qui ajouteraient des bornes et des chemins
//! exclus ; et la vérification que l'historique est linéaire, faite par la passerelle.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use crate::compile::{render, CellTree, CompileError, Item, ALL};
use crate::model::Acl;

/// Longueur maximale d'un filtre par périodes, en octets. josh-proxy `r26.08.28` refuse une
/// adresse d'environ 73 000 octets et accepte 29 000 (banc e2e, 9/12/2026) ; au-delà de cette
/// limite, la vue de l'identité est indisponible (503), jamais élargie.
pub const MAX_FILTER_LEN: usize = 32 * 1024;

/// Un état des droits de l'historique de `main`.
#[derive(Debug, Clone)]
pub struct RightsState {
    /// Identifiant d'origine (40 caractères) du commit de `main` qui a produit cet état.
    pub commit: String,
    /// Règles de cet état ; `None` si ses fichiers de droits sont invalides.
    pub acl: Option<Arc<Acl>>,
}

/// Historique des états des droits de `main` jusqu'à la tête H, par le premier parent.
#[derive(Debug, Clone)]
pub struct RightsHistory {
    /// Du plus ancien au plus récent ; le dernier est l'état de H.
    pub states: Vec<RightsState>,
    /// Vrai si le premier état est celui du tout premier commit de `main`. Faux s'il existe des
    /// commits antérieurs sans droits (commit de migration) ou si l'historique lu a été tronqué :
    /// rien n'est alors visible avant le premier état lu (vue plus restreinte, jamais plus large).
    pub from_root: bool,
}

/// Filtre d'une identité et ses bornes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// Filtre josh complet.
    pub filter: String,
    /// Commits de `main` où commence une période, du plus ancien au plus récent (vide : filtre
    /// simple, sans coupure).
    pub bounds: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeriodError {
    /// Aucun état, ou l'état de la tête est invalide (la passerelle répond 503 avant).
    InvalidHead,
    /// Chemin qu'on ne sait pas écrire dans un filtre.
    Compile(CompileError),
    /// Filtre plus long que [`MAX_FILTER_LEN`].
    TooLong { len: usize, periods: usize },
}

impl std::fmt::Display for PeriodError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PeriodError::InvalidHead => write!(f, "état des droits de la tête absent ou invalide"),
            PeriodError::Compile(e) => write!(f, "{e}"),
            PeriodError::TooLong { len, periods } => write!(
                f,
                "filtre trop long : {len} octets pour {periods} périodes (limite {MAX_FILTER_LEN})"
            ),
        }
    }
}

impl std::error::Error for PeriodError {}

impl From<CompileError> for PeriodError {
    fn from(e: CompileError) -> Self {
        PeriodError::Compile(e)
    }
}

/// Début de période d'une cellule visible à H.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Start {
    /// Lisible depuis le premier commit de `main` : jamais coupée.
    Always,
    /// Lisible de l'état d'indice i jusqu'à H.
    At(usize),
}

impl RightsHistory {
    /// Historique d'un seul état, celui du premier commit (aucune coupure possible).
    pub fn single(commit: &str, acl: Arc<Acl>) -> Self {
        RightsHistory {
            states: vec![RightsState {
                commit: commit.to_string(),
                acl: Some(acl),
            }],
            from_root: true,
        }
    }

    /// Lisibilité d'un chemin dans chaque état. État invalide (D12) : lisible seulement s'il
    /// l'est dans l'état valide précédent et dans le suivant ; sans précédent valide, non.
    fn readable(&self, role: impl Fn(&Acl) -> bool) -> Vec<bool> {
        let direct: Vec<Option<bool>> = self
            .states
            .iter()
            .map(|s| s.acl.as_deref().map(&role))
            .collect();
        let n = direct.len();
        let mut next_valid = vec![None; n];
        let mut nv = None;
        for i in (0..n).rev() {
            if let Some(v) = direct[i] {
                nv = Some(v);
            }
            next_valid[i] = nv;
        }
        let mut prev = None;
        direct
            .iter()
            .enumerate()
            .map(|(i, d)| match d {
                Some(v) => {
                    prev = Some(*v);
                    *v
                }
                None => prev == Some(true) && next_valid[i] == Some(true),
            })
            .collect()
    }

    fn start(&self, readable: &[bool]) -> Option<Start> {
        if !*readable.last()? {
            return None;
        }
        let first = readable.iter().rposition(|r| !r).map_or(0, |i| i + 1);
        Some(if first == 0 && self.from_root {
            Start::Always
        } else {
            Start::At(first)
        })
    }

    /// Filtre de `user` à la tête. `Ok(None)` : rien de visible à la tête.
    pub fn view(&self, user: &str) -> Result<Option<View>, PeriodError> {
        let head = match self.states.last().and_then(|s| s.acl.as_deref()) {
            Some(acl) => acl,
            None => return Err(PeriodError::InvalidHead),
        };

        // Cellules : union des dossiers à droits propres et des entrées files: de tous les états.
        let mut dirs: BTreeSet<&str> = BTreeSet::new();
        let mut files: BTreeSet<(&str, &str)> = BTreeSet::new();
        for acl in self.states.iter().filter_map(|s| s.acl.as_deref()) {
            for (d, p) in &acl.perms {
                dirs.insert(d);
                for n in p.files.keys() {
                    files.insert((d, n));
                }
            }
        }
        let tree = CellTree::new(dirs, files);
        let (dir_cells, file_cells) = tree.cells();

        let dir_starts: Vec<(String, Option<Start>)> = dir_cells
            .into_iter()
            .map(|d| {
                let r = self.readable(|a| a.dir_role(user, &d).is_some());
                let s = self.start(&r);
                (d, s)
            })
            .collect();
        let file_starts: Vec<(String, Option<Start>)> = file_cells
            .into_iter()
            .map(|f| {
                let r = self.readable(|a| a.file_role(user, &f).is_some());
                let s = self.start(&r);
                (f, s)
            })
            .collect();

        let bounds: BTreeSet<usize> = dir_starts
            .iter()
            .chain(&file_starts)
            .filter_map(|(_, s)| match s {
                Some(Start::At(i)) => Some(*i),
                _ => None,
            })
            .collect();

        if bounds.is_empty() {
            // Aucune coupure : exactement le filtre d'aujourd'hui (mêmes identifiants de vue).
            return Ok(head.compile(user)?.map(|filter| View {
                filter,
                bounds: vec![],
            }));
        }
        if dir_starts
            .iter()
            .chain(&file_starts)
            .all(|(_, s)| s.is_none())
        {
            return Ok(None);
        }

        let dir_starts: HashMap<String, Option<Start>> = dir_starts.into_iter().collect();
        let file_starts: HashMap<String, Option<Start>> = file_starts.into_iter().collect();
        let lookup =
            |cells: &HashMap<String, Option<Start>>, path: &str| cells.get(path).copied().flatten();
        // Période p : visible si le début est `Always`, ou un état d'indice < seuil.
        let period = |limit: Option<usize>| -> Result<String, CompileError> {
            let keep = |s: Option<Start>| match (s, limit) {
                (Some(Start::Always), _) => true,
                (Some(Start::At(i)), Some(l)) => i < l,
                (Some(Start::At(_)), None) => true,
                (None, _) => false,
            };
            let items = tree.items(&|d| keep(lookup(&dir_starts, d)), &|f| {
                keep(lookup(&file_starts, f))
            })?;
            Ok(render_rev(&items))
        };

        let bounds: Vec<usize> = bounds.into_iter().collect();
        let mut parts = Vec::with_capacity(bounds.len() + 1);
        for &b in &bounds {
            // Commits antérieurs à l'état b : cellules dont le début est antérieur à b.
            parts.push(format!("<{}:{}", self.states[b].commit, period(Some(b))?));
        }
        parts.push(format!("_:{}", period(None)?));
        let filter = format!(":~(history=\"no-splice\")[:rev({})]", parts.join(","));
        if filter.len() > MAX_FILTER_LEN {
            return Err(PeriodError::TooLong {
                len: filter.len(),
                periods: parts.len(),
            });
        }
        Ok(Some(View {
            filter,
            bounds: bounds
                .iter()
                .map(|&b| self.states[b].commit.clone())
                .collect(),
        }))
    }
}

/// Une période à l'intérieur de `:rev(…)` : la même expression que le filtre simple, écrite
/// sans son deux-points de tête (`nop`, `exclude[…]`, `[…]`, `empty`).
fn render_rev(items: &[Item]) -> String {
    match items {
        [] => "empty".to_string(),
        [only] if only.include.is_empty() => {
            if only.excludes.is_empty() {
                "nop".to_string()
            } else {
                let ex: Vec<String> = only.excludes.iter().map(|e| format!("::{e}")).collect();
                format!("exclude[{}]", ex.join(","))
            }
        }
        _ => {
            let simple = render(items).unwrap_or_default();
            // `render` donne `:[a,b]` pour plusieurs éléments, `::d/…` ou `:/…` pour un seul.
            if items.len() > 1 {
                simple[1..].to_string()
            } else if simple == ALL {
                "nop".to_string()
            } else {
                format!("[{simple}]")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADMINS: &str = "version: 1\nadmins:\n  - etienne\n";

    /// État des droits à partir de (chemin, contenu) ; groupes `rh` et `dev` en texte libre.
    fn state(commit: &str, files: &[(&str, &str)]) -> RightsState {
        let mut all: Vec<(&str, &str)> = vec![(".org/admins.yaml", ADMINS)];
        all.extend_from_slice(files);
        RightsState {
            commit: commit.to_string(),
            acl: Some(Arc::new(Acl::from_files(all).unwrap())),
        }
    }
    fn invalid(commit: &str) -> RightsState {
        RightsState {
            commit: commit.to_string(),
            acl: None,
        }
    }
    fn hist(states: Vec<RightsState>) -> RightsHistory {
        RightsHistory {
            states,
            from_root: true,
        }
    }
    fn c(n: u8) -> String {
        format!("{:040x}", n)
    }
    fn view(h: &RightsHistory, u: &str) -> Option<View> {
        h.view(u).unwrap()
    }
    fn filter(h: &RightsHistory, u: &str) -> String {
        view(h, u).map(|v| v.filter).unwrap_or_else(|| "-".into())
    }
    fn nsp(inner: &str) -> String {
        format!(":~(history=\"no-splice\")[:rev({inner})]")
    }

    const ROOT_ALL: &str = "version: 2\ngrants:\n  \"@all\": read\n";
    const GROUP_ALL: &str = "version: 1\nmembers:\n  - alice\n  - bob\n  - claire\n";
    const DIR_CLOSED: &str = "version: 2\ninherit: false\ngrants:\n  \"@rh-directors\": admin\n";
    const DIR_CLAIRE: &str =
        "version: 2\ninherit: false\ngrants:\n  \"@rh-directors\": admin\n  claire: read\n";
    const RHD: &str = "version: 1\nmembers:\n  - carole\n";
    const RHD_CLAIRE: &str = "version: 1\nmembers:\n  - carole\n  - claire\n";

    /// Racine ouverte à @all, rh/direction/ fermé ; `dir` est son .permissions, `rhd` le groupe.
    fn base(commit: u8, dir: &str, rhd: &str) -> RightsState {
        state(
            &c(commit),
            &[
                (".org/groups/all.yaml", GROUP_ALL),
                (".org/groups/rh-directors.yaml", rhd),
                (".permissions", ROOT_ALL),
                ("rh/direction/.permissions", dir),
            ],
        )
    }

    #[test]
    fn simple_grant_cuts_history_at_the_grant() {
        let h = hist(vec![base(1, DIR_CLOSED, RHD), base(2, DIR_CLAIRE, RHD)]);
        let v = view(&h, "claire").unwrap();
        assert_eq!(v.bounds, vec![c(2)]);
        assert_eq!(
            v.filter,
            nsp(&format!("<{}:exclude[::rh/direction/],_:nop", c(2)))
        );
    }

    #[test]
    fn grant_by_group_membership() {
        let h = hist(vec![
            base(1, DIR_CLOSED, RHD),
            base(2, DIR_CLOSED, RHD_CLAIRE),
        ]);
        assert_eq!(
            filter(&h, "claire"),
            nsp(&format!("<{}:exclude[::rh/direction/],_:nop", c(2)))
        );
        // carole, déjà membre (hors @all) : rien ne change pour elle.
        assert_eq!(filter(&h, "carole"), "::rh/direction/");
    }

    #[test]
    fn grant_then_restriction_hides_everything() {
        let h = hist(vec![
            base(1, DIR_CLOSED, RHD),
            base(2, DIR_CLAIRE, RHD),
            base(3, DIR_CLOSED, RHD),
        ]);
        // Restriction : appliquée à tout l'historique, filtre simple sans borne.
        assert_eq!(filter(&h, "claire"), ":/:exclude[::rh/direction/]");
        assert!(view(&h, "claire").unwrap().bounds.is_empty());
    }

    #[test]
    fn grant_restriction_grant_shows_last_period_only() {
        let h = hist(vec![
            base(1, DIR_CLOSED, RHD),
            base(2, DIR_CLAIRE, RHD),
            base(3, DIR_CLOSED, RHD),
            base(4, DIR_CLAIRE, RHD),
        ]);
        assert_eq!(
            filter(&h, "claire"),
            nsp(&format!("<{}:exclude[::rh/direction/],_:nop", c(4)))
        );
    }

    #[test]
    fn two_folders_granted_at_different_commits_oldest_bound_first() {
        let rh = "version: 2\ninherit: false\ngrants:\n  carole: read\n";
        let rh_b = "version: 2\ninherit: false\ngrants:\n  carole: read\n  bob: read\n";
        let dev = "version: 2\ninherit: false\ngrants:\n  alice: read\n";
        let dev_b = "version: 2\ninherit: false\ngrants:\n  alice: read\n  bob: read\n";
        let s = |n, rh, dev| {
            state(
                &c(n),
                &[
                    (".org/groups/all.yaml", GROUP_ALL),
                    (".permissions", ROOT_ALL),
                    ("rh/.permissions", rh),
                    ("dev/.permissions", dev),
                ],
            )
        };
        // dev/ accordé à bob au commit 2, rh/ au commit 3.
        let h = hist(vec![s(1, rh, dev), s(2, rh, dev_b), s(3, rh_b, dev_b)]);
        let v = view(&h, "bob").unwrap();
        assert_eq!(v.bounds, vec![c(2), c(3)]);
        assert_eq!(
            v.filter,
            nsp(&format!(
                "<{}:exclude[::dev/,::rh/],<{}:exclude[::rh/],_:nop",
                c(2),
                c(3)
            ))
        );
        // Ordre inverse : rh/ au commit 2, dev/ au commit 3. Bornes toujours de la plus
        // ancienne à la plus récente, chaque période cumule les restrictions.
        let h = hist(vec![s(1, rh, dev), s(2, rh_b, dev), s(3, rh_b, dev_b)]);
        assert_eq!(
            filter(&h, "bob"),
            nsp(&format!(
                "<{}:exclude[::dev/,::rh/],<{}:exclude[::dev/],_:nop",
                c(2),
                c(3)
            ))
        );
    }

    #[test]
    fn grant_without_root_access_uses_composition() {
        // bob hors @all : company-brain/ depuis toujours, dev/ accordé au commit 2.
        let cb = "version: 2\ngrants:\n  bob: write\n";
        let dev = "version: 2\ngrants:\n  alice: write\n";
        let dev_b = "version: 2\ngrants:\n  alice: write\n  bob: write\n";
        let s = |n, dev| {
            state(
                &c(n),
                &[
                    (".org/groups/all.yaml", "version: 1\nmembers:\n  - alice\n"),
                    (".permissions", ROOT_ALL),
                    ("company-brain/.permissions", cb),
                    ("dev/.permissions", dev),
                ],
            )
        };
        let h = hist(vec![s(1, dev), s(2, dev_b)]);
        assert_eq!(
            filter(&h, "bob"),
            nsp(&format!(
                "<{}:[::company-brain/],_:[::company-brain/,::dev/]",
                c(2)
            ))
        );
        // Premier droit : rien avant (période vide).
        let h = hist(vec![
            state(
                &c(1),
                &[
                    (".permissions", ROOT_ALL),
                    (".org/groups/all.yaml", "version: 1\nmembers:\n  - alice\n"),
                ],
            ),
            s(2, dev_b),
        ]);
        // Aucun droit au commit 1 ; company-brain/ et dev/ au commit 2.
        assert_eq!(
            filter(&h, "bob"),
            nsp(&format!("<{}:empty,_:[::company-brain/,::dev/]", c(2)))
        );
    }

    #[test]
    fn person_without_change_keeps_the_simple_filter() {
        let h = hist(vec![base(1, DIR_CLOSED, RHD), base(2, DIR_CLAIRE, RHD)]);
        // alice ne lit pas rh/direction/ ; rien n'a changé pour elle.
        let at_head = h.states[1].acl.as_ref().unwrap().compile("alice").unwrap();
        assert_eq!(filter(&h, "alice"), at_head.unwrap());
        assert_eq!(filter(&h, "alice"), ":/:exclude[::rh/direction/]");
        assert_eq!(filter(&h, "etienne"), ":/");
        assert_eq!(filter(&h, "mallory"), "-");
    }

    #[test]
    fn change_for_someone_else_does_not_change_my_filter() {
        let one = hist(vec![base(1, DIR_CLOSED, RHD)]);
        let more = hist(vec![
            base(1, DIR_CLOSED, RHD),
            base(2, DIR_CLAIRE, RHD),
            base(3, DIR_CLOSED, RHD_CLAIRE),
        ]);
        for u in ["alice", "bob", "carole", "etienne", "mallory"] {
            assert_eq!(one.view(u), more.view(u), "{u}");
        }
        // claire, elle, a une borne au commit 2 (lisible de 2 à 3, par deux voies).
        assert_eq!(view(&more, "claire").unwrap().bounds, vec![c(2)]);
    }

    #[test]
    fn new_permissions_file_for_others_keeps_my_filter() {
        // Un nouveau dossier fermé que bob ne lit pas : son filtre gagne une exclusion
        // (comme aujourd'hui), sans borne.
        let mut s2 = base(2, DIR_CLOSED, RHD);
        s2 = state(
            &s2.commit,
            &[
                (".org/groups/all.yaml", GROUP_ALL),
                (".org/groups/rh-directors.yaml", RHD),
                (".permissions", ROOT_ALL),
                ("rh/direction/.permissions", DIR_CLOSED),
                ("juridique/.permissions", DIR_CLOSED),
            ],
        );
        let h = hist(vec![base(1, DIR_CLOSED, RHD), s2]);
        let v = view(&h, "bob").unwrap();
        assert!(v.bounds.is_empty());
        assert_eq!(v.filter, ":/:exclude[::juridique/,::rh/direction/]");
    }

    #[test]
    fn folder_opened_by_removing_its_permissions_file() {
        // rh/direction/.permissions supprimé au commit 2 : visible à partir de 2 seulement,
        // même si le dossier n'a plus de .permissions à la tête (cellule de l'historique).
        let s2 = state(
            &c(2),
            &[
                (".org/groups/all.yaml", GROUP_ALL),
                (".org/groups/rh-directors.yaml", RHD),
                (".permissions", ROOT_ALL),
            ],
        );
        let h = hist(vec![base(1, DIR_CLOSED, RHD), s2]);
        assert_eq!(
            filter(&h, "claire"),
            nsp(&format!("<{}:exclude[::rh/direction/],_:nop", c(2)))
        );
    }

    #[test]
    fn file_entry_granted_later() {
        let rh = "version: 2\ngrants:\n  \"@all\": read\nfiles:\n  grille.md:\n    inherit: false\n    grants:\n      carole: read\n";
        let rh_c = "version: 2\ngrants:\n  \"@all\": read\nfiles:\n  grille.md:\n    inherit: false\n    grants:\n      carole: read\n      claire: read\n";
        let s = |n, rh| {
            state(
                &c(n),
                &[
                    (".org/groups/all.yaml", GROUP_ALL),
                    (".permissions", ROOT_ALL),
                    ("rh/.permissions", rh),
                ],
            )
        };
        let h = hist(vec![s(1, rh), s(2, rh_c)]);
        assert_eq!(
            filter(&h, "claire"),
            nsp(&format!("<{}:exclude[::rh/grille.md],_:nop", c(2)))
        );
        assert_eq!(filter(&h, "alice"), ":/:exclude[::rh/grille.md]");
    }

    #[test]
    fn invalid_state_in_the_middle_is_transparent() {
        // Lisible avant et après l'état invalide : pas de coupure (D12).
        let h = hist(vec![
            base(1, DIR_CLAIRE, RHD),
            invalid(&c(2)),
            base(3, DIR_CLAIRE, RHD),
        ]);
        assert_eq!(filter(&h, "claire"), ":/");
        // Lisible seulement après : coupure à l'état suivant, pas à l'état invalide.
        let h = hist(vec![
            base(1, DIR_CLOSED, RHD),
            invalid(&c(2)),
            base(3, DIR_CLAIRE, RHD),
        ]);
        assert_eq!(view(&h, "claire").unwrap().bounds, vec![c(3)]);
        // Premier état invalide : aucun droit avant l'état valide suivant.
        let h = hist(vec![invalid(&c(1)), base(2, DIR_CLAIRE, RHD)]);
        assert_eq!(view(&h, "claire").unwrap().bounds, vec![c(2)]);
        assert_eq!(filter(&h, "claire"), nsp(&format!("<{}:empty,_:nop", c(2))));
    }

    #[test]
    fn invalid_head_is_an_error() {
        let h = hist(vec![base(1, DIR_CLAIRE, RHD), invalid(&c(2))]);
        assert_eq!(h.view("claire"), Err(PeriodError::InvalidHead));
        assert_eq!(hist(vec![]).view("claire"), Err(PeriodError::InvalidHead));
    }

    #[test]
    fn history_not_from_root_cuts_everyone_at_the_first_state() {
        // Commit de migration, ou historique tronqué : rien d'antérieur au premier état lu.
        let h = RightsHistory {
            states: vec![base(5, DIR_CLOSED, RHD), base(6, DIR_CLAIRE, RHD)],
            from_root: false,
        };
        assert_eq!(
            filter(&h, "alice"),
            nsp(&format!("<{}:empty,_:exclude[::rh/direction/]", c(5)))
        );
        assert_eq!(
            filter(&h, "claire"),
            nsp(&format!(
                "<{}:empty,<{}:exclude[::rh/direction/],_:nop",
                c(5),
                c(6)
            ))
        );
        assert_eq!(
            filter(&h, "etienne"),
            nsp(&format!("<{}:empty,_:nop", c(5)))
        );
    }

    #[test]
    fn admin_since_later_commit() {
        let s = |n, admins: &str| RightsState {
            commit: c(n),
            acl: Some(Arc::new(
                Acl::from_files([
                    (".org/admins.yaml", admins),
                    (".org/groups/all.yaml", GROUP_ALL),
                    (".permissions", ROOT_ALL),
                    ("rh/direction/.permissions", DIR_CLOSED),
                    (".org/groups/rh-directors.yaml", RHD),
                ])
                .unwrap(),
            )),
        };
        let h = hist(vec![
            s(1, "version: 1\nadmins:\n  - etienne\n"),
            s(2, "version: 1\nadmins:\n  - etienne\n  - alice\n"),
        ]);
        assert_eq!(
            filter(&h, "alice"),
            nsp(&format!("<{}:exclude[::rh/direction/],_:nop", c(2)))
        );
    }

    #[test]
    fn too_many_periods_fail_closed() {
        // Un dossier accordé à bob par commit : autant de bornes que de dossiers.
        let n = 400u16;
        let mut states = Vec::new();
        let mut files: Vec<(String, String)> = vec![
            (".org/admins.yaml".into(), ADMINS.into()),
            (
                ".permissions".into(),
                "version: 2\ngrants:\n  alice: read\n".into(),
            ),
        ];
        for i in 0..n {
            files.push((
                format!("dossier-avec-un-nom-assez-long-{i:04}/.permissions"),
                "version: 2\ngrants:\n  alice: read\n".into(),
            ));
        }
        let mk = |files: &Vec<(String, String)>, k: u16| RightsState {
            commit: format!("{:040x}", k as u32 + 1),
            acl: Some(Arc::new(
                Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap(),
            )),
        };
        states.push(mk(&files, 0));
        for i in 0..n {
            let p = format!("dossier-avec-un-nom-assez-long-{i:04}/.permissions");
            let e = files.iter_mut().find(|(q, _)| *q == p).unwrap();
            e.1 = "version: 2\ngrants:\n  alice: read\n  bob: read\n".into();
            states.push(mk(&files, i + 1));
        }
        let h = hist(states);
        match h.view("bob") {
            Err(PeriodError::TooLong { len, periods }) => {
                assert!(len > MAX_FILTER_LEN);
                assert_eq!(periods, n as usize + 1);
            }
            other => panic!("attendu TooLong, obtenu {other:?}"),
        }
        // alice, sans changement, garde son filtre simple.
        assert_eq!(filter(&h, "alice"), ":/");
    }

    #[test]
    fn unsafe_path_in_history_fails_closed() {
        let s1 = state(
            &c(1),
            &[
                (".permissions", "version: 2\ngrants:\n  bob: read\n"),
                (
                    "a b/.permissions",
                    "version: 2\ninherit: false\ngrants:\n  carl: read\n",
                ),
            ],
        );
        let s2 = state(
            &c(2),
            &[(".permissions", "version: 2\ngrants:\n  bob: read\n")],
        );
        let h = hist(vec![s1, s2]);
        assert!(matches!(h.view("bob"), Err(PeriodError::Compile(_))));
    }

    #[test]
    fn render_rev_forms() {
        let it = |inc: &str, ex: &[&str]| Item {
            include: inc.into(),
            excludes: ex.iter().map(|s| s.to_string()).collect(),
        };
        assert_eq!(render_rev(&[]), "empty");
        assert_eq!(render_rev(&[it("", &[])]), "nop");
        assert_eq!(
            render_rev(&[it("", &["a/", "b.md"])]),
            "exclude[::a/,::b.md]"
        );
        assert_eq!(render_rev(&[it("a/", &[])]), "[::a/]");
        assert_eq!(render_rev(&[it("a/", &["a/x/"])]), "[::a/:exclude[::a/x/]]");
        assert_eq!(
            render_rev(&[it("", &["d/"]), it("d/o/", &[])]),
            "[:/:exclude[::d/],::d/o/]"
        );
    }
}
