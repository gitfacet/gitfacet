#!/usr/bin/env bash
# End-to-end encrypted backup, S3 compatibility, tamper detection, and restore drill.
# shellcheck shell=bash
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
pg_image="${PG_BACKUP_IMAGE:-postgres:18-alpine@sha256:8b91ad9fee480dd9c050dd82285299bd6922db2a7cf19afb00fdb936ec561ce5}"
name="gitfacet-pg-backup-test-$$"
pass="backup-test-$$"
tmp=$(mktemp -d)
mock_pid=''
cleanup() {
  [[ -z $mock_pid ]] || kill "$mock_pid" 2>/dev/null || true
  docker rm -f "$name" >/dev/null 2>&1 || true
  rm -rf "$tmp"
}
trap cleanup EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

if ! command -v docker >/dev/null 2>&1; then fail 'Docker is required'; fi
if [[ ! -d "$root/web/node_modules/pg" ]]; then
  (cd "$root/web" && npm ci --ignore-scripts --no-audit --no-fund >/dev/null)
fi

docker run -d --name "$name" -e POSTGRES_PASSWORD="$pass" -e POSTGRES_DB=gitfacet -p 127.0.0.1::5432 "$pg_image" >/dev/null
port=''
for _ in $(seq 1 90); do
  if docker exec "$name" psql -h 127.0.0.1 -U postgres -d gitfacet -c 'SELECT 1' >/dev/null 2>&1; then
    port=$(docker port "$name" 5432/tcp | head -1 | sed 's/.*://')
    break
  fi
  [[ $(docker inspect -f '{{.State.Running}}' "$name" 2>/dev/null || echo false) == true ]] || break
  sleep 1
done
[[ -n $port ]] || { docker logs --tail 80 "$name" >&2 || true; fail 'Postgres did not start'; }
export DATABASE_URL="postgresql://postgres:${pass}@127.0.0.1:${port}/gitfacet"
export BACKUP_ENCRYPTION_KEY='test-only-backup-key-change-me'
psql_q() { docker exec "$name" psql -U postgres -d "${2:-gitfacet}" --no-psqlrc --tuples-only --no-align --command="$1"; }

(cd "$root/web" && node db/migrate.mjs >"$tmp/migrate.log")
grep -q 'database up to date\|migration applied: 0005_better_auth' "$tmp/migrate.log" || { cat "$tmp/migrate.log"; fail 'migrations did not complete'; }
psql_q "INSERT INTO organization (id, name, slug, \"createdAt\") VALUES ('org_backup', 'Backup Org', 'backup-org', now());
INSERT INTO \"user\" (id, name, email, \"emailVerified\", \"createdAt\", \"updatedAt\") VALUES ('user_backup', 'Backup User', 'backup@example.test', true, now(), now());
INSERT INTO member (id, \"organizationId\", \"userId\", role, \"createdAt\") VALUES ('member_backup', 'org_backup', 'user_backup', 'owner', now());
INSERT INTO jwks (id, \"publicKey\", \"privateKey\", \"createdAt\") VALUES ('jwks_backup', 'public-key', 'private-key', now());
INSERT INTO workspaces (id, org_id, slug, name) VALUES ('00000000-0000-0000-0000-000000000001', 'org_backup', 'backup-org', 'Backup Org');
INSERT INTO github_installations (installation_id, workspace_id, org_id, account_id, account_login, account_type, repository_selection, html_url, installed_by_user_id, installed_by_github_id, installed_by_github_login) VALUES (9001, '00000000-0000-0000-0000-000000000001', 'org_backup', 9101, 'backup-org', 'Organization', 'selected', 'https://github.com/organizations/backup-org', 'user_backup', 9102, 'backup-user');
INSERT INTO workspace_repos (id, workspace_id, github_repo, github_repo_id, default_branch, private, enabled, github_app_installation_id) VALUES ('00000000-0000-0000-0000-000000000002', '00000000-0000-0000-0000-000000000001', 'backup-org/repository', 9201, 'main', true, true, 9001);
INSERT INTO workspace_service_accounts (machine_id, workspace_id, repo_id, client_id) VALUES ('mch_backup123', '00000000-0000-0000-0000-000000000001', '00000000-0000-0000-0000-000000000002', 'gfc_00000000000000000000000000000001');
INSERT INTO workspace_service_account_secrets (id, machine_id, name, secret_hash, created_by) VALUES ('00000000-0000-0000-0000-000000000003', 'mch_backup123', 'drill', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'user_backup');" >/dev/null

cat >"$tmp/mock-s3.py" <<'PY'
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, parse_qsl, quote, unquote, urlsplit
from xml.sax.saxutils import escape
import hashlib
import hmac
import re
store = {}
ACCESS_KEY = 'test-access'
SECRET_KEY = 'test-secret'
REGION = 'auto'
SERVICE = 's3'
AUTH_RE = re.compile(
    r'^AWS4-HMAC-SHA256 Credential=([^/]+)/([^/]+)/([^/]+)/([^/]+)/aws4_request,\s*'
    r'SignedHeaders=([^,]+),\s*Signature=([0-9a-f]{64})$'
)

def sig_sign(key_bytes, msg):
    return hmac.new(key_bytes, msg.encode(), hashlib.sha256).digest()

class Handler(BaseHTTPRequestHandler):
    def key(self):
        parts = unquote(urlsplit(self.path).path).split('/', 2)
        return parts[2] if len(parts) > 2 else ''
    def verify_sigv4(self, body):
        auth = self.headers.get('Authorization', '')
        m = AUTH_RE.match(auth)
        if not m:
            return False
        access, cred_date, region, service, signed_names, sig = m.groups()
        if access != ACCESS_KEY or region != REGION or service != SERVICE:
            return False
        amz_date = self.headers.get('x-amz-date', '')
        payload_hash = self.headers.get('x-amz-content-sha256', '')
        if not amz_date.startswith(cred_date):
            return False
        if payload_hash != hashlib.sha256(body).hexdigest():
            return False
        header_list = signed_names.split(';')
        if not {'host', 'x-amz-content-sha256', 'x-amz-date'}.issubset(set(header_list)):
            return False
        canonical_headers = ''.join(f'{h}:{self.headers.get(h, "").strip()}\n' for h in header_list)
        parsed = urlsplit(self.path)
        canonical_path = quote(unquote(parsed.path), safe='/-_.~')
        canonical_query = '&'.join(
            f"{quote(k, safe='-_.~')}={quote(v, safe='-_.~')}"
            for k, v in sorted(parse_qsl(parsed.query, keep_blank_values=True))
        )
        canonical_request = '\n'.join([self.command, canonical_path, canonical_query, canonical_headers, signed_names, payload_hash])
        scope = f'{cred_date}/{region}/{service}/aws4_request'
        string_to_sign = '\n'.join([
            'AWS4-HMAC-SHA256',
            amz_date,
            scope,
            hashlib.sha256(canonical_request.encode()).hexdigest(),
        ])
        k_date = sig_sign(('AWS4' + SECRET_KEY).encode(), cred_date)
        k_region = sig_sign(k_date, region)
        k_service = sig_sign(k_region, service)
        signing_key = sig_sign(k_service, 'aws4_request')
        expected = hmac.new(signing_key, string_to_sign.encode(), hashlib.sha256).hexdigest()
        return hmac.compare_digest(expected, sig)
    def deny(self):
        self.send_response(403); self.end_headers()
    def do_PUT(self):
        body = self.rfile.read(int(self.headers.get('Content-Length', '0')))
        if not self.verify_sigv4(body):
            self.deny(); return
        store[self.key()] = body
        self.send_response(200); self.end_headers()
    def do_GET(self):
        if not self.verify_sigv4(b''):
            self.deny(); return
        parsed = urlsplit(self.path); query = parse_qs(parsed.query)
        if query.get('list-type') == ['2']:
            prefix = query.get('prefix', [''])[0]
            rows = []
            for key, value in sorted(store.items()):
                if key.startswith(prefix):
                    stamp = '2000-01-01T00:00:00.000Z' if 'old-object' in key or 'only-old' in key else '2099-01-01T00:00:00.000Z'
                    rows.append(f'<Contents><Key>{escape(key)}</Key><Size>{len(value)}</Size><LastModified>{stamp}</LastModified></Contents>')
            body = ('<?xml version="1.0" encoding="UTF-8"?><ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">' + ''.join(rows) + '</ListBucketResult>').encode()
        else:
            body = store.get(self.key(), b'')
            if not body and self.key() not in store:
                self.send_response(404); self.end_headers(); return
        self.send_response(200); self.send_header('Content-Length', str(len(body))); self.end_headers(); self.wfile.write(body)
    def do_DELETE(self):
        if not self.verify_sigv4(b''):
            self.deny(); return
        store.pop(self.key(), None); self.send_response(204); self.end_headers()
    def log_message(self, *_args): pass
server = HTTPServer(('127.0.0.1', 0), Handler)
print(server.server_port, flush=True)
server.serve_forever()
PY
python3 "$tmp/mock-s3.py" >"$tmp/mock-port" &
mock_pid=$!
for _ in $(seq 1 50); do [[ -s $tmp/mock-port ]] && break; sleep 0.1; done
mock_port=$(cat "$tmp/mock-port")
export BACKUP_S3_ENDPOINT="http://127.0.0.1:$mock_port"
export BACKUP_S3_BUCKET='test-bucket'
export S3_ACCESS_KEY_ID='test-access'
export S3_SECRET_ACCESS_KEY='test-secret'
export BACKUP_S3_PREFIX='drill-backups'
# Verify mock S3 enforces AWS SigV4 (unsigned requests must receive HTTP 403).
unsigned_status=$(curl -s -o /dev/null -w '%{http_code}' -X PUT "$BACKUP_S3_ENDPOINT/$BACKUP_S3_BUCKET/drill-backups/staging/unsigned.pgbak" --data-binary bad)
[[ $unsigned_status == 403 ]] || fail "mock S3 allowed unsigned request (status=$unsigned_status)"
# Seed an old object using SigV4 so retention pruning has a real deletion to verify.
printf 'old' >"$tmp/old.bin"
python3 "$root/infra/scripts/pg-backup-crypto.py" s3-put --key 'drill-backups/staging/old-object.pgbak' --file "$tmp/old.bin"

bash "$root/infra/scripts/pg-backup.sh" --output "$tmp/backup" --env-name staging --upload --retain-days 30
backup="$tmp/backup.pgbak"
manifest="$tmp/backup.json"
[[ -s $backup && -s $manifest ]] || fail 'backup or manifest was not created'
python3 "$root/infra/scripts/pg-backup-crypto.py" s3-list --prefix drill-backups/staging/ | grep -q 'backup-[0-9][0-9]*T[0-9][0-9]*Z-[0-9][0-9]*\.pgbak' || fail 'uploaded backup missing'
if python3 "$root/infra/scripts/pg-backup-crypto.py" s3-list --prefix drill-backups/staging/ | grep -q old-object; then fail 'retention pruning did not delete old object'; fi
latest_key=$(python3 "$root/infra/scripts/pg-backup-crypto.py" s3-latest --prefix drill-backups/staging/)
grep -q 'backup-[0-9][0-9]*T[0-9][0-9]*Z-[0-9][0-9]*\.pgbak' <<<"$latest_key" || fail 'latest lookup failed'
python3 "$root/infra/scripts/pg-backup-crypto.py" s3-get --key "$latest_key" --output "$tmp/download.pgbak"
cmp "$backup" "$tmp/download.pgbak" || fail 'download differs from uploaded backup'

if BACKUP_ENCRYPTION_KEY='wrong-key' python3 "$root/infra/scripts/pg-backup-crypto.py" decrypt --input "$backup" --output "$tmp/wrong.dump" >/dev/null 2>&1; then fail 'wrong key was accepted'; fi
cp "$backup" "$tmp/tampered.pgbak"
python3 - "$tmp/tampered.pgbak" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1]); data = bytearray(path.read_bytes()); data[len(data) // 2] ^= 1; path.write_bytes(data)
PY
if python3 "$root/infra/scripts/pg-backup-crypto.py" decrypt --input "$tmp/tampered.pgbak" --output "$tmp/tampered.dump" >/dev/null 2>&1; then fail 'tampered backup was accepted'; fi

if bash "$root/infra/scripts/pg-restore.sh" --input "$backup" >/dev/null 2>"$tmp/guard.err"; then fail 'non-empty target guard did not fail'; fi
grep -q 'yes-overwrite-target' "$tmp/guard.err" || fail 'guard error was not actionable'
if bash "$root/infra/scripts/pg-restore.sh" --input "$backup" --yes-overwrite-target --expected-db wrong --clean --if-exists >/dev/null 2>"$tmp/mismatch.err"; then fail 'mismatched expected database was accepted'; fi
grep -q 'does not match target database' "$tmp/mismatch.err" || fail 'mismatch error was not actionable'

docker exec "$name" createdb -U postgres gitfacet_restored
export DATABASE_URL="postgresql://postgres:${pass}@127.0.0.1:${port}/gitfacet_restored"
bash "$root/infra/scripts/pg-restore.sh" --input "$tmp/download.pgbak" >"$tmp/restore.log"
grep -q 'workspaces: 1 rows' "$tmp/restore.log" || fail 'restored workspace count is wrong'
grep -q 'workspace_service_account_secrets: 1 rows' "$tmp/restore.log" || fail 'restored secret count is wrong'
[[ $(psql_q "SELECT name FROM organization WHERE id = 'org_backup'" gitfacet_restored) == 'Backup Org' ]] || fail 'organization content mismatch'
[[ $(psql_q "SELECT github_repo FROM workspace_repos WHERE id = '00000000-0000-0000-0000-000000000002'" gitfacet_restored) == 'backup-org/repository' ]] || fail 'repository content mismatch'
(cd "$root/web" && node db/migrate.mjs >"$tmp/restored-migrate.log")
grep -q 'database up to date' "$tmp/restored-migrate.log" || { cat "$tmp/restored-migrate.log"; fail 'restored database was not up to date'; }

# Regression: overwrite restore drops post-backup tables so subsequent migrations stay valid.
psql_q "CREATE TABLE public.post_backup_extra (id int PRIMARY KEY);" gitfacet_restored >/dev/null
bash "$root/infra/scripts/pg-restore.sh" --input "$tmp/download.pgbak" \
  --yes-overwrite-target --expected-db gitfacet_restored --clean --if-exists >"$tmp/overwrite-restore.log"
[[ $(psql_q "SELECT to_regclass('public.post_backup_extra') IS NULL" gitfacet_restored | tr -d '[:space:]') == t ]] || fail 'overwrite restore kept post_backup_extra table'
(cd "$root/web" && node db/migrate.mjs >"$tmp/overwrite-migrate.log")
grep -q 'database up to date' "$tmp/overwrite-migrate.log" || { cat "$tmp/overwrite-migrate.log"; fail 'overwrite-restored database was not up to date'; }

# Regression: S3_* / BACKUP_S3_* credentials and region take precedence over AWS_*.
AWS_ACCESS_KEY_ID='wrong-aws' AWS_SECRET_ACCESS_KEY='wrong-aws' AWS_REGION='us-east-1' \
  python3 "$root/infra/scripts/pg-backup-crypto.py" s3-list --prefix 'drill-backups/staging/' | grep -q 'backup-' \
  || fail 'AWS_* env vars overrode explicit S3_* credentials'

# Regression: hex-encoded OpenSSL passphrases ignore NUL/newline in raw key bytes and never truncate.
python3 - "$root/infra/scripts/pg-backup-crypto.py" "$tmp" <<'PY'
import importlib.util, io, sys
from pathlib import Path
spec = importlib.util.spec_from_file_location("pg_backup_crypto", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
tmp = Path(sys.argv[2])
src = tmp / "hex-src.bin"
src.write_bytes(b"regression-payload-bytes" * 4)
outs = []
for tail in (b"\x01", b"\x02"):
    raw_key = b"\x00\n" + b"a" * 29 + tail
    out = tmp / f"hex-{tail.hex()}.enc"
    with src.open("rb") as fi, out.open("wb") as fo:
        mod.openssl_with_passphrase(
            ["-aes-256-cbc", "-pbkdf2", "-iter", "1000", "-S", "0011223344556677", "-iv", "00112233445566778899aabbccddeeff"],
            raw_key.hex().encode("ascii"),
            fi,
            fo,
        )
    outs.append(out.read_bytes())
assert outs[0] != outs[1], "OpenSSL truncated hex passphrase starting with NUL/LF bytes"
PY

# Regression: Docker pg_restore container fallback with -i reads custom dump from stdin.
python3 "$root/infra/scripts/pg-backup-crypto.py" decrypt --input "$tmp/download.pgbak" --output "$tmp/stdin-check.dump"
docker run --rm -i "$pg_image" pg_restore --list <"$tmp/stdin-check.dump" >"$tmp/stdin-list.txt"
grep -q 'TABLE DATA public workspaces' "$tmp/stdin-list.txt" || fail 'Docker -i pg_restore did not read dump from stdin'

# Regression: KDF parameters stored in the authenticated header keep older backups decryptable across constant changes.
python3 - "$root/infra/scripts/pg-backup-crypto.py" "$tmp" <<'PY'
import importlib.util, sys
from pathlib import Path
spec = importlib.util.spec_from_file_location("pg_backup_crypto", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
tmp = Path(sys.argv[2])
plain = tmp / "kdf-plain.bin"
enc = tmp / "kdf-custom.pgbak"
dec = tmp / "kdf-dec.bin"
plain.write_bytes(b"kdf-header-regression-payload" * 3)
orig_pbkdf2, orig_ossl = mod.PBKDF2_ITERATIONS, mod.OPENSSL_PBKDF2_ITERATIONS
mod.PBKDF2_ITERATIONS = 5000
mod.OPENSSL_PBKDF2_ITERATIONS = 500
mod.encrypt_file(plain, enc, b"kdf-secret")
mod.PBKDF2_ITERATIONS = orig_pbkdf2
mod.OPENSSL_PBKDF2_ITERATIONS = orig_ossl
mod.decrypt_file(enc, dec, b"kdf-secret")
assert dec.read_bytes() == plain.read_bytes(), "decrypted output differed across KDF constant change"
PY

# Regression: prune rejects --retain-days 0 and never deletes the newest backup object.
if bash "$root/infra/scripts/pg-backup.sh" --output "$tmp/zero" --retain-days 0 >/dev/null 2>"$tmp/zero.err"; then
  fail '--retain-days 0 was accepted'
fi
grep -q 'positive integer' "$tmp/zero.err" || fail '--retain-days 0 error message was not actionable'
printf 'backup' >"$tmp/only-old.pgbak"
printf '{}' >"$tmp/only-old.json"
python3 "$root/infra/scripts/pg-backup-crypto.py" s3-put --key 'drill-backups/prune-guard/only-old.pgbak' --file "$tmp/only-old.pgbak"
python3 "$root/infra/scripts/pg-backup-crypto.py" s3-put --key 'drill-backups/prune-guard/only-old.json' --file "$tmp/only-old.json"
python3 "$root/infra/scripts/pg-backup-crypto.py" s3-prune --prefix 'drill-backups/prune-guard/' --retain-days 1
python3 "$root/infra/scripts/pg-backup-crypto.py" s3-list --prefix 'drill-backups/prune-guard/' | grep -q 'only-old\.pgbak' || fail 's3-prune deleted newest backup object'
python3 "$root/infra/scripts/pg-backup-crypto.py" s3-list --prefix 'drill-backups/prune-guard/' | grep -q 'only-old\.json' || fail 's3-prune deleted newest backup manifest'

# Regression: multi-chunk (> 2 MiB) streaming S3 upload and download match byte-for-byte.
python3 -c 'import os, sys; open(sys.argv[1], "wb").write(os.urandom(2_500_000))' "$tmp/large.bin"
python3 "$root/infra/scripts/pg-backup-crypto.py" s3-put --key 'drill-backups/staging/large.bin' --file "$tmp/large.bin"
python3 "$root/infra/scripts/pg-backup-crypto.py" s3-get --key 'drill-backups/staging/large.bin' --output "$tmp/large-dl.bin"
cmp "$tmp/large.bin" "$tmp/large-dl.bin" || fail 'multi-chunk streaming S3 round-trip mismatch'

echo 'OK: PostgreSQL backup, authenticated encryption, S3 operations, retention, tamper checks, guards, and restore drill passed'
