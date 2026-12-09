//! Tête de la branche servie et règles d'accès à un commit donné, lues par josh.
//!
//! Pour chaque requête, la passerelle lit une seule fois la tête H (identifiant d'origine)
//! puis les règles **du commit H**, par l'adresse de josh épinglée sur H
//! (`…/<dépôt>.git@<H>:[::**/.permissions,::.org/].git`). Les règles d'un commit ne changent
//! jamais : la mémoire est rangée par H, sans durée de vie, de taille bornée. Des règles
//! invalides à H sont un refus (503) : jamais de repli sur les règles d'un autre commit.
//!
//! Coupure dans le temps (design.md, section 7) : l'historique des états des droits jusqu'à H
//! est lu auprès de josh seulement. L'interface de requêtes de josh donne, en une requête, la
//! liste des commits de la vue des droits avec l'identifiant d'origine de chacun (le commit de
//! `main` où les droits ont changé) ; le contenu de chaque état vient du dépôt local des
//! règles, rempli par la récupération de la vue des droits épinglée sur H, qui apporte tout
//! son historique. Le filtre par périodes en est déduit (`acl::RightsHistory::view`). Quand il
//! a des bornes, la passerelle vérifie par la même interface que `main` est linéaire depuis la
//! plus ancienne : sinon 503. Le résultat est gardé en mémoire par (H, identité).

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use acl::{Acl, Move, PeriodError, RightsHistory, RightsState, View, ACL_FILTER};
use anyhow::{bail, Context, Result};
use tokio::process::Command;

use crate::config::Config;
use crate::gitcmd::{self, Input};
use crate::secret::{loggable, Secret};

/// Nombre de commits dont les règles sont gardées en mémoire.
const HEADS_KEPT: usize = 256;
/// Nombre de vues (tête, identité) gardées en mémoire.
const VIEWS_KEPT: usize = 4096;
/// Nombre de têtes dont l'historique des droits et la linéarité sont gardés en mémoire.
const HISTORIES_KEPT: usize = 64;
/// États des droits déjà lus, par commit de la vue des droits.
const STATES_KEPT: usize = 8192;
/// Limite de lecture de l'historique des droits (nombre de changements de droits). Au-delà,
/// les états plus anciens ne sont pas lus et rien n'est visible avant le plus ancien état lu :
/// vue plus restreinte, jamais plus large.
pub const MAX_RIGHTS_LOG: usize = 5000;
/// Commits lus par requête quand la passerelle parcourt `main` par le premier parent.
pub const CHAIN_PAGE: usize = 2000;
/// Nombre maximal de commits parcourus pour vérifier la linéarité d'une nouvelle tête (hors
/// parties déjà vérifiées pour une tête antérieure). Au-delà, une borne non atteinte donne 503.
pub const MAX_CHAIN_WALK: usize = 200_000;
/// Commits lus par requête quand la passerelle cherche les renommages exacts de `main`.
pub const RENAMES_PAGE: usize = 500;

/// Pourquoi les règles d'un commit ne sont pas disponibles. Dans les deux cas : 503.
#[derive(Debug, Clone)]
pub enum RulesError {
    /// josh ou git n'a pas répondu (non mémorisé : réessayé à la requête suivante).
    Unavailable(String),
    /// Fichiers de droits invalides au commit `head` (mémorisé : ce commit ne changera pas).
    Invalid { head: String, reason: String },
}

impl std::fmt::Display for RulesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RulesError::Unavailable(e) => write!(f, "règles illisibles : {e}"),
            RulesError::Invalid { head, reason } => {
                write!(
                    f,
                    "fichiers de droits invalides au commit {head} : {reason}"
                )
            }
        }
    }
}

/// Source des règles : josh en production, une fausse source dans les tests.
pub trait RulesSource: Send + Sync {
    /// Identifiant d'origine (40 caractères) de la tête de la branche servie.
    fn head(&self) -> impl std::future::Future<Output = Result<String>> + Send;
    /// Fichiers de droits au commit `head` : (identifiant de l'arbre de la vue des droits, fichiers).
    fn rules_files(
        &self,
        head: &str,
    ) -> impl std::future::Future<Output = Result<(String, Vec<(String, String)>)>> + Send;

    /// Historique de la vue des droits au commit `head`, par le premier parent, du plus récent
    /// au plus ancien, au plus `limit` entrées. Par défaut (fausses sources des tests du
    /// relais) : un seul état, celui de `head`, sans commit antérieur (aucune coupure).
    fn rights_log(
        &self,
        head: &str,
        limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<RightsLogEntry>>> + Send {
        let _ = limit;
        let head = head.to_string();
        async move {
            Ok(vec![RightsLogEntry {
                filtered: String::new(),
                original: head,
                parents: vec![],
            }])
        }
    }

    /// Fichiers de droits d'un commit de la vue des droits (déjà récupéré par `rules_files`).
    fn rules_files_of(
        &self,
        filtered: &str,
    ) -> impl std::future::Future<Output = Result<(String, Vec<(String, String)>)>> + Send {
        let filtered = filtered.to_string();
        async move { bail!("état des droits {filtered} illisible : source sans historique") }
    }

    /// Commits de `main` à partir de `from` (compris), par le premier parent, au plus `limit`,
    /// chacun avec ses parents.
    fn first_parent_history(
        &self,
        from: &str,
        limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<(String, Vec<String>)>>> + Send {
        let _ = limit;
        let from = from.to_string();
        async move { bail!("historique de {from} illisible : source sans historique") }
    }

    /// Commits de `main` à partir de `from` (compris), par le premier parent, au plus `limit`,
    /// chacun avec ses parents et ses renommages exacts. Par défaut (fausses sources) : aucun
    /// commit lu, donc aucun déplacement.
    fn exact_renames_at(
        &self,
        from: &str,
        limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<CommitRenames>>> + Send {
        let _ = (from, limit);
        async move { Ok(vec![]) }
    }

    /// Tous les fichiers de `main` au commit `head` (chemins complets), visibles ou non.
    fn all_paths_at(
        &self,
        head: &str,
    ) -> impl std::future::Future<Output = Result<Vec<String>>> + Send {
        let _ = head;
        async move { Ok(vec![]) }
    }
}

/// Un commit de `main` et ses renommages exacts (ancien chemin, nouveau chemin).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRenames {
    pub commit: String,
    pub parents: Vec<String>,
    pub renames: Vec<(String, String)>,
}

/// Apparie les fichiers supprimés et ajoutés d'un commit qui ont le même contenu : d'abord à
/// nom de fichier égal, puis dans l'ordre des chemins. Chaque chemin sert au plus une fois.
pub fn pair_renames(
    deleted: &[(String, String)],
    added: &[(String, String)],
) -> Vec<(String, String)> {
    let base = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    let mut by_hash: std::collections::BTreeMap<&str, (Vec<&str>, Vec<&str>)> = Default::default();
    for (path, hash) in deleted {
        by_hash.entry(hash).or_default().0.push(path);
    }
    for (path, hash) in added {
        by_hash.entry(hash).or_default().1.push(path);
    }
    let mut out = Vec::new();
    for (_, (mut from, mut to)) in by_hash {
        from.sort();
        to.sort();
        let mut used_to = vec![false; to.len()];
        let mut left = Vec::new();
        for f in from {
            match (0..to.len()).find(|&i| !used_to[i] && base(to[i]) == base(f)) {
                Some(i) => {
                    used_to[i] = true;
                    out.push((f.to_string(), to[i].to_string()));
                }
                None => left.push(f),
            }
        }
        let mut rest = (0..to.len()).filter(|&i| !used_to[i]);
        for f in left {
            match rest.next() {
                Some(i) => out.push((f.to_string(), to[i].to_string())),
                None => break,
            }
        }
    }
    out.sort();
    out
}

/// Un commit de la vue des droits et le commit d'origine de `main` qui l'a produit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RightsLogEntry {
    /// Identifiant dans la vue des droits (`…@H:[::**/.permissions,::.org/]`).
    pub filtered: String,
    /// Identifiant d'origine, dans `main`.
    pub original: String,
    /// Parents d'origine (vide : premier commit de `main`).
    pub parents: Vec<String>,
}

/// Pourquoi la vue d'une identité n'est pas servie.
#[derive(Debug, Clone)]
pub enum ViewError {
    /// Règles de la tête ou historique illisibles, ou règles invalides : 503.
    Rules(RulesError),
    /// Filtre impossible à écrire (chemin non représentable, trop long) : 500 ou 503.
    Period(PeriodError),
    /// Commit de fusion ou borne hors du premier parent de `main` après la plus ancienne borne.
    NonLinear { periods: usize },
}

impl std::fmt::Display for ViewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ViewError::Rules(e) => write!(f, "{e}"),
            ViewError::Period(e) => write!(f, "{e}"),
            ViewError::NonLinear { periods } => write!(
                f,
                "historique non linéaire sur main après la plus ancienne borne ({periods} périodes)"
            ),
        }
    }
}

/// Partie linéaire de `main` sous une tête : commits de droits atteints par le premier parent
/// sans traverser de fusion (une fusion qui est elle-même un commit de droits est comprise).
#[derive(Debug, Default)]
struct Chain {
    linear: HashSet<String>,
}

/// Petite table bornée : la plus ancienne entrée sort quand elle est pleine.
pub struct Bounded<K, V> {
    max: usize,
    map: HashMap<K, V>,
    order: VecDeque<K>,
}

impl<K: Eq + Hash + Clone, V: Clone> Bounded<K, V> {
    pub fn new(max: usize) -> Self {
        Bounded {
            max,
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }
    pub fn get(&self, k: &K) -> Option<V> {
        self.map.get(k).cloned()
    }
    pub fn insert(&mut self, k: K, v: V) {
        if self.map.insert(k.clone(), v).is_none() {
            self.order.push_back(k);
            while self.order.len() > self.max {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
        }
    }
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

type Rules = Result<Arc<Acl>, RulesError>;

/// Vue d'une identité à une tête : filtre et bornes, aucun accès, ou refus.
type ViewResult = Result<Option<View>, ViewError>;

pub struct AclStore<S> {
    pub(crate) source: S,
    /// Règles par commit H (valides ou invalides ; jamais les erreurs de lecture).
    by_head: Mutex<Bounded<String, Rules>>,
    /// Règles déjà lues par arbre de la vue des droits : un commit qui ne touche pas aux
    /// droits ne relit pas les fichiers.
    by_tree: Mutex<Bounded<String, Rules>>,
    /// Une seule lecture de règles à la fois (dépôt local partagé).
    loading: tokio::sync::Mutex<()>,
    /// Vue par (tête, identité) ; jamais les erreurs de lecture.
    views: Mutex<Bounded<(String, String), ViewResult>>,
    /// Historique des états des droits par tête.
    histories: Mutex<Bounded<String, Arc<RightsHistory>>>,
    /// État des droits par commit de la vue des droits (`None` : invalide).
    states: Mutex<Bounded<String, Option<Arc<Acl>>>>,
    /// Partie linéaire de `main` par tête.
    chains: Mutex<Bounded<String, Arc<Chain>>>,
    /// Limites de lecture (constantes du module ; abaissées par les tests).
    pub(crate) limits: Limits,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub rights_log: usize,
    pub chain_page: usize,
    pub chain_walk: usize,
    /// Attente maximale du verrou de lecture des règles (SEC-05) : au-delà, 503.
    pub loading_wait: std::time::Duration,
}

/// Attente maximale par défaut du verrou de lecture : une commande git plus une marge.
pub const LOADING_WAIT: std::time::Duration = std::time::Duration::from_secs(150);

impl<S: RulesSource> AclStore<S> {
    pub fn with_source(source: S) -> Self {
        AclStore {
            source,
            by_head: Mutex::new(Bounded::new(HEADS_KEPT)),
            by_tree: Mutex::new(Bounded::new(HEADS_KEPT)),
            loading: tokio::sync::Mutex::new(()),
            views: Mutex::new(Bounded::new(VIEWS_KEPT)),
            histories: Mutex::new(Bounded::new(HISTORIES_KEPT)),
            states: Mutex::new(Bounded::new(STATES_KEPT)),
            chains: Mutex::new(Bounded::new(HISTORIES_KEPT)),
            limits: Limits {
                rights_log: MAX_RIGHTS_LOG,
                chain_page: CHAIN_PAGE,
                chain_walk: MAX_CHAIN_WALK,
                loading_wait: LOADING_WAIT,
            },
        }
    }

    /// Tête actuelle, lue par josh à chaque appel.
    /// Verrou de lecture, attendu au plus `loading_wait` (jamais une attente sans fin).
    async fn lock_loading(&self) -> Result<tokio::sync::MutexGuard<'_, ()>, RulesError> {
        tokio::time::timeout(self.limits.loading_wait, self.loading.lock())
            .await
            .map_err(|_| RulesError::Unavailable("lecture des règles trop longue".into()))
    }

    pub async fn head(&self) -> Result<String, RulesError> {
        self.source
            .head()
            .await
            .map_err(|e| RulesError::Unavailable(format!("{e:#}")))
    }

    /// Règles au commit `head`.
    pub async fn rules_at(&self, head: &str) -> Rules {
        if let Some(r) = self.by_head.lock().unwrap().get(&head.to_string()) {
            return r;
        }
        let _guard = self.lock_loading().await?;
        if let Some(r) = self.by_head.lock().unwrap().get(&head.to_string()) {
            return r;
        }
        let (tree, files) = self
            .source
            .rules_files(head)
            .await
            .map_err(|e| RulesError::Unavailable(format!("{e:#}")))?;
        let known = self.by_tree.lock().unwrap().get(&tree);
        let rules = match known {
            Some(r) => match r {
                Ok(acl) => Ok(acl),
                Err(RulesError::Invalid { reason, .. }) => Err(RulesError::Invalid {
                    head: head.to_string(),
                    reason,
                }),
                Err(e) => Err(e),
            },
            None => {
                let parsed = Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str())));
                let r = match parsed {
                    Ok(acl) => {
                        tracing::info!(%head, %tree, files = files.len(), "règles chargées");
                        Ok(Arc::new(acl))
                    }
                    Err(e) => Err(RulesError::Invalid {
                        head: head.to_string(),
                        reason: e.to_string(),
                    }),
                };
                self.by_tree.lock().unwrap().insert(tree, r.clone());
                r
            }
        };
        if let Err(e) = &rules {
            tracing::error!("{e} ; service refusé (503) tant que la tête porte ces règles");
        }
        self.by_head
            .lock()
            .unwrap()
            .insert(head.to_string(), rules.clone());
        rules
    }
}

impl<S: RulesSource> AclStore<S> {
    /// Vue de `user` au commit `head` : filtre par périodes, ou `None` si rien n'est visible.
    pub async fn view_at(&self, head: &str, user: &str) -> Result<Option<View>, ViewError> {
        let key = (head.to_string(), user.to_string());
        if let Some(v) = self.views.lock().unwrap().get(&key) {
            return v;
        }
        let r = self.compute_view(head, user).await;
        let keep = !matches!(r, Err(ViewError::Rules(RulesError::Unavailable(_))));
        if keep {
            self.views.lock().unwrap().insert(key, r.clone());
        }
        r
    }

    async fn compute_view(&self, head: &str, user: &str) -> Result<Option<View>, ViewError> {
        let acl = self.rules_at(head).await.map_err(ViewError::Rules)?;
        let history = self.history_at(head, acl).await.map_err(ViewError::Rules)?;
        let view = history.view(user).map_err(ViewError::Period)?;
        if let Some(v) = &view {
            if !v.bounds.is_empty() {
                // Bornes possibles : commits des états des droits et commits de déplacement.
                let rights: HashSet<String> = history
                    .states
                    .iter()
                    .map(|s| s.commit.clone())
                    .chain(history.moves.iter().map(|m| m.commit.clone()))
                    .collect();
                let chain = self
                    .chain_at(head, &rights)
                    .await
                    .map_err(ViewError::Rules)?;
                if !v.bounds.iter().all(|b| chain.linear.contains(b)) {
                    return Err(ViewError::NonLinear {
                        periods: v.bounds.len() + 1,
                    });
                }
            }
        }
        Ok(view)
    }

    /// Historique des états des droits de `main` jusqu'à `head` (dont l'état est `acl`).
    async fn history_at(
        &self,
        head: &str,
        acl: Arc<Acl>,
    ) -> Result<Arc<RightsHistory>, RulesError> {
        if let Some(h) = self.histories.lock().unwrap().get(&head.to_string()) {
            return Ok(h);
        }
        let unavailable = |e: anyhow::Error| RulesError::Unavailable(format!("{e:#}"));
        let mut log = self
            .source
            .rights_log(head, self.limits.rights_log + 1)
            .await
            .map_err(unavailable)?;
        let truncated = log.len() > self.limits.rights_log;
        if truncated {
            log.truncate(self.limits.rights_log);
            tracing::error!(
                %head,
                limit = self.limits.rights_log,
                "historique des droits tronqué : rien n'est visible avant le plus ancien état lu"
            );
        }
        let history = if log.is_empty() {
            // Aucun fichier de droits dans l'historique : un seul état, celui de la tête.
            RightsHistory::single(head, acl)
        } else {
            let _guard = self.lock_loading().await?;
            let mut states = Vec::with_capacity(log.len());
            for (i, e) in log.iter().enumerate() {
                let state = if i == 0 {
                    // Le plus récent état de la vue des droits est celui de la tête.
                    Some(acl.clone())
                } else {
                    self.state_of(&e.filtered).await.map_err(unavailable)?
                };
                states.push(RightsState {
                    commit: e.original.clone(),
                    acl: state,
                });
            }
            states.reverse();
            let from_root = !truncated && log.last().is_some_and(|e| e.parents.is_empty());
            let moves = self.moves_at(head, &states).await?;
            RightsHistory {
                states,
                from_root,
                moves,
            }
        };
        let history = Arc::new(history);
        self.histories
            .lock()
            .unwrap()
            .insert(head.to_string(), history.clone());
        Ok(history)
    }

    /// Renommages exacts de `main` depuis le premier état lu jusqu'à `head`, du plus ancien au
    /// plus récent, chacun avec l'indice de l'état des droits en vigueur. Le parcours s'arrête au
    /// commit du premier état, au premier commit de `main` ou à une fusion (au-delà, aucune
    /// borne n'est possible : `chain_at`). Trop long : 503, jamais une vue plus large.
    async fn moves_at(&self, head: &str, states: &[RightsState]) -> Result<Vec<Move>, RulesError> {
        let unavailable = |e: anyhow::Error| RulesError::Unavailable(format!("{e:#}"));
        let Some(mut idx) = states.len().checked_sub(1) else {
            return Ok(vec![]);
        };
        let mut moves = Vec::new();
        let mut cur = head.to_string();
        let mut walked = 0usize;
        'walk: loop {
            let page = self
                .source
                .exact_renames_at(&cur, RENAMES_PAGE)
                .await
                .map_err(unavailable)?;
            if page.is_empty() {
                break;
            }
            if page[0].commit != cur {
                return Err(RulesError::Unavailable(format!(
                    "historique de main incohérent à {cur}"
                )));
            }
            let mut next = None;
            for (i, c) in page.iter().enumerate() {
                if i > 0 && Some(&c.commit) != page[i - 1].parents.first() {
                    return Err(RulesError::Unavailable(format!(
                        "historique de main incohérent après {}",
                        page[i - 1].commit
                    )));
                }
                if c.parents.len() > 1 {
                    if !c.renames.is_empty() || idx > 0 {
                        tracing::warn!(commit = %c.commit, "fusion sur main : déplacements antérieurs ignorés");
                    }
                    break 'walk;
                }
                for (from, to) in &c.renames {
                    moves.push(Move {
                        commit: c.commit.clone(),
                        state: idx,
                        from: from.clone(),
                        to: to.clone(),
                    });
                }
                walked += 1;
                if c.commit == states[idx].commit {
                    if idx == 0 {
                        break 'walk;
                    }
                    idx -= 1;
                }
                if c.parents.is_empty() {
                    break 'walk;
                }
                if walked >= self.limits.chain_walk {
                    return Err(RulesError::Unavailable(format!(
                        "recherche des déplacements interrompue après {walked} commits"
                    )));
                }
                next = Some(c.parents[0].clone());
            }
            match next {
                Some(n) if page.len() >= RENAMES_PAGE => cur = n,
                _ => break,
            }
        }
        moves.reverse();
        Ok(moves)
    }

    /// Fichiers de droits au commit `head` : chemin → texte.
    pub async fn rights_files_at(
        &self,
        head: &str,
    ) -> Result<std::collections::BTreeMap<String, String>, RulesError> {
        let _guard = self.lock_loading().await?;
        let (_, files) = self
            .source
            .rules_files(head)
            .await
            .map_err(|e| RulesError::Unavailable(format!("{e:#}")))?;
        Ok(files.into_iter().collect())
    }

    /// Tous les fichiers de `main` au commit `head`.
    pub async fn all_paths_at(&self, head: &str) -> Result<Vec<String>, RulesError> {
        self.source
            .all_paths_at(head)
            .await
            .map_err(|e| RulesError::Unavailable(format!("{e:#}")))
    }

    /// État des droits d'un commit de la vue des droits (`None` : fichiers invalides).
    async fn state_of(&self, filtered: &str) -> Result<Option<Arc<Acl>>> {
        if let Some(s) = self.states.lock().unwrap().get(&filtered.to_string()) {
            return Ok(s);
        }
        let (tree, files) = self.source.rules_files_of(filtered).await?;
        let known = self.by_tree.lock().unwrap().get(&tree);
        let state = match known {
            Some(Ok(acl)) => Some(acl),
            Some(Err(_)) => None,
            None => match Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str()))) {
                Ok(acl) => Some(Arc::new(acl)),
                Err(e) => {
                    tracing::warn!(%filtered, "état des droits invalide dans l'historique (règle D12) : {e}");
                    None
                }
            },
        };
        self.states
            .lock()
            .unwrap()
            .insert(filtered.to_string(), state.clone());
        Ok(state)
    }

    /// Commits de droits atteints depuis `head` par le premier parent sans traverser de fusion.
    /// Réutilise la partie déjà vérifiée pour une tête antérieure.
    async fn chain_at(
        &self,
        head: &str,
        rights: &HashSet<String>,
    ) -> Result<Arc<Chain>, RulesError> {
        if let Some(c) = self.chains.lock().unwrap().get(&head.to_string()) {
            return Ok(c);
        }
        let unavailable = |e: anyhow::Error| RulesError::Unavailable(format!("{e:#}"));
        let mut linear = HashSet::new();
        let mut cur = head.to_string();
        let mut walked = 0usize;
        'walk: loop {
            let page = self
                .source
                .first_parent_history(&cur, self.limits.chain_page)
                .await
                .map_err(unavailable)?;
            if page.first().map(|(c, _)| c.as_str()) != Some(cur.as_str()) {
                return Err(RulesError::Unavailable(format!(
                    "historique de main incohérent à {cur}"
                )));
            }
            let mut next = None;
            for (i, (commit, parents)) in page.iter().enumerate() {
                if i > 0 && Some(commit) != page[i - 1].1.first() {
                    return Err(RulesError::Unavailable(format!(
                        "historique de main incohérent après {}",
                        page[i - 1].0
                    )));
                }
                if commit != head {
                    if let Some(known) = self.chains.lock().unwrap().get(commit) {
                        linear.extend(known.linear.iter().cloned());
                        break 'walk;
                    }
                }
                if rights.contains(commit) {
                    linear.insert(commit.clone());
                }
                walked += 1;
                if parents.len() != 1 || linear.len() == rights.len() {
                    break 'walk;
                }
                if walked >= self.limits.chain_walk {
                    tracing::error!(%head, limit = self.limits.chain_walk, "parcours de main interrompu");
                    break 'walk;
                }
                next = Some(parents[0].clone());
            }
            match next {
                Some(n) if page.len() >= self.limits.chain_page => cur = n,
                // Page incomplète sans racine ni fusion : josh n'a rien rendu de plus.
                _ => break,
            }
        }
        let chain = Arc::new(Chain { linear });
        self.chains
            .lock()
            .unwrap()
            .insert(head.to_string(), chain.clone());
        Ok(chain)
    }
}

/// Lecture par josh : tête par son interface de requêtes, règles par `git fetch` de l'adresse
/// épinglée sur H, dans un dépôt nu local.
pub struct JoshSource {
    git_dir: PathBuf,
    josh_url: String,
    repo: String,
    branch: String,
    upstream_auth: Option<Secret>,
    http: reqwest::Client,
}

const LOCAL_REF: &str = "refs/git-acl/acl";

impl JoshSource {
    pub async fn new(cfg: &Config, http: reqwest::Client) -> Result<Self> {
        let git_dir = cfg.state_dir.join("acl.git");
        crate::config::private_dir(&git_dir)?;
        if !git_dir.join("HEAD").exists() {
            run(gitcmd::git_command(&git_dir, None).args(["init", "--bare", "-q"])).await?;
        }
        Ok(JoshSource {
            git_dir,
            josh_url: cfg.josh_url.clone(),
            repo: cfg.repo.clone(),
            branch: cfg.branch.clone(),
            upstream_auth: cfg.upstream_auth.clone(),
            http,
        })
    }

    /// `git` isolé (gitcmd) : jamais de nettoyage automatique (les états anciens de la vue des
    /// droits doivent rester lisibles), jeton passé par l'environnement.
    fn git(&self) -> Command {
        gitcmd::git_command(&self.git_dir, self.upstream_auth.as_ref())
    }

    /// Requête à l'interface de requêtes de josh ; renvoie `data`.
    async fn graphql(&self, query: &str) -> Result<serde_json::Value> {
        let url = format!("{}/~/graphql/{}.git", self.josh_url, self.repo);
        let mut req = self
            .http
            .post(&url)
            .header("content-type", "application/json")
            .body(serde_json::json!({ "query": query }).to_string());
        if let Some(auth) = &self.upstream_auth {
            req = req.header("authorization", auth.expose());
        }
        let resp = req
            .send()
            .await
            .context("josh injoignable (interface de requêtes)")?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            bail!(
                "josh a répondu {status} : {}",
                loggable(&String::from_utf8_lossy(&body), 300)
            );
        }
        let v: serde_json::Value =
            serde_json::from_slice(&body).context("réponse GraphQL non JSON")?;
        if let Some(errors) = v.get("errors").filter(|e| !e.is_null()) {
            bail!("josh : {}", loggable(&errors.to_string(), 300));
        }
        v.get("data").cloned().context("réponse GraphQL sans data")
    }

    async fn read_tree(&self, tree: &str) -> Result<Vec<(String, String)>> {
        let listing = run(self.git().args(["ls-tree", "-r", "-z", "-l", tree])).await?;
        let mut files = Vec::new();
        for entry in listing.split('\0').filter(|e| !e.is_empty()) {
            // "<mode> <type> <sha> <taille>\t<path>"
            let (meta, path) = entry
                .split_once('\t')
                .context("sortie ls-tree inattendue")?;
            let mut parts = meta.split_whitespace();
            let (_mode, kind, sha, size) = (parts.next(), parts.next(), parts.next(), parts.next());
            if kind != Some("blob") {
                continue;
            }
            let sha = sha.context("sortie ls-tree inattendue")?;
            // Fichier de droits trop gros (SEC-26.4) : jamais lu en mémoire.
            let size: u64 = size.and_then(|n| n.parse().ok()).unwrap_or(u64::MAX);
            if size > acl::push_policy::MAX_RIGHTS_FILE_BYTES {
                bail!(
                    "fichier de droits de {size} octets (limite {} octets)",
                    acl::push_policy::MAX_RIGHTS_FILE_BYTES
                );
            }
            let text = run(self.git().args(["cat-file", "blob", sha])).await?;
            files.push((path.to_string(), text));
        }
        Ok(files)
    }
}

pub fn is_commit_id(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn hash_of(v: &serde_json::Value) -> Result<String> {
    let h = v
        .get("hash")
        .and_then(|h| h.as_str())
        .context("identifiant absent")?;
    if !is_commit_id(h) {
        bail!("identifiant inattendu : {h:?}");
    }
    Ok(h.to_string())
}

fn parents_of(v: &serde_json::Value) -> Result<Vec<String>> {
    v.get("parents")
        .and_then(|p| p.as_array())
        .context("parents absents")?
        .iter()
        .map(hash_of)
        .collect()
}

/// Lit l'historique de la vue des droits (`data.rev.rev.history`) : commit de la vue, commit
/// d'origine et ses parents.
pub fn parse_rights_log(data: &serde_json::Value) -> Result<Vec<RightsLogEntry>> {
    let history = data
        .pointer("/rev/rev/history")
        .and_then(|h| h.as_array())
        .context("historique des droits absent")?;
    history
        .iter()
        .map(|e| {
            let original = e.get("rev").context("commit d'origine absent")?;
            Ok(RightsLogEntry {
                filtered: hash_of(e)?,
                original: hash_of(original)?,
                parents: parents_of(original)?,
            })
        })
        .collect()
}

/// Lit `data.rev.history` : commits par le premier parent avec leurs parents.
pub fn parse_first_parent(data: &serde_json::Value) -> Result<Vec<(String, Vec<String>)>> {
    data.pointer("/rev/history")
        .and_then(|h| h.as_array())
        .context("historique absent")?
        .iter()
        .map(|e| Ok((hash_of(e)?, parents_of(e)?)))
        .collect()
}

/// Lit `data.rev.hash` dans la réponse de l'interface de requêtes de josh.
pub fn parse_head_response(body: &[u8]) -> Result<String> {
    let v: serde_json::Value = serde_json::from_slice(body).context("réponse GraphQL non JSON")?;
    if let Some(errors) = v.get("errors").filter(|e| !e.is_null()) {
        bail!("josh : {errors}");
    }
    let hash = v
        .pointer("/data/rev/hash")
        .and_then(|h| h.as_str())
        .context("branche introuvable chez josh (data.rev.hash absent)")?;
    if !is_commit_id(hash) {
        bail!("identifiant de tête inattendu : {hash:?}");
    }
    Ok(hash.to_string())
}

impl RulesSource for JoshSource {
    async fn head(&self) -> Result<String> {
        let url = format!("{}/~/graphql/{}.git", self.josh_url, self.repo);
        // La branche est validée à la configuration : pas de guillemet ni d'antislash.
        let query = format!("{{ rev(at: \"refs/heads/{}\") {{ hash }} }}", self.branch);
        let mut req = self
            .http
            .post(&url)
            .header("content-type", "application/json")
            .body(serde_json::json!({ "query": query }).to_string());
        if let Some(auth) = &self.upstream_auth {
            req = req.header("authorization", auth.expose());
        }
        let resp = req.send().await.context("josh injoignable (tête)")?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            bail!(
                "josh a répondu {status} à la lecture de la tête : {}",
                loggable(String::from_utf8_lossy(&body).trim(), 300)
            );
        }
        parse_head_response(&body)
    }

    async fn rules_files(&self, head: &str) -> Result<(String, Vec<(String, String)>)> {
        if !is_commit_id(head) {
            bail!("identifiant de commit invalide : {head:?}");
        }
        let url = format!("{}/{}.git@{head}{ACL_FILTER}.git", self.josh_url, self.repo);
        let refspec = format!("+refs/heads/_{head}:{LOCAL_REF}");
        run(self.git().args([
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            &url,
            &refspec,
        ]))
        .await
        .context("fetch des règles au commit épinglé via Josh")?;
        let tree = run(self
            .git()
            .args(["rev-parse", &format!("{LOCAL_REF}^{{tree}}")]))
        .await?;
        let tree = tree.trim().to_string();
        let files = self.read_tree(&tree).await?;
        Ok((tree, files))
    }

    async fn rights_log(&self, head: &str, limit: usize) -> Result<Vec<RightsLogEntry>> {
        if !is_commit_id(head) {
            bail!("identifiant de commit invalide : {head:?}");
        }
        // Le filtre des droits ne contient ni guillemet ni antislash.
        let query = format!(
            "{{ rev(at: \"{head}\") {{ rev(filter: \"{ACL_FILTER}\") {{ history(limit: {limit}) \
             {{ hash rev(original: true) {{ hash parents {{ hash }} }} }} }} }} }}"
        );
        let data = self
            .graphql(&query)
            .await
            .context("historique des droits")?;
        parse_rights_log(&data)
    }

    async fn rules_files_of(&self, filtered: &str) -> Result<(String, Vec<(String, String)>)> {
        if !is_commit_id(filtered) {
            bail!("identifiant de commit invalide : {filtered:?}");
        }
        let tree = run(self
            .git()
            .args(["rev-parse", "--verify", &format!("{filtered}^{{tree}}")]))
        .await
        .context("état des droits absent du dépôt local")?;
        let tree = tree.trim().to_string();
        let files = self.read_tree(&tree).await?;
        Ok((tree, files))
    }

    async fn first_parent_history(
        &self,
        from: &str,
        limit: usize,
    ) -> Result<Vec<(String, Vec<String>)>> {
        if !is_commit_id(from) {
            bail!("identifiant de commit invalide : {from:?}");
        }
        let query = format!(
            "{{ rev(at: \"{from}\") {{ history(limit: {limit}) {{ hash parents {{ hash }} }} }} }}"
        );
        let data = self.graphql(&query).await.context("historique de main")?;
        parse_first_parent(&data)
    }

    async fn exact_renames_at(&self, from: &str, limit: usize) -> Result<Vec<CommitRenames>> {
        if !is_commit_id(from) {
            bail!("identifiant de commit invalide : {from:?}");
        }
        let query = format!(
            "{{ rev(at: \"{from}\") {{ history(limit: {limit}) {{ hash parents {{ hash }} \
             changedFiles {{ from {{ path hash }} to {{ path hash }} }} }} }} }}"
        );
        let data = self.graphql(&query).await.context("renommages de main")?;
        parse_renames(&data)
    }

    async fn all_paths_at(&self, head: &str) -> Result<Vec<String>> {
        if !is_commit_id(head) {
            bail!("identifiant de commit invalide : {head:?}");
        }
        let query = format!("{{ rev(at: \"{head}\") {{ files {{ path }} }} }}");
        let data = self.graphql(&query).await.context("fichiers de main")?;
        parse_paths(&data)
    }
}

/// Lit `data.rev.history` avec les fichiers changés : renommages exacts de chaque commit.
pub fn parse_renames(data: &serde_json::Value) -> Result<Vec<CommitRenames>> {
    let side = |v: &serde_json::Value| -> Result<Option<(String, String)>> {
        if v.is_null() {
            return Ok(None);
        }
        let path = v
            .get("path")
            .and_then(|p| p.as_str())
            .context("chemin absent")?;
        let hash = v
            .get("hash")
            .and_then(|p| p.as_str())
            .context("contenu absent")?;
        Ok(Some((path.to_string(), hash.to_string())))
    };
    data.pointer("/rev/history")
        .and_then(|h| h.as_array())
        .context("historique absent")?
        .iter()
        .map(|e| {
            let mut deleted = Vec::new();
            let mut added = Vec::new();
            let changed = e
                .get("changedFiles")
                .and_then(|c| c.as_array())
                .context("fichiers changés absents")?;
            for c in changed {
                let null = serde_json::Value::Null;
                let from = side(c.get("from").unwrap_or(&null))?;
                let to = side(c.get("to").unwrap_or(&null))?;
                match (from, to) {
                    (Some(f), None) => deleted.push(f),
                    (None, Some(t)) => added.push(t),
                    (Some(f), Some(t)) if f.0 != t.0 => {
                        deleted.push(f);
                        added.push(t);
                    }
                    _ => {}
                }
            }
            Ok(CommitRenames {
                commit: hash_of(e)?,
                parents: parents_of(e)?,
                renames: pair_renames(&deleted, &added),
            })
        })
        .collect()
}

/// Lit `data.rev.files` : chemins de tous les fichiers.
pub fn parse_paths(data: &serde_json::Value) -> Result<Vec<String>> {
    data.pointer("/rev/files")
        .and_then(|h| h.as_array())
        .context("liste des fichiers absente")?
        .iter()
        .map(|f| {
            f.get("path")
                .and_then(|p| p.as_str())
                .map(str::to_string)
                .context("chemin absent")
        })
        .collect()
}

/// Commande git bornée dans le temps (gitcmd) ; jamais l'environnement dans l'erreur.
async fn run(cmd: &mut Command) -> Result<String> {
    let out = gitcmd::run(cmd, Input::None).await?;
    String::from_utf8(out).context("sortie git non UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const H1: &str = "1111111111111111111111111111111111111111";
    const H2: &str = "2222222222222222222222222222222222222222";
    const H3: &str = "3333333333333333333333333333333333333333";
    const H4: &str = "4444444444444444444444444444444444444444";

    const ADMINS: &str = "version: 1\nadmins:\n  - etienne\n";
    const RH: &str = "version: 1\nmembers:\n  - claire\n";
    const ROOT_OPEN: &str = "version: 2\ngrants:\n  \"@rh\": read\n";
    const RH_OPEN: &str = "version: 2\ngrants:\n  \"@rh\": write\n";
    const RH_CLOSED: &str = "version: 2\ninherit: false\ngrants:\n  etienne: admin\n";
    const INVALID: &str = "version: 2\ngrants:\n  \"@rh\": write\ndeny:\n  bob: read\n";

    type Files = Vec<(String, String)>;

    /// Fausse source : une table commit → fichiers de droits, et une tête déplaçable.
    struct Fake {
        head: Mutex<String>,
        commits: HashMap<&'static str, (&'static str, Files)>,
        reads: AtomicUsize,
        fail: Mutex<bool>,
    }

    fn files(rh: &str) -> Vec<(String, String)> {
        vec![
            (".org/admins.yaml".into(), ADMINS.into()),
            (".org/groups/rh.yaml".into(), RH.into()),
            (".permissions".into(), ROOT_OPEN.into()),
            ("rh/.permissions".into(), rh.into()),
        ]
    }

    fn fake() -> Fake {
        let mut commits = HashMap::new();
        commits.insert(H1, ("t-open", files(RH_OPEN)));
        // H2 : même arbre de droits que H1 (commit qui ne touche pas aux droits).
        commits.insert(H2, ("t-open", files(RH_OPEN)));
        // H3 : un fichier de droits invalide, et rh/ fermé dans le même commit.
        let mut bad = files(RH_CLOSED);
        bad.push(("dev/.permissions".into(), INVALID.into()));
        commits.insert(H3, ("t-bad", bad));
        commits.insert(H4, ("t-closed", files(RH_CLOSED)));
        Fake {
            head: Mutex::new(H1.into()),
            commits,
            reads: AtomicUsize::new(0),
            fail: Mutex::new(false),
        }
    }

    impl RulesSource for Fake {
        async fn head(&self) -> Result<String> {
            Ok(self.head.lock().unwrap().clone())
        }
        async fn rules_files(&self, head: &str) -> Result<(String, Vec<(String, String)>)> {
            if *self.fail.lock().unwrap() {
                bail!("josh injoignable");
            }
            self.reads.fetch_add(1, Ordering::SeqCst);
            let (tree, files) = self.commits.get(head).context("commit inconnu")?;
            Ok((tree.to_string(), files.clone()))
        }
    }

    fn sees_rh(acl: &Acl) -> bool {
        acl.dir_role("claire", "rh").is_some()
    }

    #[tokio::test]
    async fn rules_are_read_once_per_commit() {
        let store = AclStore::with_source(fake());
        let a = store.rules_at(H1).await.unwrap();
        let b = store.rules_at(H1).await.unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(store.source.reads.load(Ordering::SeqCst), 1);
        // Même arbre de droits à H2 : une lecture de josh, mais les mêmes règles.
        let c = store.rules_at(H2).await.unwrap();
        assert!(Arc::ptr_eq(&a, &c));
        assert_eq!(store.source.reads.load(Ordering::SeqCst), 2);
        // Pas de durée de vie : H1 reste servi depuis la mémoire, même après d'autres commits.
        store.rules_at(H4).await.unwrap();
        store.rules_at(H1).await.unwrap();
        assert_eq!(store.source.reads.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn rules_follow_the_commit_not_the_clock() {
        let store = AclStore::with_source(fake());
        assert!(sees_rh(&store.rules_at(H1).await.unwrap()));
        // La restriction du commit H4 s'applique dès le premier appel pour H4.
        assert!(!sees_rh(&store.rules_at(H4).await.unwrap()));
        // Et H1 garde ses propres règles.
        assert!(sees_rh(&store.rules_at(H1).await.unwrap()));
    }

    #[tokio::test]
    async fn invalid_rules_refuse_without_fallback() {
        let store = AclStore::with_source(fake());
        store.rules_at(H1).await.unwrap();
        *store.source.head.lock().unwrap() = H3.into();
        let head = store.head().await.unwrap();
        match store.rules_at(&head).await {
            Err(RulesError::Invalid { head, reason }) => {
                assert_eq!(head, H3);
                assert!(reason.contains("dev/.permissions"), "{reason}");
            }
            other => panic!("attendu Invalid, obtenu {other:?}"),
        }
        // Mémorisé : pas de nouvelle lecture, toujours refusé.
        let reads = store.source.reads.load(Ordering::SeqCst);
        assert!(matches!(
            store.rules_at(H3).await,
            Err(RulesError::Invalid { .. })
        ));
        assert_eq!(store.source.reads.load(Ordering::SeqCst), reads);
        // Commit qui répare : le service reprend seul, avec la restriction.
        *store.source.head.lock().unwrap() = H4.into();
        let head = store.head().await.unwrap();
        assert!(!sees_rh(&store.rules_at(&head).await.unwrap()));
    }

    /// Source lente : une seconde requête n'attend jamais sans fin le verrou de lecture (SEC-05).
    struct Slow;
    impl RulesSource for Slow {
        async fn head(&self) -> Result<String> {
            Ok(H1.into())
        }
        async fn rules_files(&self, _head: &str) -> Result<(String, Vec<(String, String)>)> {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            bail!("trop lent")
        }
    }

    #[tokio::test]
    async fn slow_source_gives_bounded_503() {
        let mut store = AclStore::with_source(Slow);
        store.limits.loading_wait = std::time::Duration::from_millis(200);
        let store = Arc::new(store);
        let s1 = store.clone();
        let first = tokio::spawn(async move { s1.rules_at(H1).await });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let t = std::time::Instant::now();
        let second = store.rules_at(H2).await;
        assert!(matches!(second, Err(RulesError::Unavailable(_))));
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
        first.abort();
    }

    #[tokio::test]
    async fn read_errors_are_not_remembered() {
        let store = AclStore::with_source(fake());
        *store.source.fail.lock().unwrap() = true;
        assert!(matches!(
            store.rules_at(H1).await,
            Err(RulesError::Unavailable(_))
        ));
        *store.source.fail.lock().unwrap() = false;
        assert!(store.rules_at(H1).await.is_ok());
    }

    #[test]
    fn bounded_evicts_oldest() {
        let mut b = Bounded::new(2);
        b.insert("a", 1);
        b.insert("b", 2);
        b.insert("a", 3);
        assert_eq!(b.get(&"a"), Some(3));
        b.insert("c", 4);
        assert_eq!(b.len(), 2);
        assert_eq!(b.get(&"a"), None);
        assert_eq!(b.get(&"c"), Some(4));
    }

    #[test]
    fn head_response() {
        let ok = br#"{"data":{"rev":{"hash":"b60c6105f24a0327f5dbdc3d691a901c59ca38ed"}}}"#;
        assert_eq!(
            parse_head_response(ok).unwrap(),
            "b60c6105f24a0327f5dbdc3d691a901c59ca38ed"
        );
        assert!(parse_head_response(br#"{"data":{"rev":null}}"#).is_err());
        assert!(parse_head_response(br#"{"data":null,"errors":[{"message":"x"}]}"#).is_err());
        assert!(parse_head_response(br#"{"data":{"rev":{"hash":"abc"}}}"#).is_err());
        assert!(parse_head_response(b"<html>").is_err());
    }

    // ---- Historique des droits, coupure dans le temps et linéarité.

    /// Fausse source avec historique : `main` est une table commit → parents ; chaque commit
    /// porte un état des droits ; la vue des droits ne garde que les commits qui le changent.
    struct Hist {
        parents: HashMap<String, Vec<String>>,
        rights: HashMap<String, Files>,
        head: Mutex<String>,
        fail_log: Mutex<bool>,
        fail_walk: Mutex<bool>,
        logs: AtomicUsize,
        walked: AtomicUsize,
    }

    fn cid(n: u32) -> String {
        format!("{n:040x}")
    }
    /// Identifiant de la vue des droits d'un commit d'origine.
    fn fid(c: &str) -> String {
        format!("f{}", &c[1..])
    }

    const DIR_CLOSED: &str = "version: 2\ninherit: false\ngrants:\n  etienne: admin\n";
    const DIR_CLAIRE: &str =
        "version: 2\ninherit: false\ngrants:\n  etienne: admin\n  claire: read\n";
    const DIR_BOB: &str = "version: 2\ninherit: false\ngrants:\n  etienne: admin\n  bob: read\n";

    fn rights(direction: &str) -> Files {
        vec![
            (".org/admins.yaml".into(), ADMINS.into()),
            (
                ".org/groups/rh.yaml".into(),
                "version: 1\nmembers:\n  - alice\n  - bob\n  - claire\n".into(),
            ),
            (".permissions".into(), ROOT_OPEN.into()),
            ("rh/direction/.permissions".into(), direction.into()),
        ]
    }

    impl Hist {
        /// `main` linéaire : commits 1..=n, état des droits donné par `state(i)`.
        fn linear(n: u32, state: impl Fn(u32) -> &'static str) -> Hist {
            let mut parents = HashMap::new();
            let mut rights = HashMap::new();
            for i in 1..=n {
                parents.insert(cid(i), if i == 1 { vec![] } else { vec![cid(i - 1)] });
                rights.insert(cid(i), super::tests::rights(state(i)));
            }
            Hist {
                parents,
                rights,
                head: Mutex::new(cid(n)),
                fail_log: Mutex::new(false),
                fail_walk: Mutex::new(false),
                logs: AtomicUsize::new(0),
                walked: AtomicUsize::new(0),
            }
        }
        fn first_parent(&self, from: &str) -> Vec<(String, Vec<String>)> {
            let mut out = vec![];
            let mut cur = Some(from.to_string());
            while let Some(c) = cur {
                let p = self.parents[&c].clone();
                cur = p.first().cloned();
                out.push((c, p));
            }
            out
        }
    }

    impl RulesSource for Hist {
        async fn head(&self) -> Result<String> {
            Ok(self.head.lock().unwrap().clone())
        }
        async fn rules_files(&self, head: &str) -> Result<(String, Files)> {
            let f = self.rights.get(head).context("commit inconnu")?;
            Ok((format!("tree-{}", f[3].1.len()), f.clone()))
        }
        async fn rights_log(&self, head: &str, limit: usize) -> Result<Vec<RightsLogEntry>> {
            if *self.fail_log.lock().unwrap() {
                bail!("josh : oid not found after fetch");
            }
            self.logs.fetch_add(1, Ordering::SeqCst);
            // Commits dont l'état diffère de celui du premier parent (ou premier commit).
            let mut log = vec![];
            for (c, p) in self.first_parent(head) {
                let changed = p.first().is_none_or(|q| self.rights[q] != self.rights[&c]);
                if changed {
                    log.push(RightsLogEntry {
                        filtered: fid(&c),
                        original: c,
                        parents: p,
                    });
                }
            }
            log.truncate(limit);
            Ok(log)
        }
        async fn rules_files_of(&self, filtered: &str) -> Result<(String, Files)> {
            let c = format!("0{}", &filtered[1..]);
            self.rules_files(&c).await
        }
        async fn first_parent_history(
            &self,
            from: &str,
            limit: usize,
        ) -> Result<Vec<(String, Vec<String>)>> {
            if *self.fail_walk.lock().unwrap() {
                bail!("josh injoignable");
            }
            let mut h = self.first_parent(from);
            h.truncate(limit);
            self.walked.fetch_add(h.len(), Ordering::SeqCst);
            Ok(h)
        }
    }

    fn rev(inner: &str) -> String {
        format!(":~(history=\"no-splice\")[:rev({inner})]")
    }

    #[tokio::test]
    async fn grant_cuts_history_and_others_keep_their_filter() {
        // Octroi à claire au commit 3 de 5.
        let store =
            AclStore::with_source(Hist::linear(
                5,
                |i| if i < 3 { DIR_CLOSED } else { DIR_CLAIRE },
            ));
        let v = store.view_at(&cid(5), "claire").await.unwrap().unwrap();
        assert_eq!(v.bounds, vec![cid(3)]);
        assert_eq!(
            v.filter,
            rev(&format!("<{}:exclude[::rh/direction],_:nop", cid(3)))
        );
        // bob : aucun changement, filtre simple d'aujourd'hui, sans parcours de main.
        let b = store.view_at(&cid(5), "bob").await.unwrap().unwrap();
        assert!(b.bounds.is_empty());
        assert_eq!(b.filter, ":/:exclude[::rh/direction]");
    }

    #[tokio::test]
    async fn views_are_stable_when_someone_else_changes() {
        // bob reçoit rh/direction/ au commit 2 ; claire au commit 4.
        let src = Hist::linear(5, |i| {
            match i {
            1 => DIR_CLOSED,
            2 | 3 => DIR_BOB,
            _ => "version: 2\ninherit: false\ngrants:\n  etienne: admin\n  bob: read\n  claire: read\n",
        }
        });
        let store = AclStore::with_source(src);
        let at3 = store.view_at(&cid(3), "bob").await.unwrap().unwrap();
        let at5 = store.view_at(&cid(5), "bob").await.unwrap().unwrap();
        assert_eq!(at3, at5);
        assert_eq!(at5.bounds, vec![cid(2)]);
        // alice ne lit pas rh/direction/ : même filtre simple avant et après.
        let a3 = store.view_at(&cid(3), "alice").await.unwrap().unwrap();
        assert_eq!(a3.filter, ":/:exclude[::rh/direction]");
        assert_eq!(Some(a3), store.view_at(&cid(5), "alice").await.unwrap());
    }

    #[tokio::test]
    async fn result_is_kept_per_head_and_identity() {
        let store =
            AclStore::with_source(Hist::linear(
                4,
                |i| if i < 3 { DIR_CLOSED } else { DIR_CLAIRE },
            ));
        store.view_at(&cid(4), "claire").await.unwrap();
        let (logs, walked) = (
            store.source.logs.load(Ordering::SeqCst),
            store.source.walked.load(Ordering::SeqCst),
        );
        assert_eq!(logs, 1);
        store.view_at(&cid(4), "claire").await.unwrap();
        store.view_at(&cid(4), "bob").await.unwrap();
        assert_eq!(store.source.logs.load(Ordering::SeqCst), 1);
        assert_eq!(store.source.walked.load(Ordering::SeqCst), walked);
    }

    #[tokio::test]
    async fn linearity_is_checked_incrementally() {
        // main : 1..=40, octroi à claire au commit 2, puis 38 commits sans changement de droits.
        let mut src = Hist::linear(40, |i| if i < 2 { DIR_CLOSED } else { DIR_CLAIRE });
        src.head = Mutex::new(cid(30));
        let mut store = AclStore::with_source(src);
        store.limits.chain_page = 4;
        store.view_at(&cid(30), "claire").await.unwrap().unwrap();
        // Parcours de 30 jusqu'à 2 (pages de 4, chevauchement d'un commit par page).
        let first = store.source.walked.load(Ordering::SeqCst);
        assert!((29..=40).contains(&first), "{first}");
        // Nouvelle tête 40 : seuls les 10 nouveaux commits sont parcourus, 30 est déjà vérifié.
        store.view_at(&cid(40), "claire").await.unwrap().unwrap();
        let second = store.source.walked.load(Ordering::SeqCst) - first;
        assert!(second <= 12, "{second}");
    }

    /// Ajoute une branche fusionnée : le commit `m` devient une fusion de `m-1` et d'un commit
    /// de branche `b` (créé sur `from`).
    fn merge_at(src: &mut Hist, m: u32, from: u32) {
        let b = cid(1000 + m);
        src.parents.insert(b.clone(), vec![cid(from)]);
        src.rights.insert(b.clone(), src.rights[&cid(from)].clone());
        src.parents.insert(cid(m), vec![cid(m - 1), b]);
    }

    #[tokio::test]
    async fn merge_after_the_oldest_bound_is_refused() {
        // Octroi au commit 3, fusion au commit 5 d'une branche partie du commit 2.
        let mut src = Hist::linear(6, |i| if i < 3 { DIR_CLOSED } else { DIR_CLAIRE });
        merge_at(&mut src, 5, 2);
        let store = AclStore::with_source(src);
        assert!(matches!(
            store.view_at(&cid(6), "claire").await,
            Err(ViewError::NonLinear { periods: 2 })
        ));
        // bob, sans borne : servi normalement.
        assert!(store.view_at(&cid(6), "bob").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn merge_before_or_at_the_oldest_bound_is_accepted() {
        // Fusion au commit 3, octroi au commit 4 : fusion antérieure à la borne.
        let mut src = Hist::linear(6, |i| if i < 4 { DIR_CLOSED } else { DIR_CLAIRE });
        merge_at(&mut src, 3, 1);
        let store = AclStore::with_source(src);
        assert_eq!(
            store
                .view_at(&cid(6), "claire")
                .await
                .unwrap()
                .unwrap()
                .bounds,
            vec![cid(4)]
        );
        // Fusion qui est elle-même le commit d'octroi : ses ancêtres sont tous avant la borne.
        let mut src = Hist::linear(6, |i| if i < 4 { DIR_CLOSED } else { DIR_CLAIRE });
        merge_at(&mut src, 4, 1);
        let store = AclStore::with_source(src);
        assert!(store.view_at(&cid(6), "claire").await.is_ok());
    }

    #[tokio::test]
    async fn bound_out_of_reach_is_refused() {
        // Parcours plafonné à 3 commits : la borne (commit 2) n'est pas atteinte depuis 8.
        let mut store =
            AclStore::with_source(Hist::linear(
                8,
                |i| if i < 2 { DIR_CLOSED } else { DIR_CLAIRE },
            ));
        store.limits.chain_walk = 3;
        assert!(matches!(
            store.view_at(&cid(8), "claire").await,
            Err(ViewError::NonLinear { .. })
        ));
    }

    #[tokio::test]
    async fn truncated_rights_history_gives_a_narrower_view() {
        // Quatre changements de droits, lecture limitée aux deux plus récents.
        let mut store = AclStore::with_source(Hist::linear(4, |i| match i {
            1 | 3 => DIR_CLOSED,
            _ => DIR_CLAIRE,
        }));
        store.limits.rights_log = 2;
        // alice : rien d'antérieur au plus ancien état lu (commit 3).
        let a = store.view_at(&cid(4), "alice").await.unwrap().unwrap();
        assert_eq!(a.bounds, vec![cid(3)]);
        assert_eq!(
            a.filter,
            rev(&format!("<{}:empty,_:exclude[::rh/direction]", cid(3)))
        );
        // claire : octroi au commit 4, après le plus ancien état lu.
        let c = store.view_at(&cid(4), "claire").await.unwrap().unwrap();
        assert_eq!(c.bounds, vec![cid(3), cid(4)]);
    }

    #[tokio::test]
    async fn josh_failures_refuse_and_are_not_remembered() {
        let store =
            AclStore::with_source(Hist::linear(
                3,
                |i| if i < 2 { DIR_CLOSED } else { DIR_CLAIRE },
            ));
        // Interface de requêtes en échec (par exemple commit que josh n'a pas encore vu).
        *store.source.fail_log.lock().unwrap() = true;
        for u in ["claire", "bob"] {
            assert!(matches!(
                store.view_at(&cid(3), u).await,
                Err(ViewError::Rules(RulesError::Unavailable(_)))
            ));
        }
        *store.source.fail_log.lock().unwrap() = false;
        // Parcours de main en échec : seule l'identité qui a une borne est refusée.
        *store.source.fail_walk.lock().unwrap() = true;
        assert!(store.view_at(&cid(3), "bob").await.unwrap().is_some());
        assert!(matches!(
            store.view_at(&cid(3), "claire").await,
            Err(ViewError::Rules(RulesError::Unavailable(_)))
        ));
        *store.source.fail_walk.lock().unwrap() = false;
        assert_eq!(
            store
                .view_at(&cid(3), "claire")
                .await
                .unwrap()
                .unwrap()
                .bounds,
            vec![cid(2)]
        );
    }

    #[test]
    fn renames_pair_same_content_same_name_first() {
        let s = |p: &str, h: &str| (p.to_string(), h.to_string());
        // Même contenu : d'abord le même nom de fichier, puis l'ordre des noms.
        let deleted = vec![s("a/x.md", "h1"), s("a/y.md", "h1"), s("a/z.md", "h2")];
        let added = vec![s("b/y.md", "h1"), s("b/w.md", "h1"), s("b/z.md", "h3")];
        assert_eq!(
            pair_renames(&deleted, &added),
            vec![
                ("a/x.md".to_string(), "b/w.md".to_string()),
                ("a/y.md".to_string(), "b/y.md".to_string()),
            ]
        );
        // Plus de suppressions que d'ajouts : les suppressions sans contrepartie restent seules.
        assert_eq!(
            pair_renames(&[s("a", "h"), s("b", "h")], &[s("c", "h")]),
            vec![("a".to_string(), "c".to_string())]
        );
        assert!(pair_renames(&[s("a", "h")], &[s("b", "autre")]).is_empty());
    }

    #[test]
    fn graphql_renames_parsing() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let data: serde_json::Value = serde_json::from_str(&format!(
            r#"{{"rev":{{"history":[
                {{"hash":"{a}","parents":[{{"hash":"{b}"}}],"changedFiles":[
                    {{"from":{{"path":"rh/a.md","hash":"h1"}},"to":null}},
                    {{"from":null,"to":{{"path":"dev/a.md","hash":"h1"}}}},
                    {{"from":{{"path":"dev/n.md","hash":"h2"}},"to":{{"path":"dev/n.md","hash":"h3"}}}}]}},
                {{"hash":"{b}","parents":[],"changedFiles":[]}}]}}}}"#
        ))
        .unwrap();
        let r = parse_renames(&data).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].commit, a);
        assert_eq!(r[0].parents, vec![b.clone()]);
        assert_eq!(
            r[0].renames,
            vec![("rh/a.md".to_string(), "dev/a.md".to_string())]
        );
        assert!(r[1].renames.is_empty() && r[1].parents.is_empty());
        let bad: serde_json::Value =
            serde_json::from_str(r#"{"rev":{"history":[{"hash":"x","parents":[]}]}}"#).unwrap();
        assert!(parse_renames(&bad).is_err());
    }

    #[test]
    fn graphql_rights_log_parsing() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let o = "0".repeat(40);
        let data: serde_json::Value = serde_json::from_str(&format!(
            r#"{{"rev":{{"rev":{{"history":[
                {{"hash":"{a}","rev":{{"hash":"{b}","parents":[{{"hash":"{o}"}}]}}}},
                {{"hash":"{o}","rev":{{"hash":"{o}","parents":[]}}}}]}}}}}}"#
        ))
        .unwrap();
        let log = parse_rights_log(&data).unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].filtered, a);
        assert_eq!(log[0].original, b);
        assert_eq!(log[0].parents, vec![o.clone()]);
        assert!(log[1].parents.is_empty());
        let bad: serde_json::Value = serde_json::from_str(
            r#"{"rev":{"rev":{"history":[{"hash":"x","rev":{"hash":"y","parents":[]}}]}}}"#,
        )
        .unwrap();
        assert!(parse_rights_log(&bad).is_err());
        let fp: serde_json::Value = serde_json::from_str(&format!(
            r#"{{"rev":{{"history":[{{"hash":"{a}","parents":[{{"hash":"{b}"}},{{"hash":"{o}"}}]}}]}}}}"#
        ))
        .unwrap();
        assert_eq!(
            parse_first_parent(&fp).unwrap(),
            vec![(a.clone(), vec![b.clone(), o.clone()])]
        );
    }
}
