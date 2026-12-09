//! Tête de la branche servie et règles d'accès à un commit donné, lues par josh.
//!
//! Pour chaque requête, la passerelle lit une seule fois la tête H (identifiant d'origine)
//! puis les règles **du commit H**, par l'adresse de josh épinglée sur H
//! (`…/<dépôt>.git@<H>:[::**/.permissions,::.org/].git`). Les règles d'un commit ne changent
//! jamais : la mémoire est rangée par H, sans durée de vie, de taille bornée. Des règles
//! invalides à H sont un refus (503) : jamais de repli sur les règles d'un autre commit.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use acl::{Acl, ACL_FILTER};
use anyhow::{bail, Context, Result};
use tokio::process::Command;

use crate::config::Config;

/// Nombre de commits dont les règles sont gardées en mémoire.
const HEADS_KEPT: usize = 256;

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

pub struct AclStore<S> {
    pub(crate) source: S,
    /// Règles par commit H (valides ou invalides ; jamais les erreurs de lecture).
    by_head: Mutex<Bounded<String, Rules>>,
    /// Règles déjà lues par arbre de la vue des droits : un commit qui ne touche pas aux
    /// droits ne relit pas les fichiers.
    by_tree: Mutex<Bounded<String, Rules>>,
    /// Une seule lecture de règles à la fois (dépôt local partagé).
    loading: tokio::sync::Mutex<()>,
}

impl<S: RulesSource> AclStore<S> {
    pub fn with_source(source: S) -> Self {
        AclStore {
            source,
            by_head: Mutex::new(Bounded::new(HEADS_KEPT)),
            by_tree: Mutex::new(Bounded::new(HEADS_KEPT)),
            loading: tokio::sync::Mutex::new(()),
        }
    }

    /// Tête actuelle, lue par josh à chaque appel.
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
        let _guard = self.loading.lock().await;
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

/// Lecture par josh : tête par son interface de requêtes, règles par `git fetch` de l'adresse
/// épinglée sur H, dans un dépôt nu local.
pub struct JoshSource {
    git_dir: PathBuf,
    josh_url: String,
    repo: String,
    branch: String,
    upstream_auth: Option<String>,
    http: reqwest::Client,
}

const LOCAL_REF: &str = "refs/git-acl/acl";

impl JoshSource {
    pub async fn new(cfg: &Config, http: reqwest::Client) -> Result<Self> {
        let git_dir = cfg.state_dir.join("acl.git");
        if !git_dir.join("HEAD").exists() {
            tokio::fs::create_dir_all(&git_dir).await?;
            run(Command::new("git")
                .args(["init", "--bare", "-q"])
                .arg(&git_dir))
            .await?;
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

    fn git(&self) -> Command {
        let mut c = Command::new("git");
        c.arg("--git-dir").arg(&self.git_dir);
        // Passé par l'environnement pour ne pas exposer le token dans la liste des processus.
        if let Some(auth) = &self.upstream_auth {
            c.env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "http.extraHeader")
                .env("GIT_CONFIG_VALUE_0", format!("Authorization: {auth}"));
        }
        c.env("GIT_TERMINAL_PROMPT", "0");
        c
    }

    async fn read_tree(&self, tree: &str) -> Result<Vec<(String, String)>> {
        let listing = run(self.git().args(["ls-tree", "-r", "-z", tree])).await?;
        let mut files = Vec::new();
        for entry in listing.split('\0').filter(|e| !e.is_empty()) {
            // "<mode> <type> <sha>\t<path>"
            let (meta, path) = entry
                .split_once('\t')
                .context("sortie ls-tree inattendue")?;
            let mut parts = meta.split(' ');
            let (_mode, kind, sha) = (parts.next(), parts.next(), parts.next());
            if kind != Some("blob") {
                continue;
            }
            let sha = sha.context("sortie ls-tree inattendue")?;
            let text = run(self.git().args(["cat-file", "blob", sha])).await?;
            files.push((path.to_string(), text));
        }
        Ok(files)
    }
}

pub fn is_commit_id(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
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
            req = req.header("authorization", auth.as_str());
        }
        let resp = req.send().await.context("josh injoignable (tête)")?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            bail!(
                "josh a répondu {status} à la lecture de la tête : {}",
                String::from_utf8_lossy(&body).trim()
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
}

async fn run(cmd: &mut Command) -> Result<String> {
    let out = cmd.output().await?;
    if !out.status.success() {
        // Seulement les arguments : le Debug de Command afficherait aussi l'env (donc le token).
        let args: Vec<_> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        bail!(
            "git {} a échoué : {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    String::from_utf8(out.stdout).context("sortie git non UTF-8")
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
}
