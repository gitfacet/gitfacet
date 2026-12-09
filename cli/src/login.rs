//! `gfct auth login --url <passerelle>` : connexion OIDC (code d'autorisation + PKCE).
//!
//! 1. Découverte RFC 9728 sur la passerelle (`/.well-known/oauth-protected-resource`) :
//!    émetteur OIDC et client OAuth de la CLI (`--issuer`, `--client-id` la remplacent).
//! 2. Découverte OIDC de l'émetteur, connexion dans le navigateur, retour sur
//!    `http://127.0.0.1:<port>/callback`, échange du code avec le vérificateur PKCE.
//! 3. Jeton d'identité (et jeton de renouvellement) enregistrés pour cette seule passerelle ;
//!    git configuré pour appeler `gfct auth git-credential` pour cette seule adresse.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

use crate::store::{self, Host, Store};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const GOOGLE_ISSUER: &str = "https://accounts.google.com";

#[derive(clap::Args)]
pub struct LoginArgs {
    /// Adresse de la passerelle (ex. https://git.acme.test).
    #[arg(long)]
    pub url: String,
    /// Émetteur OIDC, si la passerelle ne l'annonce pas.
    #[arg(long)]
    pub issuer: Option<String>,
    /// Client OAuth public de la CLI, si la passerelle ne l'annonce pas.
    #[arg(long)]
    pub client_id: Option<String>,
    /// Secret d'un client « application de bureau » (non confidentiel, ex. Google).
    #[arg(long)]
    pub client_secret: Option<String>,
    /// Port local du retour de connexion (0 : choisi par le système).
    #[arg(long, default_value_t = 0)]
    pub callback_port: u16,
    /// Afficher l'adresse de connexion sans ouvrir le navigateur.
    #[arg(long)]
    pub no_browser: bool,
    /// Ne pas modifier la configuration globale de git.
    #[arg(long)]
    pub skip_git_config: bool,
}

/// Métadonnées RFC 9728 annoncées par la passerelle.
#[derive(Deserialize, Default)]
struct ResourceMetadata {
    #[serde(default)]
    authorization_servers: Vec<String>,
    gitfacet_cli_client_id: Option<String>,
    gitfacet_cli_client_secret: Option<String>,
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
}

#[derive(Deserialize)]
pub struct TokenResponse {
    pub id_token: Option<String>,
    pub refresh_token: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct IdClaims {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub nonce: Option<String>,
    #[serde(default)]
    pub exp: Option<i64>,
    #[serde(default)]
    pub aud: Option<serde_json::Value>,
}

pub fn http() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .user_agent(concat!("gfct/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn random_b64(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::getrandom(&mut buf).map_err(|e| anyhow!("aléa indisponible : {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Lit (sans vérifier la signature : c'est le rôle de la passerelle) le contenu d'un JWT.
pub fn decode_claims(jwt: &str) -> Result<IdClaims> {
    let payload = jwt
        .split('.')
        .nth(1)
        .context("jeton d'identité mal formé")?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .or_else(|_| URL_SAFE.decode(payload))
        .context("jeton d'identité mal formé")?;
    Ok(serde_json::from_slice(&bytes).context("jeton d'identité mal formé")?)
}

fn aud_contains(aud: &Option<serde_json::Value>, client_id: &str) -> bool {
    match aud {
        Some(serde_json::Value::String(s)) => s == client_id,
        Some(serde_json::Value::Array(a)) => a.iter().any(|v| v.as_str() == Some(client_id)),
        _ => false,
    }
}

fn check_https(u: &str, what: &str) -> Result<()> {
    if !u.contains("://") {
        bail!("{what} : adresse complète attendue : {u}");
    }
    store::origin(u).with_context(|| format!("{what} : {u}"))?;
    Ok(())
}

fn resource_metadata(
    client: &reqwest::blocking::Client,
    origin: &str,
) -> Result<Option<ResourceMetadata>> {
    let url = format!("{origin}/.well-known/oauth-protected-resource");
    let resp = client
        .get(&url)
        .send()
        .with_context(|| format!("passerelle injoignable : {url}"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let resp = resp
        .error_for_status()
        .with_context(|| format!("découverte {url}"))?;
    Ok(Some(
        resp.json()
            .with_context(|| format!("réponse illisible : {url}"))?,
    ))
}

fn discovery(client: &reqwest::blocking::Client, issuer: &str) -> Result<Discovery> {
    let url = format!("{issuer}/.well-known/openid-configuration");
    let d: Discovery = client
        .get(&url)
        .send()
        .and_then(|r| r.error_for_status())
        .with_context(|| format!("émetteur OIDC injoignable : {url}"))?
        .json()
        .with_context(|| format!("découverte OIDC illisible : {url}"))?;
    if d.issuer.trim_end_matches('/') != issuer {
        bail!(
            "l'émetteur {issuer} annonce un autre émetteur : {}",
            d.issuer
        );
    }
    check_https(&d.authorization_endpoint, "authorization_endpoint")?;
    check_https(&d.token_endpoint, "token_endpoint")?;
    Ok(d)
}

fn token_request(
    client: &reqwest::blocking::Client,
    endpoint: &str,
    form: &[(&str, &str)],
) -> Result<TokenResponse> {
    let resp = client
        .post(endpoint)
        .form(form)
        .send()
        .with_context(|| format!("émetteur injoignable : {endpoint}"))?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        #[derive(Deserialize)]
        struct OAuthError {
            error: String,
            error_description: Option<String>,
        }
        return Err(match serde_json::from_str::<OAuthError>(&body) {
            Ok(e) => anyhow!(
                "refus de l'émetteur : {}{}",
                e.error,
                e.error_description
                    .map(|d| format!(" ({d})"))
                    .unwrap_or_default()
            ),
            Err(_) => anyhow!("refus de l'émetteur : HTTP {status}"),
        });
    }
    serde_json::from_str(&body).context("réponse de l'émetteur illisible")
}

/// Nouveau jeton d'identité à partir du jeton de renouvellement.
pub fn refresh(host: &Host) -> Result<TokenResponse> {
    let refresh_token = host
        .refresh_token
        .as_deref()
        .context("aucun jeton de renouvellement")?;
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", host.client_id.as_str()),
    ];
    if let Some(s) = &host.client_secret {
        form.push(("client_secret", s));
    }
    let t = token_request(&http()?, &host.token_endpoint, &form)?;
    let id = t
        .id_token
        .as_deref()
        .context("l'émetteur n'a pas renvoyé de jeton d'identité")?;
    let c = decode_claims(id)?;
    if !aud_contains(&c.aud, &host.client_id) {
        bail!("jeton d'identité destiné à un autre client");
    }
    Ok(t)
}

pub fn run(args: LoginArgs) -> Result<()> {
    let origin = store::origin(&args.url)?;
    let client = http()?;

    // 1. Émetteur et client OAuth : options, sinon annonce de la passerelle.
    let meta = match (&args.issuer, &args.client_id) {
        (Some(_), Some(_)) => ResourceMetadata::default(),
        _ => resource_metadata(&client, &origin)?.with_context(|| {
            format!(
                "{origin} n'annonce pas de configuration OIDC ; précisez --issuer et --client-id"
            )
        })?,
    };
    let issuer = args
        .issuer
        .clone()
        .or_else(|| meta.authorization_servers.first().cloned())
        .context("aucun émetteur OIDC annoncé ; précisez --issuer")?
        .trim_end_matches('/')
        .to_string();
    check_https(&issuer, "émetteur OIDC")?;
    let client_id = args
        .client_id
        .clone()
        .or(meta.gitfacet_cli_client_id)
        .context("aucun client OAuth de CLI annoncé par la passerelle ; précisez --client-id")?;
    let client_secret = args
        .client_secret
        .clone()
        .or(meta.gitfacet_cli_client_secret);
    let disco = discovery(&client, &issuer)?;

    // 2. Connexion dans le navigateur, retour sur la boucle locale.
    let listener =
        TcpListener::bind(("127.0.0.1", args.callback_port)).context("port local indisponible")?;
    let redirect_uri = format!(
        "http://127.0.0.1:{}/callback",
        listener.local_addr()?.port()
    );
    let verifier = random_b64(32)?;
    let state = random_b64(16)?;
    let nonce = random_b64(16)?;
    let mut auth = Url::parse(&disco.authorization_endpoint)?;
    {
        let mut q = auth.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &client_id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &pkce_challenge(&verifier))
            .append_pair("code_challenge_method", "S256");
        if issuer == GOOGLE_ISSUER {
            // Google : pas de scope offline_access, renouvellement par access_type=offline.
            q.append_pair("scope", "openid email")
                .append_pair("access_type", "offline")
                .append_pair("prompt", "consent");
        } else {
            q.append_pair("scope", "openid email profile offline_access");
        }
    }
    eprintln!("Connexion à {origin} via {issuer}");
    eprintln!("Ouvrez cette adresse dans votre navigateur si elle ne s'ouvre pas :\n\n  {auth}\n");
    if !args.no_browser {
        if let Err(e) = open_browser(auth.as_str()) {
            eprintln!("gfct : navigateur non ouvert ({e:#})");
        }
    }
    let code = wait_for_code(&listener, &state)?;

    // 3. Échange du code, contrôles minimaux du jeton (la passerelle fait les autres).
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("client_id", client_id.as_str()),
        ("code_verifier", verifier.as_str()),
    ];
    if let Some(s) = &client_secret {
        form.push(("client_secret", s));
    }
    let tokens = token_request(&client, &disco.token_endpoint, &form)?;
    let id_token = tokens
        .id_token
        .context("l'émetteur n'a pas renvoyé de jeton d'identité (scope openid ?)")?;
    let claims = decode_claims(&id_token)?;
    if claims.nonce.as_deref() != Some(nonce.as_str()) {
        bail!("jeton d'identité refusé : nonce différent");
    }
    if !aud_contains(&claims.aud, &client_id) {
        bail!("jeton d'identité refusé : destiné à un autre client que {client_id}");
    }
    if tokens.refresh_token.is_none() {
        eprintln!("gfct : pas de jeton de renouvellement ; il faudra se reconnecter à l'expiration du jeton (1 h au plus)");
    }

    let mut st = Store::load()?;
    st.hosts.insert(
        origin.clone(),
        Host {
            issuer,
            client_id,
            client_secret,
            token_endpoint: disco.token_endpoint,
            id_token: Some(id_token),
            refresh_token: tokens.refresh_token,
            email: claims.email.clone(),
        },
    );
    st.save()?;

    if !args.skip_git_config {
        configure_git(&origin)?;
    }
    eprintln!(
        "✓ Connecté à {origin}{}",
        claims
            .email
            .map(|e| format!(" en tant que {e}"))
            .unwrap_or_default()
    );
    if !args.skip_git_config {
        eprintln!("✓ git utilise gfct pour les identifiants de {origin}");
    }
    Ok(())
}

fn open_browser(url: &str) -> Result<()> {
    let mut cmd = if let Some(b) = std::env::var("BROWSER")
        .ok()
        .filter(|b| !b.trim().is_empty())
    {
        let mut parts = b.split_whitespace();
        let mut c = Command::new(parts.next().unwrap());
        c.args(parts);
        c
    } else if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        Command::new("xdg-open")
    };
    cmd.arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("lancement du navigateur")?;
    Ok(())
}

/// Attend `GET /callback?code=…&state=…` et rend le code, après contrôle de `state`.
fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + LOGIN_TIMEOUT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                if let Some(result) = handle_callback(stream, state)? {
                    return result;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    bail!("connexion non terminée après {} s", LOGIN_TIMEOUT.as_secs());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// `None` : requête sans rapport (favicon…), on continue d'attendre.
fn handle_callback(mut stream: TcpStream, state: &str) -> Result<Option<Result<String>>> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    let mut reader = BufReader::new(&stream);
    reader.read_line(&mut line)?;
    // Lire les en-têtes jusqu'à la ligne vide.
    let mut h = String::new();
    while reader.read_line(&mut h).map(|n| n > 2).unwrap_or(false) {
        h.clear();
    }
    let target = line.split_whitespace().nth(1).unwrap_or("/");
    let u = Url::parse(&format!("http://127.0.0.1{target}"))?;
    if u.path() != "/callback" {
        respond(&mut stream, 404, "Introuvable.");
        return Ok(None);
    }
    let get = |k: &str| {
        u.query_pairs()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
    };
    let result = if let Some(err) = get("error") {
        let desc = get("error_description")
            .map(|d| format!(" ({d})"))
            .unwrap_or_default();
        Err(anyhow!("connexion refusée : {err}{desc}"))
    } else if get("state").as_deref() != Some(state) {
        Err(anyhow!("retour de connexion refusé : state différent"))
    } else if let Some(code) = get("code") {
        Ok(code)
    } else {
        Err(anyhow!("retour de connexion sans code"))
    };
    match &result {
        Ok(_) => respond(
            &mut stream,
            200,
            "Connexion réussie. Vous pouvez fermer cette fenêtre et revenir au terminal.",
        ),
        Err(e) => respond(&mut stream, 400, &format!("Échec de la connexion : {e}")),
    }
    Ok(Some(result))
}

fn respond(stream: &mut TcpStream, status: u16, msg: &str) {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        _ => "Bad Request",
    };
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>GitFacet</title><p style=\"font-family:sans-serif;margin:4em auto;max-width:32em\">{}</p>",
        msg.replace('&', "&amp;").replace('<', "&lt;")
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// Comme `gh auth setup-git` : pour cette seule adresse, vide la liste des assistants hérités
/// puis déclare `gfct`. Le jeton n'est jamais écrit dans la configuration de git.
pub fn configure_git(origin: &str) -> Result<()> {
    let exe = std::env::current_exe().context("chemin de gfct introuvable")?;
    let exe = exe.to_string_lossy();
    let helper = format!("!'{}' auth git-credential", exe.replace('\'', "'\\''"));
    let key = format!("credential.{origin}.helper");
    git(&["config", "--global", "--replace-all", &key, ""])?;
    git(&["config", "--global", "--add", &key, &helper])?;
    Ok(())
}

fn git(args: &[&str]) -> Result<()> {
    let st = Command::new("git")
        .args(args)
        .status()
        .context("git introuvable")?;
    if !st.success() {
        bail!("git {} a échoué", args.join(" "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_rfc7636_vector() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn claims_and_audience() {
        let payload = URL_SAFE_NO_PAD
            .encode(r#"{"email":"alice@acme.test","aud":["gfct"],"nonce":"n","exp":1}"#);
        let c = decode_claims(&format!("h.{payload}.s")).unwrap();
        assert_eq!(c.email.as_deref(), Some("alice@acme.test"));
        assert!(aud_contains(&c.aud, "gfct"));
        assert!(!aud_contains(&c.aud, "other"));
        assert!(decode_claims("pas-un-jwt").is_err());
    }
}
