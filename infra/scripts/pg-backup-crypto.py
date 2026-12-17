#!/usr/bin/env python3
"""Authenticated PostgreSQL backup encryption and minimal S3-compatible client."""
from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import hmac
import http.client
import json
import os
import secrets
import ssl
import struct
import subprocess
import sys
import tempfile
import urllib.parse
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import BinaryIO, NoReturn

MAGIC = b"GITFACET_PGBAK_V1"
SALT_BYTES = 16
IV_BYTES = 16
TAG_BYTES = 32
PBKDF2_ITERATIONS = 600_000
# derive_keys already stretches the master secret with 600k PBKDF2-HMAC-SHA256 iterations over
# the full 16-byte salt; OpenSSL enc -S accepts at most 8 bytes of salt.
OPENSSL_PBKDF2_ITERATIONS = 1000
KDF_HEADER_STRUCT = struct.Struct(">II")
MAX_KDF_ITERATIONS = 10_000_000
CHUNK_SIZE = 1024 * 1024
EMPTY_SHA256 = hashlib.sha256(b"").hexdigest()


def fail(message: str) -> NoReturn:
    print(f"pg-backup-crypto: {message}", file=sys.stderr)
    raise SystemExit(1)


def read_key(key_file: str | None) -> bytes:
    if key_file:
        try:
            value = Path(key_file).read_bytes()
        except OSError as exc:
            fail(f"cannot read key file: {exc}")
    else:
        value = os.environ.get("BACKUP_ENCRYPTION_KEY", "").encode()
    if not value:
        fail("BACKUP_ENCRYPTION_KEY or --key-file is required")
    if value.endswith(b"\n"):
        value = value.rstrip(b"\r\n")
    if not value:
        fail("encryption key is empty")
    return value


def derive_keys(password: bytes, salt: bytes, iterations: int = PBKDF2_ITERATIONS) -> tuple[bytes, bytes]:
    material = hashlib.pbkdf2_hmac("sha256", password, salt, iterations, dklen=64)
    return material[:32], material[32:]


def openssl_with_passphrase(args: list[str], passphrase: bytes, stdin: BinaryIO, stdout: BinaryIO) -> None:
    if b"\n" in passphrase or b"\x00" in passphrase:
        fail("openssl passphrase must not contain NUL or newline")
    line = passphrase + b"\n"
    read_fd, write_fd = os.pipe()
    try:
        os.set_inheritable(read_fd, True)
        proc = subprocess.Popen(
            ["openssl", "enc", *args, "-pass", f"fd:{read_fd}"],
            stdin=stdin,
            stdout=stdout,
            stderr=subprocess.PIPE,
            pass_fds=(read_fd,),
        )
        os.close(read_fd)
        read_fd = -1
        try:
            view = memoryview(line)
            written = 0
            while written < len(view):
                written += os.write(write_fd, view[written:])
        finally:
            os.close(write_fd)
            write_fd = -1
        stderr = proc.communicate()[1]
        if proc.returncode != 0:
            detail = stderr.decode("utf-8", "replace").strip()
            fail(f"openssl failed{': ' + detail if detail else ''}")
    finally:
        for fd in (read_fd, write_fd):
            if fd >= 0:
                try:
                    os.close(fd)
                except OSError:
                    pass


def copy_stream(source: BinaryIO, destination: BinaryIO, mac: hmac.HMAC | None = None) -> int:
    total = 0
    while True:
        block = source.read(CHUNK_SIZE)
        if not block:
            break
        destination.write(block)
        if mac is not None:
            mac.update(block)
        total += len(block)
    return total


def encrypt_file(source: Path, destination: Path, password: bytes) -> None:
    salt = secrets.token_bytes(SALT_BYTES)
    iv = secrets.token_bytes(IV_BYTES)
    pbkdf2_iterations = PBKDF2_ITERATIONS
    openssl_iterations = OPENSSL_PBKDF2_ITERATIONS
    enc_key, mac_key = derive_keys(password, salt, pbkdf2_iterations)
    passphrase = enc_key.hex().encode("ascii")
    header = MAGIC + KDF_HEADER_STRUCT.pack(pbkdf2_iterations, openssl_iterations) + salt + iv
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(prefix=".pgbak-cipher-", dir=destination.parent, mode="w+b") as cipher:
        os.chmod(cipher.name, 0o600)
        with source.open("rb") as source_file:
            openssl_with_passphrase(
                ["-aes-256-cbc", "-pbkdf2", "-iter", str(openssl_iterations), "-S", salt[:8].hex(), "-iv", iv.hex()],
                passphrase,
                source_file,
                cipher,
            )
        cipher.flush()
        cipher.seek(0)
        mac = hmac.new(mac_key, digestmod=hashlib.sha256)
        mac.update(header)
        temporary: Path | None = None
        try:
            with tempfile.NamedTemporaryFile(prefix=".pgbak-", dir=destination.parent, mode="wb", delete=False) as output:
                temporary = Path(output.name)
                os.chmod(output.name, 0o600)
                output.write(header)
                copy_stream(cipher, output, mac)
                output.write(mac.digest())
            os.replace(temporary, destination)
            temporary = None
        finally:
            if temporary is not None:
                temporary.unlink(missing_ok=True)


def read_and_verify(source: Path, password: bytes) -> tuple[bytes, bytes, bytes, int, Path]:
    size = source.stat().st_size
    header_len = len(MAGIC) + KDF_HEADER_STRUCT.size + SALT_BYTES + IV_BYTES
    minimum = header_len + TAG_BYTES + 16
    if size < minimum:
        fail("backup is truncated")
    with source.open("rb") as source_file:
        header = source_file.read(header_len)
        if not header.startswith(MAGIC):
            fail("unsupported backup magic header")
        kdf_offset = len(MAGIC)
        salt_offset = kdf_offset + KDF_HEADER_STRUCT.size
        pbkdf2_iterations, openssl_iterations = KDF_HEADER_STRUCT.unpack(header[kdf_offset:salt_offset])
        if not (1 <= pbkdf2_iterations <= MAX_KDF_ITERATIONS and 1 <= openssl_iterations <= MAX_KDF_ITERATIONS):
            fail("invalid KDF parameters in backup header")
        salt = header[salt_offset : salt_offset + SALT_BYTES]
        iv = header[-IV_BYTES:]
        ciphertext_length = size - len(header) - TAG_BYTES
        if ciphertext_length <= 0 or ciphertext_length % 16 != 0:
            fail("invalid ciphertext length")
        enc_key, mac_key = derive_keys(password, salt, pbkdf2_iterations)
        calculated = hmac.new(mac_key, digestmod=hashlib.sha256)
        calculated.update(header)
        temporary: Path | None = None
        try:
            with tempfile.NamedTemporaryFile(prefix=".pgbak-verified-", dir=source.parent, mode="wb", delete=False) as out:
                temporary = Path(out.name)
                os.chmod(out.name, 0o600)
                remaining = ciphertext_length
                while remaining:
                    block = source_file.read(min(CHUNK_SIZE, remaining))
                    if not block:
                        fail("backup is truncated")
                    calculated.update(block)
                    out.write(block)
                    remaining -= len(block)
                supplied = source_file.read(TAG_BYTES)
                if len(supplied) != TAG_BYTES or not hmac.compare_digest(calculated.digest(), supplied):
                    fail("authentication tag mismatch; refusing to decrypt")
            verified = temporary
            temporary = None
            return salt, iv, enc_key, openssl_iterations, verified
        finally:
            if temporary is not None:
                temporary.unlink(missing_ok=True)


def decrypt_file(source: Path, destination: Path, password: bytes) -> None:
    salt, iv, enc_key, openssl_iterations, verified_cipher = read_and_verify(source, password)
    passphrase = enc_key.hex().encode("ascii")
    destination.parent.mkdir(parents=True, exist_ok=True)
    try:
        with verified_cipher.open("rb") as cipher, destination.open("wb") as output:
            destination.chmod(0o600)
            openssl_with_passphrase(
                ["-d", "-aes-256-cbc", "-pbkdf2", "-iter", str(openssl_iterations), "-S", salt[:8].hex(), "-iv", iv.hex()],
                passphrase,
                cipher,
                output,
            )
    finally:
        verified_cipher.unlink(missing_ok=True)


def env_first(*names: str, default: str = "") -> str:
    for name in names:
        value = os.environ.get(name)
        if value:
            return value
    return default


class S3Client:
    def __init__(self) -> None:
        endpoint = env_first("BACKUP_S3_ENDPOINT", "S3_ENDPOINT", "R2_ENDPOINT")
        bucket = env_first("BACKUP_S3_BUCKET", "S3_BUCKET", "R2_BUCKET")
        explicit_access = env_first("BACKUP_S3_ACCESS_KEY_ID", "S3_ACCESS_KEY_ID", "R2_ACCESS_KEY_ID")
        explicit_secret = env_first("BACKUP_S3_SECRET_ACCESS_KEY", "S3_SECRET_ACCESS_KEY", "R2_SECRET_ACCESS_KEY")
        using_explicit_creds = bool(explicit_access or explicit_secret)
        access = explicit_access or env_first("AWS_ACCESS_KEY_ID")
        secret = explicit_secret or env_first("AWS_SECRET_ACCESS_KEY")
        if not endpoint or not bucket or not access or not secret:
            fail("S3 endpoint, bucket, access key, and secret key are required")
        self.endpoint = endpoint.rstrip("/")
        self.bucket = bucket
        self.access = access
        self.secret = secret
        self.region = (
            env_first("BACKUP_S3_REGION", "S3_REGION", "R2_REGION", default="auto")
            if using_explicit_creds
            else env_first("BACKUP_S3_REGION", "S3_REGION", "R2_REGION", "AWS_REGION", default="auto")
        )
        self.service = env_first("BACKUP_S3_SERVICE", "S3_SERVICE", "R2_SERVICE", default="s3")

    def _url(self, key: str = "", query: str = "") -> str:
        path = "/" + urllib.parse.quote(self.bucket, safe="")
        if key:
            path += "/" + urllib.parse.quote(key, safe="/-_.~")
        return self.endpoint + path + ("?" + query if query else "")

    def _sha256_file(self, path: Path) -> tuple[str, int]:
        hasher = hashlib.sha256()
        total = 0
        with path.open("rb") as handle:
            while True:
                block = handle.read(CHUNK_SIZE)
                if not block:
                    break
                hasher.update(block)
                total += len(block)
        return hasher.hexdigest(), total

    def _sign_headers(
        self,
        method: str,
        key: str = "",
        query: str = "",
        payload_hash: str = EMPTY_SHA256,
        headers: dict[str, str] | None = None,
    ) -> tuple[urllib.parse.SplitResult, str, dict[str, str]]:
        url = self._url(key, query)
        parsed = urllib.parse.urlsplit(url)
        host = parsed.netloc
        now = dt.datetime.now(dt.timezone.utc)
        amz_date = now.strftime("%Y%m%dT%H%M%SZ")
        date = now.strftime("%Y%m%d")
        signed = {
            "host": host,
            "x-amz-content-sha256": payload_hash,
            "x-amz-date": amz_date,
        }
        for name, value in (headers or {}).items():
            signed[name.lower()] = value.strip()
        canonical_headers = "".join(f"{name}:{signed[name]}\n" for name in sorted(signed))
        signed_names = ";".join(sorted(signed))
        canonical_query = "&".join(
            f"{urllib.parse.quote(k, safe='-_.~')}={urllib.parse.quote(v, safe='-_.~')}"
            for k, v in sorted(urllib.parse.parse_qsl(query, keep_blank_values=True))
        )
        canonical_path = urllib.parse.quote(urllib.parse.unquote(parsed.path), safe="/-_.~")
        canonical_request = "\n".join([method, canonical_path, canonical_query, canonical_headers, signed_names, payload_hash])
        scope = f"{date}/{self.region}/{self.service}/aws4_request"
        string_to_sign = "\n".join([
            "AWS4-HMAC-SHA256",
            amz_date,
            scope,
            hashlib.sha256(canonical_request.encode()).hexdigest(),
        ])

        def sign(key_bytes: bytes, message: str) -> bytes:
            return hmac.new(key_bytes, message.encode(), hashlib.sha256).digest()

        k_date = sign(("AWS4" + self.secret).encode(), date)
        k_region = sign(k_date, self.region)
        k_service = sign(k_region, self.service)
        signing_key = sign(k_service, "aws4_request")
        signature = hmac.new(signing_key, string_to_sign.encode(), hashlib.sha256).hexdigest()
        request_headers = {"Host": host, "x-amz-content-sha256": payload_hash, "x-amz-date": amz_date}
        request_headers.update(headers or {})
        request_headers["Authorization"] = (
            f"AWS4-HMAC-SHA256 Credential={self.access}/{scope}, "
            f"SignedHeaders={signed_names}, Signature={signature}"
        )
        target = parsed.path + ("?" + parsed.query if parsed.query else "")
        return parsed, target, request_headers

    def _open_connection(self, parsed: urllib.parse.SplitResult) -> http.client.HTTPConnection:
        if parsed.scheme == "https":
            return http.client.HTTPSConnection(parsed.netloc, timeout=60, context=ssl.create_default_context())
        if parsed.scheme == "http":
            return http.client.HTTPConnection(parsed.netloc, timeout=60)
        fail(f"unsupported S3 endpoint scheme: {parsed.scheme}")

    def _check_response(self, method: str, key: str, response: http.client.HTTPResponse) -> None:
        if response.status >= 300:
            detail = response.read(512).decode("utf-8", "replace")
            fail(f"S3 {method} {key or '/'} failed with HTTP {response.status}: {detail}")

    def _request(self, method: str, key: str = "", query: str = "", headers: dict[str, str] | None = None) -> bytes:
        parsed, target, request_headers = self._sign_headers(method, key, query, EMPTY_SHA256, headers)
        conn = self._open_connection(parsed)
        try:
            conn.request(method, target, body=None, headers=request_headers)
            response = conn.getresponse()
            self._check_response(method, key, response)
            return response.read()
        except (OSError, http.client.HTTPException) as exc:
            fail(f"S3 request failed: {exc}")
        finally:
            conn.close()

    def put(self, key: str, path: Path) -> None:
        payload_hash, size = self._sha256_file(path)
        extra = {"Content-Type": "application/octet-stream", "Content-Length": str(size)}
        parsed, target, request_headers = self._sign_headers("PUT", key, payload_hash=payload_hash, headers=extra)
        conn = self._open_connection(parsed)
        try:
            conn.putrequest("PUT", target, skip_host=True, skip_accept_encoding=True)
            for name, value in request_headers.items():
                conn.putheader(name, value)
            conn.endheaders()
            with path.open("rb") as handle:
                while True:
                    block = handle.read(CHUNK_SIZE)
                    if not block:
                        break
                    conn.send(block)
            response = conn.getresponse()
            self._check_response("PUT", key, response)
            response.read()
        except (OSError, http.client.HTTPException) as exc:
            fail(f"S3 request failed: {exc}")
        finally:
            conn.close()

    def get(self, key: str, path: Path) -> None:
        parsed, target, request_headers = self._sign_headers("GET", key, payload_hash=EMPTY_SHA256)
        path.parent.mkdir(parents=True, exist_ok=True)
        conn = self._open_connection(parsed)
        temporary: Path | None = None
        try:
            conn.request("GET", target, body=None, headers=request_headers)
            response = conn.getresponse()
            self._check_response("GET", key, response)
            with tempfile.NamedTemporaryFile(prefix=".pgbak-dl-", dir=path.parent, mode="wb", delete=False) as output:
                temporary = Path(output.name)
                os.chmod(output.name, 0o600)
                while True:
                    block = response.read(CHUNK_SIZE)
                    if not block:
                        break
                    output.write(block)
            os.replace(temporary, path)
            temporary = None
        except (OSError, http.client.HTTPException) as exc:
            fail(f"S3 request failed: {exc}")
        finally:
            conn.close()
            if temporary is not None:
                temporary.unlink(missing_ok=True)

    def delete(self, key: str) -> None:
        self._request("DELETE", key)

    def list(self, prefix: str = "") -> list[dict[str, str | int]]:
        items: list[dict[str, str | int]] = []
        token = ""
        while True:
            params = {"list-type": "2", "prefix": prefix}
            if token:
                params["continuation-token"] = token
            query = urllib.parse.urlencode(params)
            root = ET.fromstring(self._request("GET", query=query))
            for item in root.findall("{*}Contents"):
                key = item.findtext("{*}Key", "")
                size = int(item.findtext("{*}Size", "0"))
                modified = item.findtext("{*}LastModified", "")
                items.append({"key": key, "size": size, "last_modified": modified})
            truncated = root.findtext("{*}IsTruncated", "false").lower() == "true"
            token = root.findtext("{*}NextContinuationToken", "") if truncated else ""
            if not token:
                return items


def s3_command(args: argparse.Namespace) -> None:
    client = S3Client()
    if args.s3_command == "put":
        client.put(args.key, Path(args.file))
    elif args.s3_command == "get":
        client.get(args.key, Path(args.output))
    elif args.s3_command == "list":
        print(json.dumps(client.list(args.prefix), separators=(",", ":")))
    elif args.s3_command == "delete":
        client.delete(args.key)
    elif args.s3_command == "latest":
        objects = [x for x in client.list(args.prefix) if str(x["key"]).endswith(".pgbak")]
        if not objects:
            fail(f"no backup objects found under prefix {args.prefix!r}")
        objects.sort(key=lambda x: (str(x["last_modified"]), str(x["key"])))
        print(str(objects[-1]["key"]))
    elif args.s3_command == "prune":
        if args.retain_days < 1:
            fail("--retain-days must be at least 1")
        items = client.list(args.prefix)
        backups = [x for x in items if str(x["key"]).endswith(".pgbak")]
        protected = set(args.keep_key)
        if backups:
            backups.sort(key=lambda x: (str(x["last_modified"]), str(x["key"])))
            newest = str(backups[-1]["key"])
            protected.add(newest)
            protected.add(newest[:-6] + ".json")
        cutoff = dt.datetime.now(dt.timezone.utc) - dt.timedelta(days=args.retain_days)
        for item in items:
            key = str(item["key"])
            if key in protected:
                continue
            modified = str(item["last_modified"])
            try:
                when = dt.datetime.fromisoformat(modified.replace("Z", "+00:00"))
            except ValueError:
                continue
            if when < cutoff:
                client.delete(key)
                print(key)


def parser() -> argparse.ArgumentParser:
    root = argparse.ArgumentParser(description=__doc__)
    sub = root.add_subparsers(dest="command", required=True)
    for name in ("encrypt", "decrypt"):
        p = sub.add_parser(name)
        p.add_argument("--input", required=True)
        p.add_argument("--output", required=True)
        p.add_argument("--key-file")
    for name in ("put", "get", "list", "latest", "delete", "prune"):
        p = sub.add_parser("s3-" + name)
        p.set_defaults(s3_command=name)
        if name in ("put", "get", "delete"):
            p.add_argument("--key", required=True)
        if name == "put":
            p.add_argument("--file", required=True)
        if name == "get":
            p.add_argument("--output", required=True)
        if name in ("list", "latest", "prune"):
            p.add_argument("--prefix", default="")
        if name == "prune":
            p.add_argument("--retain-days", required=True, type=int)
            p.add_argument("--keep-key", action="append", default=[])
    return root


def main() -> None:
    args = parser().parse_args()
    if args.command == "encrypt":
        encrypt_file(Path(args.input), Path(args.output), read_key(args.key_file))
    elif args.command == "decrypt":
        decrypt_file(Path(args.input), Path(args.output), read_key(args.key_file))
    else:
        s3_command(args)


if __name__ == "__main__":
    main()
