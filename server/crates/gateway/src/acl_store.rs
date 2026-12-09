//! Chargement des règles via Josh, avec cache indexé par tree id.
//!
//! La passerelle clone sa propre vue `ACL_FILTER` (uniquement `.permissions` et `.org/`)
//! dans un dépôt nu local. Le tree id de cette vue ne change que si une règle change.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use acl::{Acl, ACL_FILTER};
use anyhow::{bail, Context, Result};
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::config::Config;

const LOCAL_REF: &str = "refs/git-acl/acl";

pub struct AclStore {
    git_dir: PathBuf,
    url: String,
    branch: String,
    ttl: std::time::Duration,
    upstream_auth: Option<String>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    checked_at: Option<Instant>,
    tree: Option<String>,
    acl: Option<Arc<Acl>>,
}

impl AclStore {
    pub async fn new(cfg: &Config) -> Result<Self> {
        let git_dir = cfg.state_dir.join("acl.git");
        if !git_dir.join("HEAD").exists() {
            tokio::fs::create_dir_all(&git_dir).await?;
            run(Command::new("git")
                .args(["init", "--bare", "-q"])
                .arg(&git_dir))
            .await?;
        }
        Ok(AclStore {
            git_dir,
            url: cfg.josh_repo_url(ACL_FILTER),
            branch: cfg.branch.clone(),
            ttl: cfg.acl_ttl,
            upstream_auth: cfg.upstream_auth.clone(),
            state: Mutex::new(State::default()),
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

    /// Règles courantes. Rafraîchies au plus toutes les `ttl`.
    /// En cas d'échec, on garde les dernières règles valides ; sans elles, on échoue (fermé).
    pub async fn current(&self) -> Result<Arc<Acl>> {
        let mut st = self.state.lock().await;
        if let (Some(at), Some(acl)) = (st.checked_at, &st.acl) {
            if at.elapsed() < self.ttl {
                return Ok(acl.clone());
            }
        }
        match self.refresh(&mut st).await {
            Ok(acl) => Ok(acl),
            Err(e) => match st.acl.clone() {
                Some(acl) => {
                    tracing::error!(
                        "règles non rafraîchies, dernières règles valides conservées : {e:#}"
                    );
                    st.checked_at = Some(Instant::now());
                    Ok(acl)
                }
                None => Err(e),
            },
        }
    }

    async fn refresh(&self, st: &mut State) -> Result<Arc<Acl>> {
        let refspec = format!("+refs/heads/{}:{LOCAL_REF}", self.branch);
        run(self
            .git()
            .args(["fetch", "--quiet", "--no-tags", &self.url, &refspec]))
        .await
        .context("fetch des règles via Josh")?;
        let tree = run(self
            .git()
            .args(["rev-parse", &format!("{LOCAL_REF}^{{tree}}")]))
        .await?;
        let tree = tree.trim().to_string();

        if let (Some(old), Some(acl)) = (&st.tree, &st.acl) {
            if *old == tree {
                st.checked_at = Some(Instant::now());
                return Ok(acl.clone());
            }
        }

        let files = self.read_tree(&tree).await?;
        let acl = Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str())))
            .map_err(|e| anyhow::anyhow!("règles invalides dans le tree {tree} : {e}"))?;
        tracing::info!(tree = %tree, files = files.len(), "règles chargées");
        let acl = Arc::new(acl);
        st.tree = Some(tree);
        st.acl = Some(acl.clone());
        st.checked_at = Some(Instant::now());
        Ok(acl)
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
