//! Write-only CI secret management. Fly uses TLS to the vault via GitFacet. GitHub uses local sealed boxes.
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
    /// Deposit a secret without placing its value in argv.
    Set {
        #[arg(long)]
        dir: String,
        /// Read from stdin, removing one final LF or CRLF.
        #[arg(long)]
        value_stdin: bool,
        name: String,
    },
    /// Delete a secret declaration and its provider value.
    Rm {
        #[arg(long)]
        dir: String,
        name: String,
    },
}

fn request(url: &str, token: &str, body: Value) -> Result<Value> {
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    let response = client
        .post(url)
        .header("Cache-Control", "no-store")
        .basic_auth("gfct", Some(token));
    let response = response.json(&body).send()?;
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

fn read_piped_value(mut input: impl Read) -> Result<String> {
    let mut value = String::new();
    input.read_to_string(&mut value)?;
    if value.ends_with('\n') {
        value.pop();
        if value.ends_with('\r') {
            value.pop();
        }
    }
    Ok(value)
}

fn read_value(from_stdin: bool) -> Result<String> {
    if from_stdin {
        return read_piped_value(io::stdin().lock());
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

fn deposit(key: &Value, dir: &str, name: &str, value: &str) -> Result<Value> {
    match key["mode"].as_str() {
        Some("fly_vault") => Ok(json!({"action":"set","folder":dir,"name":name,"value":value})),
        Some("sealed_box") => {
            let encrypted = seal(
                key["public_key"]
                    .as_str()
                    .context("missing CI public key")?,
                value,
            )?;
            let id = key["key_id"].as_str().context("missing CI key id")?;
            Ok(
                json!({"action":"set","folder":dir,"name":name,"key_id":id,"encrypted_value":encrypted}),
            )
        }
        _ => bail!("unknown CI secret provider"),
    }
}

pub fn run(args: Args) -> Result<std::process::ExitCode> {
    let (endpoint, token) = crate::sync::secret_endpoint(std::path::Path::new("."))?;
    match args.command {
        Command::List { dir, json: as_json } => {
            let value = request(&endpoint, &token, json!({"action":"list","folder":dir}))?;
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
                &endpoint,
                &token,
                json!({"action":"public_key","folder":dir}),
            )?;
            let body = deposit(&key, &dir, &name, &value)?;
            request(&endpoint, &token, body)?;
            eprintln!("Secret deposited.");
        }
        Command::Rm { dir, name } => {
            request(
                &endpoint,
                &token,
                json!({"action":"rm","folder":dir,"name":name}),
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
    fn piped_value_removes_only_one_final_line_ending() {
        for (input, expected) in [
            ("TOKEN\n", "TOKEN"),
            ("TOKEN\r\n", "TOKEN"),
            ("TOKEN\n\n", "TOKEN\n"),
            ("TOKEN\r\n\r\n", "TOKEN\r\n"),
            ("TOKEN\r", "TOKEN\r"),
            (" TOKEN ", " TOKEN "),
            ("", ""),
        ] {
            assert_eq!(read_piped_value(input.as_bytes()).unwrap(), expected);
        }
    }

    #[test]
    fn piped_openssh_key_preserves_interior_line_endings() {
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nfirst\r\nsecond\n-----END OPENSSH PRIVATE KEY-----";
        for suffix in ["", "\n", "\r\n"] {
            let input = format!("{key}{suffix}");
            assert_eq!(read_piped_value(input.as_bytes()).unwrap(), key);
        }
    }

    #[test]
    fn deposit_is_strictly_provider_specific() {
        let value = "first\nsecond\n";
        let fly = deposit(&json!({"mode":"fly_vault"}), "app", "TOKEN", value).unwrap();
        assert_eq!(fly["value"], value);
        assert!(fly.get("encrypted_value").is_none());
        let public = STANDARD.encode(SecretKey::from([7u8; 32]).public_key().as_bytes());
        let byo = deposit(
            &json!({"mode":"sealed_box","public_key":public,"key_id":"id"}),
            "app",
            "TOKEN",
            value,
        )
        .unwrap();
        assert!(byo.get("value").is_none());
        assert!(byo["encrypted_value"].is_string());
        assert!(deposit(&json!({}), "app", "TOKEN", value).is_err());
    }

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
