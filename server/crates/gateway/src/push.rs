//! Envoi (push) : contrôle complet par la passerelle, puis écriture par josh.
//!
//! `GET info/refs?service=git-receive-pack` annonce la seule branche servie, à l'identifiant de
//! la vue de l'identité au commit H (sans options de push). `POST git-receive-pack` :
//!
//! 1. taille, lecture des commandes ; refus des options de push, de toute référence autre que
//!    la branche servie et de sa suppression (`branche`) ;
//! 2. lecture de H, des règles de H, de la vue de l'identité à H, de tous les chemins amont à H
//!    et des fichiers de droits de H ;
//! 3. dépôt nu temporaire (`state_dir/pushes/`, mode 0700, supprimé à la fin) ;
//! 4. récupération de la vue épinglée sur H (base V) ;
//! 5. ancien identifiant annoncé par le client = V, sinon `avance-rapide` ;
//! 6. lecture du paquet reçu (`git index-pack`) ;
//! 7. le nouveau commit descend de V (`avance-rapide`), un seul parent par commit (`fusion`) ;
//! 8. changements de chaque nouveau commit, du plus ancien au plus récent, contrôlés par
//!    `acl::push_policy::check_push` (tout ou rien) ;
//! 9. écriture : chaque commit est rejoué sur l'arbre complet de H (mêmes auteur, dates et
//!    message ; premier parent H), puis transmis à josh par son adresse sans filtre épinglée sur
//!    H, identifiants de service passés par l'environnement, jamais d'option de push. L'amont
//!    n'accepte qu'une avance rapide : si `main` a bougé depuis H, rien n'est écrit. (Poussé dans
//!    la vue filtrée, josh rattacherait le commit au plus ancien commit amont de même vue, et
//!    tout push suivant un commit invisible pour l'identité échouerait.)
//! 10. relecture de la tête : succès si le commit poussé est la vue de l'identité à la nouvelle
//!     tête ; sinon `amont` (jamais le message de josh ou de l'amont).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

use acl::push_policy::{
    self, check_push, needs_text, render_refusals, Change, Code, Entry, PushCommit, PushContext,
    Refusal, MAX_RIGHTS_FILE_BYTES, MODE_GITLINK,
};
use anyhow::{bail, Context, Result};
use axum::body::Body;
use axum::http::{header, Request, Response, StatusCode};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::acl_store::RulesSource;
use crate::pktline::{self, ReceiveRequest};
use crate::proxy::{
    bad_gateway, current_head, filter_at, no_store, pinned_advertisement, text, unavailable, App,
    JOSH_HARDENED,
};

/// Filtre josh neutre : le dépôt amont tel quel.
const UNFILTERED: &str = ":/";
const ZERO_ID: &str = "0000000000000000000000000000000000000000";
/// Marge pour les commandes au-delà de la taille maximale du paquet.
const COMMANDS_SLACK: usize = 1 << 20;
/// Motif de `ng` affiché par git (`! [remote rejected] main -> main (…)`).
const NG_REASON: &str = "refusé par git-acl";

/// `GET info/refs?service=git-receive-pack`.
pub async fn advertise<S: RulesSource>(app: &App<S>, user: &str) -> Response<Body> {
    if app.josh.load(Ordering::SeqCst) != JOSH_HARDENED {
        return unavailable();
    }
    let head = match current_head(app).await {
        Ok(h) => h,
        Err(r) => return r,
    };
    let filter = match filter_at(app, user, &head).await {
        Ok(f) => f,
        Err(r) => return r,
    };
    let adv = match pinned_advertisement(app, user, &head, &filter).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    tracing::info!(%user, %head, rest = %"info/refs", "push : annonce");
    no_store(
        Response::builder()
            .status(StatusCode::OK)
            .header(
                header::CONTENT_TYPE,
                "application/x-git-receive-pack-advertisement",
            )
            .body(Body::from(pktline::build_receive_advertisement(
                &app.cfg.branch,
                adv.tip.as_deref(),
            )))
            .unwrap(),
    )
}

/// Réponse d'un envoi lu : rapport par référence, messages en bande 2.
struct Outcome {
    sideband: bool,
    report: bool,
    refs: Vec<String>,
}

impl Outcome {
    fn respond(&self, refusals: &[Refusal]) -> Response<Body> {
        let refs: Vec<(String, Result<(), String>)> = self
            .refs
            .iter()
            .map(|r| {
                let res = if refusals.is_empty() {
                    Ok(())
                } else {
                    Err(NG_REASON.to_string())
                };
                (r.clone(), res)
            })
            .collect();
        let body = pktline::receive_result(
            self.sideband,
            self.report,
            &render_refusals(refusals),
            &refs,
        );
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(
                    header::CONTENT_TYPE,
                    "application/x-git-receive-pack-result",
                )
                .body(Body::from(body))
                .unwrap(),
        )
    }
}

/// `POST git-receive-pack`.
pub async fn receive<S: RulesSource>(
    app: &App<S>,
    user: &str,
    req: Request<Body>,
) -> Response<Body> {
    if app.josh.load(Ordering::SeqCst) != JOSH_HARDENED {
        tracing::warn!(%user, "push avant toute vérification du durcissement de josh");
        return unavailable();
    }
    let branch_ref = format!("refs/heads/{}", app.cfg.branch);
    let max_push = usize::try_from(app.cfg.max_push_bytes).unwrap_or(usize::MAX);
    let (parts, body) = req.into_parts();
    let encoding = parts
        .headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let raw = match axum::body::to_bytes(body, max_push.saturating_add(COMMANDS_SLACK)).await {
        Ok(b) => b,
        Err(_) => {
            tracing::info!(%user, "push trop gros");
            return too_big(&branch_ref);
        }
    };
    let plain = match pktline::decode_body(
        &raw,
        encoding.as_deref(),
        max_push.saturating_add(COMMANDS_SLACK),
    ) {
        Ok(b) => b,
        Err(pktline::PktError::TooLarge) => return too_big(&branch_ref),
        Err(e) => {
            tracing::info!(%user, "push illisible : {e}");
            return text(StatusCode::BAD_REQUEST, "git-acl : demande illisible");
        }
    };
    drop(raw);
    if plain.as_slice() == b"0000" {
        // Sonde de git avant un gros envoi (corps « 0000 ») : vérifie seulement l'accès.
        return no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(
                    header::CONTENT_TYPE,
                    "application/x-git-receive-pack-result",
                )
                .body(Body::empty())
                .unwrap(),
        );
    }
    let request = match pktline::parse_receive_request(&plain) {
        Ok(r) => r,
        Err(e) => {
            tracing::info!(%user, "push illisible : {e}");
            return text(StatusCode::BAD_REQUEST, "git-acl : demande illisible");
        }
    };
    let outcome = Outcome {
        sideband: request.has_cap("side-band-64k"),
        report: request.has_cap("report-status"),
        refs: request.commands.iter().map(|c| c.name.clone()).collect(),
    };
    if request.pack.len() as u64 > app.cfg.max_push_bytes {
        let refs: Vec<Refusal> = request
            .commands
            .iter()
            .map(|c| Refusal::new(c.name.clone(), Code::PushTropGros))
            .collect();
        return outcome.respond(&refs);
    }

    // 1. Commandes.
    let mut refusals = Vec::new();
    for c in &request.commands {
        if request.push_options || c.name != branch_ref || c.is_delete() {
            refusals.push(Refusal::new(c.name.clone(), Code::Branche));
        }
    }
    if request.shallow && refusals.is_empty() {
        refusals.push(Refusal::new(branch_ref.clone(), Code::AvanceRapide));
    }
    if !refusals.is_empty() {
        tracing::info!(%user, "push refusé : {}", codes(&refusals));
        return outcome.respond(&refusals);
    }
    let command = request.commands[0].clone();
    if request.commands.len() != 1 {
        // Deux commandes sur la même référence.
        return outcome.respond(&[Refusal::new(branch_ref, Code::Branche)]);
    }

    match run_push(app, user, &command, &request).await {
        Ok(Verdict::Accepted { head, new }) => {
            tracing::info!(%user, base = %head, commit = %new, "push accepté");
            outcome.respond(&[])
        }
        Ok(Verdict::Refused(r)) => {
            tracing::info!(%user, "push refusé : {}", codes(&r));
            outcome.respond(&r)
        }
        Ok(Verdict::Http(resp)) => resp,
        Err(e) => {
            tracing::error!(%user, "push impossible : {e:#}");
            bad_gateway()
        }
    }
}

fn codes(r: &[Refusal]) -> String {
    let mut c: Vec<&str> = r.iter().map(|r| r.code.as_str()).collect();
    c.dedup();
    format!("{} motif(s) : {}", r.len(), c.join(", "))
}

fn too_big(branch_ref: &str) -> Response<Body> {
    // Corps non lu en entier : pas de rapport possible, le client affiche la ligne d'erreur.
    text(
        StatusCode::PAYLOAD_TOO_LARGE,
        &Refusal::new(branch_ref, Code::PushTropGros).line(),
    )
}

enum Verdict {
    Accepted { head: String, new: String },
    Refused(Vec<Refusal>),
    Http(Response<Body>),
}

async fn run_push<S: RulesSource>(
    app: &App<S>,
    user: &str,
    cmd: &pktline::RefCommand,
    request: &ReceiveRequest<'_>,
) -> Result<Verdict> {
    let branch_ref = cmd.name.clone();
    let refuse = |code: Code| {
        Ok(Verdict::Refused(vec![Refusal::new(
            branch_ref.clone(),
            code,
        )]))
    };

    // 2. Commit de base H, règles, vue, chemins amont, fichiers de droits.
    let head = match current_head(app).await {
        Ok(h) => h,
        Err(r) => return Ok(Verdict::Http(r)),
    };
    let acl = match app.store.rules_at(&head).await {
        Ok(a) => a,
        Err(e) => {
            tracing::error!(%user, %head, "push : {e}");
            return Ok(Verdict::Http(unavailable()));
        }
    };
    let filter = match filter_at(app, user, &head).await {
        Ok(f) => f,
        Err(r) => return Ok(Verdict::Http(r)),
    };
    let upstream_paths = match app.store.all_paths_at(&head).await {
        Ok(p) => p,
        Err(e) => {
            tracing::error!(%user, %head, "push : {e}");
            return Ok(Verdict::Http(unavailable()));
        }
    };
    let base_rights = match app.store.rights_files_at(&head).await {
        Ok(f) => f,
        Err(e) => {
            tracing::error!(%user, %head, "push : {e}");
            return Ok(Verdict::Http(unavailable()));
        }
    };

    // 3. Dépôt temporaire.
    let work = Work::new(&app.cfg.state_dir, app.cfg.upstream_auth.clone()).await?;
    let pinned = git_url(&app.cfg.josh_pinned_url(&head, &filter));

    // 4. Vue de l'identité à H.
    let adv = match pinned_advertisement(app, user, &head, &filter).await {
        Ok(a) => a,
        Err(r) => return Ok(Verdict::Http(r)),
    };
    let base = adv.tip.clone();
    if let Some(v) = &base {
        let refspec = format!("+refs/heads/_{head}:refs/heads/base");
        work.run(&[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            &pinned,
            &refspec,
        ])
        .await
        .context("récupération de la vue épinglée")?;
        let got = work.run(&["rev-parse", "refs/heads/base"]).await?;
        if got.trim() != v {
            bail!("vue récupérée {} différente de l'annonce {v}", got.trim());
        }
    }

    // 5. Ancien identifiant = vue à H.
    let expected_old = base.clone().unwrap_or_else(|| ZERO_ID.to_string());
    if cmd.old != expected_old {
        return refuse(Code::AvanceRapide);
    }

    // 6. Paquet reçu.
    if !request.pack.is_empty() {
        work.index_pack(request.pack).await?;
    }
    if work.object_type(&cmd.new).await.as_deref() != Some("commit") {
        return refuse(Code::AvanceRapide);
    }

    // 7. Descendance et historique linéaire.
    if let Some(v) = &base {
        if !work.is_ancestor(v, &cmd.new).await? {
            return refuse(Code::AvanceRapide);
        }
    }
    let mut list = vec![
        "rev-list",
        "--reverse",
        "--topo-order",
        "--parents",
        cmd.new.as_str(),
    ];
    let not_base;
    if let Some(v) = &base {
        not_base = format!("^{v}");
        list.push(&not_base);
    }
    let listing = work.run(&list).await?;
    let mut commits: Vec<(String, Option<String>)> = Vec::new();
    for (i, line) in listing.lines().enumerate() {
        let mut ids = line.split(' ');
        let id = ids.next().context("rev-list vide")?.to_string();
        let parents: Vec<&str> = ids.collect();
        match parents.len() {
            1 => commits.push((id, Some(parents[0].to_string()))),
            0 if base.is_none() && i == 0 => commits.push((id, None)),
            _ => return refuse(Code::Fusion),
        }
    }
    if commits.is_empty() {
        // Rien de nouveau : le client annonce déjà la vue.
        return refuse(Code::AvanceRapide);
    }

    // 8. Changements, contrôle tout ou rien.
    let mut pushed = Vec::with_capacity(commits.len());
    for (id, parent) in &commits {
        pushed.push(PushCommit {
            id: id.clone(),
            changes: work.changes(parent.as_deref(), id).await?,
        });
    }
    let ctx = PushContext {
        user,
        base: &acl,
        base_rights: &base_rights,
        upstream_paths: &upstream_paths,
        max_file_bytes: app.cfg.max_file_bytes,
    };
    let refusals = check_push(&ctx, &pushed);
    if !refusals.is_empty() {
        return Ok(Verdict::Refused(refusals));
    }

    // 9. Rejeu sur H, puis écriture par josh sans filtre, épinglée sur H.
    let upstream = git_url(&app.cfg.josh_pinned_url(&head, UNFILTERED));
    let refspec = format!("+refs/heads/_{head}:refs/heads/amont");
    work.run(&[
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--depth=1",
        &upstream,
        &refspec,
    ])
    .await
    .context("récupération de H")?;
    let tip = work.replay_on(&head, &pushed).await?;
    let target = format!("{tip}:refs/heads/{}", app.cfg.branch);
    let written = work
        .run(&["push", "--quiet", "--no-verify", &upstream, &target])
        .await;
    if let Err(e) = &written {
        // Le message de josh ou de l'amont reste au journal, jamais transmis au client.
        tracing::warn!(%user, %head, "écriture refusée par josh : {e:#}");
    }

    // 10. Relecture de la tête.
    let after = match app.store.head().await {
        Ok(h) => h,
        Err(e) => {
            tracing::error!(%user, "tête illisible après l'écriture : {e}");
            return Ok(Verdict::Refused(vec![Refusal::new(
                branch_ref,
                Code::Amont,
            )]));
        }
    };
    if written.is_ok() {
        if after != head {
            let view_after = match filter_at(app, user, &after).await {
                Ok(f) => pinned_advertisement(app, user, &after, &f).await.ok(),
                Err(_) => None,
            };
            if after != tip {
                tracing::warn!(%user, base = %head, %after, %tip, "tête amont différente du commit rejoué");
            }
            if view_after.and_then(|a| a.tip).as_deref() == Some(cmd.new.as_str()) {
                return Ok(Verdict::Accepted {
                    head,
                    new: cmd.new.clone(),
                });
            }
        }
        tracing::error!(
            %user, base = %head, %after, commit = %cmd.new,
            "ALERTE : écriture acceptée par josh mais le commit poussé n'est pas la vue à la nouvelle tête"
        );
        return Ok(Verdict::Refused(vec![Refusal::new(
            branch_ref,
            Code::Amont,
        )]));
    }
    if after != head {
        // main a bougé pendant le push : josh a refusé d'écrire sur une base dépassée.
        return Ok(Verdict::Refused(vec![Refusal::with(
            branch_ref,
            Code::Amont,
            push_policy::MAIN_MOVED,
        )]));
    }
    Ok(Verdict::Refused(vec![Refusal::new(
        branch_ref,
        Code::Amont,
    )]))
}

/// Adresse pour la ligne de commande de git : les caractères du filtre que curl refuse dans une
/// URL (guillemets, chevrons, espaces…) sont encodés en `%XX`, comme le fait le client HTTP de
/// la passerelle pour les autres requêtes ; josh les décode.
fn git_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        match c {
            ' ' | '"' | '#' | '<' | '>' | '`' | '{' | '}' | '|' | '\\' | '^' => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
            c if c.is_ascii_control() || !c.is_ascii() => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
            c => out.push(c),
        }
    }
    out
}

static WORK_SEQ: AtomicU64 = AtomicU64::new(0);

/// Dépôt nu temporaire d'un push, supprimé à la fin.
struct Work {
    dir: PathBuf,
    upstream_auth: Option<String>,
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Work {
    async fn new(state_dir: &Path, upstream_auth: Option<String>) -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let root = state_dir.join("pushes");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)
            .with_context(|| format!("création de {}", root.display()))?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let name = format!(
            "{}-{}-{nanos}",
            std::process::id(),
            WORK_SEQ.fetch_add(1, Ordering::SeqCst)
        );
        let dir = root.join(name);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .with_context(|| format!("création de {}", dir.display()))?;
        let work = Work { dir, upstream_auth };
        work.run(&["init", "--bare", "--quiet"]).await?;
        Ok(work)
    }

    /// `git` isolé : aucune configuration globale ou système (ni option de push, ni aide aux
    /// identifiants), identifiants de service par l'environnement, jamais dans les arguments.
    fn git(&self) -> Command {
        let mut c = Command::new("git");
        c.arg("--git-dir").arg(&self.dir);
        c.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE");
        let mut config = vec![
            ("gc.auto".to_string(), "0".to_string()),
            ("core.hooksPath".to_string(), "/dev/null".to_string()),
            ("receive.autogc".to_string(), "false".to_string()),
        ];
        if let Some(auth) = &self.upstream_auth {
            config.push(("http.extraHeader".into(), format!("Authorization: {auth}")));
        }
        c.env("GIT_CONFIG_COUNT", config.len().to_string());
        for (i, (k, v)) in config.into_iter().enumerate() {
            c.env(format!("GIT_CONFIG_KEY_{i}"), k)
                .env(format!("GIT_CONFIG_VALUE_{i}"), v);
        }
        c.stdin(Stdio::null());
        c
    }

    async fn run(&self, args: &[&str]) -> Result<String> {
        let out = self.git().args(args).output().await?;
        if !out.status.success() {
            bail!(
                "git {} a échoué : {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        String::from_utf8(out.stdout).context("sortie git non UTF-8")
    }

    async fn run_bytes(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
        let mut child = self
            .git()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().context("entrée de git")?;
        let input = input.to_vec();
        let writer = tokio::spawn(async move {
            let r = stdin.write_all(&input).await;
            drop(stdin);
            r
        });
        let out = child.wait_with_output().await?;
        let _ = writer.await;
        if !out.status.success() {
            bail!(
                "git {} a échoué : {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(out.stdout)
    }

    /// `git` avec l'index temporaire du rejeu.
    async fn run_index(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
        let mut child = self
            .git()
            .env("GIT_INDEX_FILE", self.dir.join("index-rejeu"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().context("entrée de git")?;
        let input = input.to_vec();
        let writer = tokio::spawn(async move {
            let r = stdin.write_all(&input).await;
            drop(stdin);
            r
        });
        let out = child.wait_with_output().await?;
        let _ = writer.await;
        if !out.status.success() {
            bail!(
                "git {} a échoué : {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(out.stdout)
    }

    /// Rejoue les commits poussés sur l'arbre complet de `head` : chaque commit garde ses
    /// en-têtes (auteur, dates, message…) et reçoit l'arbre de son parent rejoué modifié par ses
    /// seuls changements ; le premier a `head` pour unique parent. Les suppressions passent en
    /// premier (un fichier remplacé par un dossier, ou l'inverse) ; un fichier qui prendrait la
    /// place d'un dossier existant, ou l'inverse, fait échouer le rejeu au lieu d'écraser un
    /// contenu de H. Rend le dernier commit.
    async fn replay_on(&self, head: &str, pushed: &[PushCommit]) -> Result<String> {
        self.run_index(&["read-tree", head], b"")
            .await
            .context("lecture de l'arbre de H")?;
        let listing = self.run_index(&["ls-files", "-z"], b"").await?;
        let mut tree = PathSet::default();
        for path in listing.split(|b| *b == 0).filter(|p| !p.is_empty()) {
            tree.insert(&String::from_utf8_lossy(path));
        }
        let mut parent = head.to_string();
        for c in pushed {
            let mut list = Vec::new();
            for ch in c.changes.iter().filter(|ch| ch.new.is_none()) {
                tree.remove(&ch.path);
                list.extend_from_slice(format!("0 {ZERO_ID}\t{}", ch.path).as_bytes());
                list.push(0);
            }
            for ch in &c.changes {
                if let Some(e) = &ch.new {
                    if tree.conflicts(&ch.path) {
                        bail!("rejeu : {} heurte un dossier ou un fichier de H", ch.path);
                    }
                    tree.insert(&ch.path);
                    list.extend_from_slice(
                        format!("{:o} {}\t{}", e.mode, e.oid, ch.path).as_bytes(),
                    );
                    list.push(0);
                }
            }
            if !list.is_empty() {
                self.run_index(&["update-index", "-z", "--index-info"], &list)
                    .await
                    .context("rejeu des changements")?;
            }
            let tree = self.run_index(&["write-tree"], b"").await?;
            let tree = String::from_utf8(tree)?.trim().to_string();
            let raw = self.run_bytes(&["cat-file", "commit", &c.id], b"").await?;
            let object = rewrite_commit(&raw, &tree, &parent)?;
            let id = self
                .run_bytes(&["hash-object", "-t", "commit", "-w", "--stdin"], &object)
                .await?;
            parent = String::from_utf8(id)?.trim().to_string();
        }
        Ok(parent)
    }

    async fn index_pack(&self, pack: &[u8]) -> Result<()> {
        self.run_bytes(&["index-pack", "--stdin", "--fix-thin"], pack)
            .await
            .context("paquet reçu illisible")?;
        Ok(())
    }

    async fn object_type(&self, id: &str) -> Option<String> {
        self.run(&["cat-file", "-t", id])
            .await
            .ok()
            .map(|t| t.trim().to_string())
    }

    async fn is_ancestor(&self, a: &str, b: &str) -> Result<bool> {
        let st = self
            .git()
            .args(["merge-base", "--is-ancestor", a, b])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await?;
        match st.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => bail!("git merge-base a échoué"),
        }
    }

    /// Changements de `commit` par rapport à `parent` (ou à l'arbre vide).
    async fn changes(&self, parent: Option<&str>, commit: &str) -> Result<Vec<Change>> {
        let mut args = vec![
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--no-commit-id",
            "--raw",
        ];
        match parent {
            Some(p) => {
                args.push(p);
                args.push(commit);
            }
            None => {
                args.push("--root");
                args.push(commit);
            }
        }
        let out = self.run_bytes(&args, b"").await?;
        let raw = parse_raw_diff(&out)?;
        // Tailles par un seul `cat-file --batch-check`.
        let mut oids: Vec<&str> = Vec::new();
        for d in &raw {
            for (mode, oid) in [(d.old_mode, &d.old_oid), (d.new_mode, &d.new_oid)] {
                if mode != 0 && mode != MODE_GITLINK && oid != ZERO_ID {
                    oids.push(oid);
                }
            }
        }
        let sizes = self.sizes(&oids).await?;
        let mut changes = Vec::with_capacity(raw.len());
        for d in raw {
            let old = self.entry(d.old_mode, &d.old_oid, &sizes, None).await?;
            let new = self
                .entry(d.new_mode, &d.new_oid, &sizes, Some(&d.path))
                .await?;
            changes.push(Change {
                path: d.path,
                old,
                new,
            });
        }
        Ok(changes)
    }

    async fn entry(
        &self,
        mode: u32,
        oid: &str,
        sizes: &HashMap<String, u64>,
        text_of: Option<&str>,
    ) -> Result<Option<Entry>> {
        if mode == 0 {
            return Ok(None);
        }
        let size = sizes.get(oid).copied().unwrap_or(0);
        let text = match text_of {
            Some(path)
                if needs_text(path) && mode != MODE_GITLINK && size <= MAX_RIGHTS_FILE_BYTES =>
            {
                let bytes = self.run_bytes(&["cat-file", "blob", oid], b"").await?;
                String::from_utf8(bytes).ok()
            }
            _ => None,
        };
        Ok(Some(Entry {
            mode,
            oid: oid.to_string(),
            size,
            text,
        }))
    }

    async fn sizes(&self, oids: &[&str]) -> Result<HashMap<String, u64>> {
        let mut sizes = HashMap::new();
        if oids.is_empty() {
            return Ok(sizes);
        }
        let mut input = String::new();
        for o in oids {
            input.push_str(o);
            input.push('\n');
        }
        let out = self
            .run_bytes(&["cat-file", "--batch-check"], input.as_bytes())
            .await?;
        for line in String::from_utf8_lossy(&out).lines() {
            // "<oid> <type> <taille>" ou "<oid> missing"
            let mut f = line.split(' ');
            if let (Some(oid), Some(_), Some(size)) = (f.next(), f.next(), f.next()) {
                if let Ok(n) = size.parse() {
                    sizes.insert(oid.to_string(), n);
                }
            }
        }
        Ok(sizes)
    }
}

/// Fichiers d'un arbre et nombre de fichiers sous chaque dossier, pour refuser qu'un fichier
/// prenne la place d'un dossier (ou l'inverse) pendant le rejeu.
#[derive(Default)]
struct PathSet {
    files: std::collections::HashSet<String>,
    dirs: HashMap<String, usize>,
}

impl PathSet {
    fn parents(path: &str) -> impl Iterator<Item = &str> {
        path.match_indices('/').map(move |(i, _)| &path[..i])
    }

    fn insert(&mut self, path: &str) {
        if self.files.insert(path.to_string()) {
            for d in Self::parents(path) {
                *self.dirs.entry(d.to_string()).or_default() += 1;
            }
        }
    }

    fn remove(&mut self, path: &str) {
        if self.files.remove(path) {
            for d in Self::parents(path) {
                if let Some(n) = self.dirs.get_mut(d) {
                    *n -= 1;
                    if *n == 0 {
                        self.dirs.remove(d);
                    }
                }
            }
        }
    }

    /// `path` est un dossier, ou l'un de ses dossiers parents est un fichier.
    fn conflicts(&self, path: &str) -> bool {
        self.dirs.contains_key(path) || Self::parents(path).any(|d| self.files.contains(d))
    }
}

/// Objet commit `raw` avec un autre arbre et un seul parent ; le reste (auteur, dates, message,
/// autres en-têtes) à l'identique.
fn rewrite_commit(raw: &[u8], tree: &str, parent: &str) -> Result<Vec<u8>> {
    let mut rest = raw;
    loop {
        let end = rest
            .iter()
            .position(|b| *b == b'\n')
            .context("objet commit tronqué")?;
        let line = &rest[..end];
        if line.starts_with(b"tree ") || line.starts_with(b"parent ") {
            rest = &rest[end + 1..];
        } else {
            break;
        }
    }
    let mut out = format!("tree {tree}\nparent {parent}\n").into_bytes();
    out.extend_from_slice(rest);
    Ok(out)
}

/// Une ligne de `git diff-tree --raw -z`.
#[derive(Debug, PartialEq, Eq)]
struct RawDiff {
    old_mode: u32,
    new_mode: u32,
    old_oid: String,
    new_oid: String,
    path: String,
}

/// Lit `:<mode> <mode> <id> <id> <statut>\0<chemin>\0…` (sans renommages).
fn parse_raw_diff(out: &[u8]) -> Result<Vec<RawDiff>> {
    let mut fields = out.split(|b| *b == 0).filter(|f| !f.is_empty());
    let mut diffs = Vec::new();
    while let Some(meta) = fields.next() {
        let meta = std::str::from_utf8(meta).context("sortie diff-tree non UTF-8")?;
        let meta = meta
            .strip_prefix(':')
            .context("sortie diff-tree inattendue")?;
        let parts: Vec<&str> = meta.split(' ').collect();
        if parts.len() != 5 {
            bail!("sortie diff-tree inattendue : {meta}");
        }
        let mode = |s: &str| u32::from_str_radix(s, 8).context("mode illisible");
        let path = fields.next().context("chemin absent")?;
        let path =
            String::from_utf8(path.to_vec()).map_err(|_| anyhow::anyhow!("chemin non UTF-8"))?;
        diffs.push(RawDiff {
            old_mode: mode(parts[0])?,
            new_mode: mode(parts[1])?,
            old_oid: parts[2].to_string(),
            new_oid: parts[3].to_string(),
            path,
        });
    }
    Ok(diffs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_url_encodes_filter_characters() {
        assert_eq!(
            git_url("http://j/r.git@abc:~(history=\"no-splice\")[:rev(<abc:/,_:/)].git"),
            "http://j/r.git@abc:~(history=%22no-splice%22)[:rev(%3Cabc:/,_:/)].git"
        );
        assert_eq!(
            git_url("http://j/r.git@abc:/:exclude[::a b].git"),
            "http://j/r.git@abc:/:exclude[::a%20b].git"
        );
    }

    #[test]
    fn commit_rewrite_keeps_headers_and_message() {
        let raw = b"tree aaaa\nparent bbbb\nauthor A <a@x> 1 +0000\ncommitter C <c@x> 2 +0100\n\nmessage\n\ncorps\n";
        let out = rewrite_commit(raw, "tttt", "pppp").unwrap();
        assert_eq!(
            out,
            b"tree tttt\nparent pppp\nauthor A <a@x> 1 +0000\ncommitter C <c@x> 2 +0100\n\nmessage\n\ncorps\n"
        );
        let root = b"tree aaaa\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\nm\n";
        assert_eq!(
            rewrite_commit(root, "t", "p").unwrap(),
            b"tree t\nparent p\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\nm\n"
        );
        assert!(rewrite_commit(b"tree a", "t", "p").is_err());
    }

    #[test]
    fn path_set_detects_file_directory_collisions() {
        let mut t = PathSet::default();
        t.insert("rh/direction/grille.md");
        t.insert("dev/notes.md");
        assert!(t.conflicts("rh/direction"));
        assert!(t.conflicts("rh"));
        assert!(t.conflicts("dev/notes.md/x"));
        assert!(!t.conflicts("dev/notes.md"));
        assert!(!t.conflicts("rh/direction/autre.md"));
        t.remove("rh/direction/grille.md");
        assert!(!t.conflicts("rh/direction"));
        assert!(!t.conflicts("rh"));
    }

    #[test]
    fn raw_diff_parsing() {
        let out = b":000000 100644 0000000000000000000000000000000000000000 \
1111111111111111111111111111111111111111 A\0dev/a b.md\0\
:100644 000000 2222222222222222222222222222222222222222 \
0000000000000000000000000000000000000000 D\0rh/x.md\0\
:000000 160000 0000000000000000000000000000000000000000 \
3333333333333333333333333333333333333333 A\0dev/sm\0";
        let d = parse_raw_diff(out).unwrap();
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].path, "dev/a b.md");
        assert_eq!((d[0].old_mode, d[0].new_mode), (0, 0o100644));
        assert_eq!(d[1].new_mode, 0);
        assert_eq!(d[2].new_mode, MODE_GITLINK);
        assert!(parse_raw_diff(b"garbage\0x\0").is_err());
        assert!(parse_raw_diff(b"").unwrap().is_empty());
    }

    #[tokio::test]
    async fn replay_keeps_hidden_content_and_refuses_collisions() {
        let state = std::env::temp_dir().join(format!("git-acl-replay-{}", std::process::id()));
        let work = Work::new(&state, None).await.unwrap();
        let blob = |t: &'static str| {
            let w = &work;
            async move {
                let id = w
                    .run_bytes(&["hash-object", "-w", "--stdin"], t.as_bytes())
                    .await
                    .unwrap();
                String::from_utf8(id).unwrap().trim().to_string()
            }
        };
        let (secret, notes, new_notes, extra) = (
            blob("secret").await,
            blob("notes").await,
            blob("notes v2").await,
            blob("nouveau").await,
        );
        // H : un dossier caché (rh/direction/) et un fichier visible.
        let index =
            format!("100644 {secret}\trh/direction/grille.md\0100644 {notes}\tdev/notes.md\0");
        work.run_index(
            &["update-index", "-z", "--add", "--index-info"],
            index.as_bytes(),
        )
        .await
        .unwrap();
        let tree = String::from_utf8(work.run_index(&["write-tree"], b"").await.unwrap()).unwrap();
        let commit = |tree: &str, msg: &str| {
            format!(
                "tree {}\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\n{msg}\n",
                tree.trim()
            )
        };
        let id = |b: Vec<u8>| String::from_utf8(b).unwrap().trim().to_string();
        let head = id(work
            .run_bytes(
                &["hash-object", "-t", "commit", "-w", "--stdin"],
                commit(&tree, "H").as_bytes(),
            )
            .await
            .unwrap());
        // Commit poussé (vue sans rh/direction/) : dev/notes.md modifié, dev/a.md ajouté.
        let pushed_c = id(work
            .run_bytes(
                &["hash-object", "-t", "commit", "-w", "--stdin"],
                commit(&tree, "push").as_bytes(),
            )
            .await
            .unwrap());
        let entry = |oid: &str| {
            Some(Entry {
                mode: 0o100644,
                oid: oid.to_string(),
                size: 1,
                text: None,
            })
        };
        let change = |path: &str, new: Option<Entry>| Change {
            path: path.into(),
            old: None,
            new,
        };
        let pushed = vec![PushCommit {
            id: pushed_c.clone(),
            changes: vec![
                change("dev/a.md", entry(&extra)),
                change("dev/notes.md", entry(&new_notes)),
            ],
        }];
        let tip = work.replay_on(&head, &pushed).await.unwrap();
        let parent = work.run(&["rev-parse", &format!("{tip}^")]).await.unwrap();
        assert_eq!(parent.trim(), head);
        let files = work
            .run(&["ls-tree", "-r", "--name-only", &tip])
            .await
            .unwrap();
        assert_eq!(files, "dev/a.md\ndev/notes.md\nrh/direction/grille.md\n");
        let msg = work
            .run(&["log", "-1", "--format=%an|%s", &tip])
            .await
            .unwrap();
        assert_eq!(msg.trim(), "A|push");
        // Un fichier à la place du dossier caché : le rejeu échoue, rien n'est écrasé.
        let collide = vec![PushCommit {
            id: pushed_c,
            changes: vec![change("rh/direction", entry(&extra))],
        }];
        assert!(work.replay_on(&head, &collide).await.is_err());
        drop(work);
        let _ = std::fs::remove_dir_all(&state);
    }

    /// Le dépôt temporaire est créé en 0700 et supprimé à la fin.
    #[tokio::test]
    async fn work_dir_is_private_and_removed() {
        use std::os::unix::fs::PermissionsExt;
        let state = std::env::temp_dir().join(format!("git-acl-test-{}", std::process::id()));
        let work = Work::new(&state, Some("Basic secret".into()))
            .await
            .unwrap();
        let dir = work.dir.clone();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(dir.join("HEAD").exists());
        drop(work);
        assert!(!dir.exists());
        let _ = std::fs::remove_dir_all(&state);
    }
}
