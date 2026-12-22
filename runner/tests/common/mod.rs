//! In-process control plane and Git gateway speaking Runner Protocol v1.
#![allow(dead_code)]
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::TempDir;
use tiny_http::{Header, Method, Request, Response, Server};

pub const RUNNER_ID: &str = "11111111-1111-4111-8111-111111111111";
pub const JOB_ID: &str = "01KD3Q5V8R4M2N6P7S9T0W1X2Y";
pub const LEASE_ID: &str = "22222222-2222-4222-8222-222222222222";
pub const REGISTRATION_TOKEN: &str = "registration-token-value";
pub const GIT_TOKEN: &str = "single-use-git-token";
pub const ID_TOKEN: &str = "header.id-token-claims.signature";
pub const CALLBACK_TOKEN: &str = "callback-token-value";

#[derive(Default)]
pub struct State {
    pub registrations: Vec<Value>,
    pub polls: Vec<Value>,
    pub claims: usize,
    pub callbacks: Vec<Value>,
    /// Status codes answered before the normal behavior of each route.
    pub poll_script: VecDeque<u16>,
    pub callback_script: VecDeque<u16>,
    /// Claim answered once per offered job.
    pub jobs: VecDeque<Value>,
    pub nonces: HashSet<String>,
    pub errors: Vec<String>,
    repo: PathBuf,
}

pub struct Mock {
    pub url: String,
    pub state: Arc<Mutex<State>>,
    server: Arc<Server>,
    pub dir: TempDir,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

pub fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

impl Mock {
    pub fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("origin");
        std::fs::create_dir(&source).unwrap();
        git(&source, &["init", "-q", "-b", "main"]);
        std::fs::write(source.join("hello.txt"), "hello from the repo\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "first"]);
        git(dir.path(), &["clone", "-q", "--bare", "origin", "repo.git"]);
        std::fs::create_dir(dir.path().join("jobs")).unwrap();

        let server = Arc::new(Server::http("127.0.0.1:0").unwrap());
        let url = format!("http://{}", server.server_addr());
        let state = Arc::new(Mutex::new(State {
            repo: dir.path().join("repo.git"),
            ..State::default()
        }));
        let (accept, shared) = (server.clone(), state.clone());
        std::thread::spawn(move || {
            for request in accept.incoming_requests() {
                let shared = shared.clone();
                std::thread::spawn(move || handle(request, &shared));
            }
        });
        Self {
            url,
            state,
            server,
            dir,
        }
    }

    pub fn config(&self) -> PathBuf {
        self.dir.path().join("config/runner.json")
    }

    pub fn jobs_dir(&self) -> PathBuf {
        self.dir.path().join("jobs")
    }

    /// Runner command with the test's own configuration and work directory.
    pub fn runner(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gfct-runner"));
        command
            .args(args)
            .env("GFCT_RUNNER_CONFIG", self.config())
            .env("GFCT_RUNNER_WORK_DIR", self.jobs_dir())
            .stdin(Stdio::null());
        command
    }

    pub fn register(&self, extra: &[&str]) {
        let output = self
            .runner(&["register", "--url", &self.url, "--name", "test"])
            .args(["--token", REGISTRATION_TOKEN])
            .args(extra)
            .output()
            .unwrap();
        assert_ok(&output);
    }

    /// Adds a job running `commands`, with overrides merged into the claim.
    pub fn offer(&self, commands: &str, overrides: Value) {
        let mut claim = claim(&self.url, commands);
        merge(&mut claim, overrides);
        self.state.lock().unwrap().jobs.push_back(claim);
    }

    /// Seals a value for the registered runner, as a GitFacet client would.
    pub fn seal(&self, value: &str) -> Value {
        let state = self.state.lock().unwrap();
        let key = state.registrations.last().unwrap()["encryption_public_key_b64"]
            .as_str()
            .unwrap();
        let key: [u8; 32] = STANDARD.decode(key).unwrap().try_into().unwrap();
        seal_for(&crypto_box::PublicKey::from(key), value)
    }

    pub fn callback(&self) -> (String, String) {
        let state = self.state.lock().unwrap();
        assert_eq!(state.errors, Vec::<String>::new());
        assert_eq!(state.callbacks.len(), 1, "{:?}", state.callbacks);
        let body = &state.callbacks[0];
        (
            body["conclusion"].as_str().unwrap().to_owned(),
            body["logs"].as_str().unwrap().to_owned(),
        )
    }

    pub fn assert_no_job_left_behind(&self) {
        let left: Vec<_> = std::fs::read_dir(self.jobs_dir()).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

pub fn merge(target: &mut Value, overrides: Value) {
    if let Value::Object(fields) = overrides {
        for (name, value) in fields {
            target[name] = value;
        }
    }
}

pub fn seal_for(key: &crypto_box::PublicKey, value: &str) -> Value {
    let sealed = key
        .seal(&mut crypto_box::aead::OsRng, value.as_bytes())
        .unwrap();
    json!({ "key_id": "k1", "ciphertext_b64": STANDARD.encode(sealed) })
}

pub fn claim(url: &str, commands: &str) -> Value {
    json!({
        "token": GIT_TOKEN,
        "clone_url": format!("{url}/repo.git"),
        "head_sha": "a".repeat(40),
        "timeout_minutes": 5,
        "image": null,
        "env": {},
        "commands_b64": STANDARD.encode(commands),
        "allowlist_json": [],
        "sealed_secrets": {},
        "id_token": ID_TOKEN,
        "callback_token": CALLBACK_TOKEN,
        "callback_url": format!("{url}/api/internal/ci/callback"),
    })
}

pub fn assert_ok(output: &Output) {
    assert!(
        output.status.success(),
        "{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn header(request: &Request, name: &str) -> String {
    request
        .headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_owned())
        .unwrap_or_default()
}

/// Server side of the signature, written from the specification rather than from the runner's code.
fn check_signature(
    state: &mut State,
    request: &Request,
    path: &str,
    body: &[u8],
) -> Result<(), String> {
    let registration = state.registrations.last().ok_or("no runner")?;
    let key = registration["signing_public_key_b64"]
        .as_str()
        .ok_or("no key")?;
    let key: [u8; 32] = STANDARD
        .decode(key)
        .map_err(|e| e.to_string())?
        .try_into()
        .map_err(|_| "signing key length")?;
    if header(request, "X-GitFacet-Runner-Id") != RUNNER_ID {
        return Err("runner id".into());
    }
    let timestamp = header(request, "X-GitFacet-Timestamp");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    if timestamp
        .parse::<u64>()
        .map_err(|e| e.to_string())?
        .abs_diff(now)
        > 60
    {
        return Err("timestamp".into());
    }
    let nonce = header(request, "X-GitFacet-Nonce");
    if nonce.len() != 32
        || !nonce
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(format!("nonce {nonce}"));
    }
    if !state.nonces.insert(nonce.clone()) {
        return Err("replayed nonce".into());
    }
    let digest: String = Sha256::digest(body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let payload = ["POST", path, &timestamp, &nonce, &digest].join("\n");
    let signature = header(request, "X-GitFacet-Signature");
    let signature = signature
        .strip_prefix("ed25519=")
        .ok_or("signature prefix")?;
    let signature = STANDARD.decode(signature).map_err(|e| e.to_string())?;
    let signature = Signature::from_slice(&signature).map_err(|e| e.to_string())?;
    VerifyingKey::from_bytes(&key)
        .and_then(|key| key.verify(payload.as_bytes(), &signature))
        .map_err(|e| e.to_string())
}

fn handle(mut request: Request, state: &Mutex<State>) {
    let mut body = Vec::new();
    request.as_reader().read_to_end(&mut body).unwrap();
    let url = request.url().to_owned();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    if path.starts_with("/repo.git/") {
        return serve_git(request, state, path, query, &body);
    }
    let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let (status, answer) = {
        let mut state = state.lock().unwrap();
        let state = &mut *state;
        assert_eq!(*request.method(), Method::Post);
        match path {
            "/api/v1/runner/register" => {
                if parsed["registration_token"] == REGISTRATION_TOKEN {
                    state.registrations.push(parsed);
                    (
                        200,
                        json!({
                            "runner_id": RUNNER_ID,
                            "pool_id": "33333333-3333-4333-8333-333333333333",
                            "workspace_id": "44444444-4444-4444-8444-444444444444",
                            "poll_interval_ms": 100,
                        }),
                    )
                } else {
                    (403, json!({ "error": "registration_refused" }))
                }
            }
            "/api/v1/runner/poll" | "/api/v1/runner/claim" => {
                if let Err(error) = check_signature(state, &request, path, &body) {
                    state.errors.push(error);
                    (401, json!({ "error": "invalid_signature" }))
                } else if path.ends_with("poll") {
                    state.polls.push(parsed);
                    match state.poll_script.pop_front() {
                        Some(status) => (status, json!({})),
                        None if state.jobs.is_empty() => (204, Value::Null),
                        None => (
                            200,
                            json!({ "job_id": JOB_ID, "lease_id": LEASE_ID, "claim_deadline": "2030-01-01T00:00:00Z" }),
                        ),
                    }
                } else if parsed == json!({ "job_id": JOB_ID, "lease_id": LEASE_ID }) {
                    state.claims += 1;
                    match state.jobs.pop_front() {
                        Some(claim) => (200, claim),
                        None => (409, json!({ "error": "lease_lost" })),
                    }
                } else {
                    state.errors.push(format!("claim body {parsed}"));
                    (400, json!({}))
                }
            }
            "/api/internal/ci/callback" => {
                if header(&request, "Authorization") != format!("Bearer {CALLBACK_TOKEN}") {
                    state.errors.push("callback authorization".into());
                    (403, json!({}))
                } else if let Some(status) = state.callback_script.pop_front() {
                    (status, json!({}))
                } else {
                    state.callbacks.push(parsed);
                    (200, json!({ "ok": true }))
                }
            }
            _ => (404, json!({})),
        }
    };
    let text = if status == 204 {
        String::new()
    } else {
        answer.to_string()
    };
    let _ = request.respond(Response::from_string(text).with_status_code(status));
}

/// Smart HTTP over `git upload-pack`, behind the single-use token.
fn serve_git(request: Request, state: &Mutex<State>, path: &str, query: &str, body: &[u8]) {
    let expected = format!("Basic {}", STANDARD.encode(format!("gfct:{GIT_TOKEN}")));
    if header(&request, "Authorization") != expected {
        let _ = request.respond(Response::from_string("denied").with_status_code(403));
        return;
    }
    let repo = state.lock().unwrap().repo.clone();
    let mut command = Command::new("git");
    command.args(["upload-pack", "--stateless-rpc"]);
    let (kind, prefix) = if path.ends_with("/info/refs") {
        assert_eq!(query, "service=git-upload-pack");
        command.arg("--advertise-refs");
        ("advertisement", "001e# service=git-upload-pack\n0000")
    } else {
        ("result", "")
    };
    let mut child = command
        .arg(repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(body).unwrap();
    let mut answer = prefix.as_bytes().to_vec();
    answer.extend(child.wait_with_output().unwrap().stdout);
    let content_type = format!("application/x-git-upload-pack-{kind}");
    let _ = request.respond(
        Response::from_data(answer)
            .with_header(Header::from_bytes("Content-Type", content_type).unwrap()),
    );
}
