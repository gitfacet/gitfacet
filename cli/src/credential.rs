//! `gfct auth git-credential get|store|erase` : assistant d'identifiants appelé par git.
//!
//! - `get` : rend le jeton d'identité seulement si protocole, hôte et port sont exactement
//!   ceux d'une passerelle enregistrée ; le renouvelle s'il expire dans moins de 2 min.
//! - `erase` (git l'appelle après un 401) : efface le jeton d'identité présenté. Git ne
//!   l'appelle pas sur un 503 : le jeton est alors gardé.
//! - `store` : rien à faire, le jeton est déjà enregistré.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use anyhow::Result;

use crate::login::{decode_claims, now, refresh};
use crate::store::Store;

/// Marge avant expiration en deçà de laquelle on renouvelle.
const REFRESH_MARGIN: i64 = 120;

fn read_request(input: impl BufRead) -> HashMap<String, String> {
    input
        .lines()
        .map_while(|l| l.ok())
        .take_while(|l| !l.is_empty())
        .filter_map(|l| {
            l.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
        })
        .collect()
}

/// Origine demandée par git : `protocole://hôte[:port]` (git met le port dans `host`).
fn requested_origin(req: &HashMap<String, String>) -> Option<String> {
    let protocol = req.get("protocol")?;
    let host = req.get("host")?.to_lowercase();
    if host.is_empty() {
        return None;
    }
    Some(format!("{protocol}://{host}"))
}

pub fn run(operation: &str) -> Result<()> {
    let req = read_request(io::stdin().lock());
    let Some(origin) = requested_origin(&req) else {
        return Ok(());
    };
    match operation {
        "get" => get(&origin, &mut io::stdout()),
        "erase" => erase(&origin, req.get("password").map(String::as_str)),
        _ => Ok(()),
    }
}

fn get(origin: &str, out: &mut impl Write) -> Result<()> {
    let mut st = Store::load()?;
    let Some(host) = st.hosts.get_mut(origin) else {
        return Ok(());
    };
    let fresh = |t: &str| {
        decode_claims(t)
            .ok()
            .and_then(|c| c.exp)
            .is_some_and(|exp| exp > now() + REFRESH_MARGIN)
    };
    let token = match host.id_token.clone().filter(|t| fresh(t)) {
        Some(t) => t,
        None => {
            if host.refresh_token.is_none() {
                eprintln!(
                    "gfct : session expirée pour {origin} ; lancez `gfct auth login --url {origin}`"
                );
                return Ok(());
            }
            match refresh(host) {
                Ok(t) => {
                    let id = t.id_token.unwrap();
                    host.id_token = Some(id.clone());
                    if t.refresh_token.is_some() {
                        host.refresh_token = t.refresh_token;
                    }
                    st.save()?;
                    id
                }
                Err(e) => {
                    eprintln!("gfct : renouvellement impossible pour {origin} ({e:#}) ; lancez `gfct auth login --url {origin}`");
                    return Ok(());
                }
            }
        }
    };
    let host = &st.hosts[origin];
    let username = host.email.as_deref().unwrap_or("gfct");
    writeln!(out, "username={username}")?;
    writeln!(out, "password={token}")?;
    Ok(())
}

fn erase(origin: &str, password: Option<&str>) -> Result<()> {
    let mut st = Store::load()?;
    let Some(host) = st.hosts.get_mut(origin) else {
        return Ok(());
    };
    // N'efface que le jeton refusé (un autre a pu le remplacer entre-temps).
    if password.is_none() || host.id_token.as_deref() == password {
        host.id_token = None;
        st.save()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Host;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;

    fn jwt(exp: i64) -> String {
        let p = URL_SAFE_NO_PAD.encode(format!(
            r#"{{"email":"alice@acme.test","aud":"gfct","exp":{exp}}}"#
        ));
        format!("h.{p}.s")
    }

    fn with_store<F: FnOnce()>(f: F) {
        // Les tests partagent l'environnement du processus : un seul à la fois.
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gfct-test-{}-{}", std::process::id(), now()));
        std::env::set_var("GF_CONFIG_DIR", &dir);
        let mut st = Store::default();
        st.hosts.insert(
            "https://git.acme.test".into(),
            Host {
                issuer: "https://idp.acme.test".into(),
                client_id: "gfct".into(),
                client_secret: None,
                token_endpoint: "https://idp.acme.test/token".into(),
                id_token: Some(jwt(now() + 3000)),
                refresh_token: None,
                email: Some("alice@acme.test".into()),
            },
        );
        st.save().unwrap();
        f();
        let _ = std::fs::remove_dir_all(dir);
    }

    fn req(s: &str) -> HashMap<String, String> {
        read_request(s.as_bytes())
    }

    #[test]
    fn origin_from_git_request() {
        assert_eq!(
            requested_origin(&req("protocol=https\nhost=git.acme.test\n\n")).as_deref(),
            Some("https://git.acme.test")
        );
        assert_eq!(
            requested_origin(&req("protocol=http\nhost=localhost:8080\npath=x.git\n")).as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(requested_origin(&req("protocol=https\n")), None);
    }

    #[test]
    fn get_only_for_exact_origin_and_erase() {
        with_store(|| {
            let mut out = Vec::new();
            get("https://git.acme.test", &mut out).unwrap();
            let s = String::from_utf8(out).unwrap();
            assert!(s.contains("username=alice@acme.test\n"));
            assert!(s.contains("\npassword=h."));

            for other in [
                "https://github.com",
                "https://git.acme.test.evil.example",
                "http://git.acme.test",
                "https://git.acme.test:8443",
            ] {
                let mut out = Vec::new();
                get(other, &mut out).unwrap();
                assert!(out.is_empty(), "{other}");
            }

            // erase avec un autre jeton : rien n'est effacé ; avec le bon : effacé.
            erase("https://git.acme.test", Some("autre")).unwrap();
            assert!(Store::load().unwrap().hosts["https://git.acme.test"]
                .id_token
                .is_some());
            let tok = Store::load().unwrap().hosts["https://git.acme.test"]
                .id_token
                .clone();
            erase("https://git.acme.test", tok.as_deref()).unwrap();
            assert!(Store::load().unwrap().hosts["https://git.acme.test"]
                .id_token
                .is_none());
            let mut out = Vec::new();
            get("https://git.acme.test", &mut out).unwrap();
            assert!(out.is_empty());
        });
    }
}
