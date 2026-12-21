//! Write-only CI secret management. Values are sealed locally and never sent in plaintext.
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use clap::Subcommand;
use crypto_box::{aead::OsRng, PublicKey};
use serde_json::{json, Value};
use std::io::{self, Read};
use std::time::Duration;

#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List declared secret names and their configured status.
    List {
        #[arg(long)]
        dir: String,
        #[arg(long)]
        json: bool,
    },
    /// Seal and deposit a secret without placing its value in argv.
    Set {
        #[arg(long)]
        dir: String,
        #[arg(long)]
        value_stdin: bool,
        name: String,
    },
    /// Delete a secret declaration and its GitHub value.
    Rm {
        #[arg(long)]
        dir: String,
        name: String,
    },
}

fn endpoint() -> Result<(String, String)> {
    let (url, token) = crate::sync::pull_endpoint(std::path::Path::new("."))?;
    let base = url.strip_suffix("/gitfacet/pulls").unwrap_or(&url);
    let parsed = url::Url::parse(base).context("invalid GitFacet remote")?;
    let mut parts = parsed.path().trim_matches('/').split('/');
    let workspace = parts.next().context("remote has no workspace")?;
    let repo = parts
        .next()
        .context("remote has no repository")?
        .trim_end_matches(".git");
    Ok((
        format!(
            "{}/api/v1/workspaces/{workspace}/repos/{repo}/secrets",
            parsed.origin().ascii_serialization()
        ),
        token,
    ))
}

fn request(method: &str, url: &str, token: &str, body: Option<Value>) -> Result<Value> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;
    let mut req = client
        .request(method.parse()?, url)
        .basic_auth("gfct", Some(token));
    if let Some(value) = body {
        req = req.json(&value);
    }
    let response = req.send()?;
    let status = response.status();
    let value = response
        .json::<Value>()
        .unwrap_or_else(|_| json!({"error":"invalid_response"}));
    if !status.is_success() {
        bail!(
            "{}",
            value["error"].as_str().unwrap_or("secret request failed")
        );
    }
    Ok(value)
}

fn read_value(from_stdin: bool) -> Result<String> {
    if from_stdin {
        let mut value = String::new();
        io::stdin().read_to_string(&mut value)?;
        return Ok(value.trim_end_matches(['\r', '\n']).to_owned());
    }
    Ok(rpassword::prompt_password("Secret value: ")?)
}

fn seal(public_key: &str, value: &str) -> Result<String> {
    let bytes = STANDARD
        .decode(public_key)
        .context("invalid CI public key")?;
    let key: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid CI public key"))?;
    let encrypted = PublicKey::from(key)
        .seal(&mut OsRng, value.as_bytes())
        .map_err(|_| anyhow::anyhow!("unable to seal secret"))?;
    Ok(STANDARD.encode(encrypted))
}

pub fn run(args: Args) -> Result<std::process::ExitCode> {
    let (base, token) = endpoint()?;
    match args.command {
        Command::List { dir, json: as_json } => {
            let value = request(
                "GET",
                &format!("{base}?folder={}", urlencoding::encode(&dir)),
                &token,
                None,
            )?;
            if as_json {
                println!("{value}");
            } else if let Some(items) = value["secrets"].as_array() {
                for item in items {
                    println!(
                        "{}\t{}",
                        item["name"].as_str().unwrap_or_default(),
                        if item["configured"].as_bool().unwrap_or(false) {
                            "Configured"
                        } else {
                            "Missing"
                        }
                    );
                }
            }
        }
        Command::Set {
            dir,
            value_stdin,
            name,
        } => {
            let value = read_value(value_stdin)?;
            let key = request(
                "GET",
                &format!("{base}/public-key?folder={}", urlencoding::encode(&dir)),
                &token,
                None,
            )?;
            let encrypted = seal(
                key["public_key"]
                    .as_str()
                    .context("missing CI public key")?,
                &value,
            )?;
            request(
                "PUT",
                &base,
                &token,
                Some(
                    json!({"folder":dir,"name":name,"key_id":key["key_id"],"encrypted_value":encrypted}),
                ),
            )?;
            eprintln!("Secret deposited.");
        }
        Command::Rm { dir, name } => {
            request(
                "DELETE",
                &base,
                &token,
                Some(json!({"folder":dir,"name":name})),
            )?;
            eprintln!("Secret removed.");
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crypto_box::SecretKey;

    #[test]
    fn sealed_value_round_trips_with_crypto_box_seal_open() {
        let recipient = SecretKey::from([7u8; 32]);
        let public = STANDARD.encode(recipient.public_key().as_bytes());
        let ciphertext = seal(&public, "cross-compatible").unwrap();
        let opened = recipient
            .unseal(&STANDARD.decode(ciphertext).unwrap())
            .unwrap();
        assert_eq!(opened, b"cross-compatible");
    }
}
