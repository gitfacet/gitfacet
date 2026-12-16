#!/usr/bin/env python3
"""Run pinned Josh as a deterministic, test-only tree/commit oracle."""
from __future__ import annotations

import argparse
import atexit
import http.server
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from typing import Any
from urllib.parse import unquote, urlsplit, quote

JOSH_IMAGE = (
    "joshproject/josh-proxy:r26.08.28@"
    "sha256:3c4fa03fffcd1578d613660889bf1ea8f59388a38b8301b1fba82f786d6b5a4b"
)


def run(cmd: list[str], *, cwd: str | None = None, check: bool = True,
        input_data: bytes | None = None) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        cmd, cwd=cwd, input=input_data, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        check=check,
    )


class GitHttpBackend(http.server.BaseHTTPRequestHandler):
    """Small CGI adapter for git http-backend, serving only one project root."""

    server_version = "git-http-backend/1"

    def log_message(self, _format: str, *args: Any) -> None:
        # The oracle's stdout is machine-readable. Diagnostics go to stderr.
        # Keep machine-readable stdout and ordinary oracle diagnostics separate. Callers
        # that need transport traces can enable them by instrumenting the test server.
        return

    def do_GET(self) -> None:  # noqa: N802
        self._run_backend()

    def do_POST(self) -> None:  # noqa: N802
        self._run_backend()

    def _run_backend(self) -> None:
        parsed = urlsplit(self.path)
        path_info = unquote(parsed.path)
        # Josh forwards its conventional /git/<repo>.git prefix. The CGI backend's
        # project root is the directory containing the bare repository itself.
        if path_info == "/git" or path_info.startswith("/git/"):
            path_info = path_info[4:] or "/"
        project_root = self.server.project_root  # type: ignore[attr-defined]
        # Keep git http-backend from serving paths outside project_root. It also rejects
        # malformed traversal, but this check makes the test server's contract explicit.
        if ".." in Path(path_info).parts:
            self.send_error(400, "path traversal")
            return
        content_length = int(self.headers.get("Content-Length", "0") or "0")
        body = self.rfile.read(content_length) if content_length else b""
        env = os.environ.copy()
        env.update({
            "GIT_PROJECT_ROOT": project_root,
            "GIT_HTTP_EXPORT_ALL": "1",
            "PATH_INFO": path_info,
            "REQUEST_METHOD": self.command,
            "QUERY_STRING": parsed.query,
            "CONTENT_TYPE": self.headers.get("Content-Type", ""),
            "CONTENT_LENGTH": str(content_length),
            "REMOTE_ADDR": self.client_address[0],
            "SERVER_NAME": self.server.server_address[0],
            "SERVER_PORT": str(self.server.server_address[1]),
            "SERVER_PROTOCOL": "HTTP/1.1",
            "HTTP_HOST": self.headers.get("Host", ""),
        })
        try:
            proc = subprocess.run(
                ["git", "http-backend"], input=body, stdout=subprocess.PIPE,
                stderr=subprocess.PIPE, env=env, check=False,
            )
        except OSError as exc:
            self.send_error(500, str(exc))
            return
        if proc.stderr:
            print(proc.stderr.decode("utf-8", "replace"), file=sys.stderr, end="")
        header_bytes, separator, payload = proc.stdout.partition(b"\r\n\r\n")
        if not separator:
            header_bytes, separator, payload = proc.stdout.partition(b"\n\n")
        if not separator:
            self.send_error(500, "git http-backend returned no CGI headers")
            return
        status = 200
        headers: list[tuple[str, str]] = []
        for line in header_bytes.replace(b"\r\n", b"\n").split(b"\n"):
            if not line:
                continue
            name, _, value = line.partition(b":")
            if not _:
                continue
            name_text = name.decode("latin-1")
            value_text = value.lstrip().decode("latin-1")
            if name_text.lower() == "status":
                try:
                    status = int(value_text.split(None, 1)[0])
                except (ValueError, IndexError):
                    status = 500
            else:
                headers.append((name_text, value_text))
        self.send_response(status)
        for name, value in headers:
            # The CGI response may contain duplicate headers, which BaseHTTPRequestHandler
            # handles correctly. Hop-by-hop headers are not emitted by git http-backend.
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(payload)


class UpstreamServer:
    def __init__(self, project_root: Path):
        self.httpd = http.server.ThreadingHTTPServer(("0.0.0.0", 0), GitHttpBackend)
        self.httpd.project_root = str(project_root)  # type: ignore[attr-defined]
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    @property
    def port(self) -> int:
        return int(self.httpd.server_address[1])

    def close(self) -> None:
        self.httpd.shutdown()
        self.httpd.server_close()
        self.thread.join(timeout=3)


def docker_name() -> str:
    # Docker names accept only a conservative subset. PID makes concurrent invocations safe.
    return f"gitfacet-josh-oracle-{os.getpid()}-{int(time.time() * 1000) % 1000000}"


class JoshContainer:
    def __init__(self, upstream: UpstreamServer, *, timeout: float):
        self.name = docker_name()
        self.port = 0
        self.timeout = timeout
        try:
            self._start(upstream)
        except Exception:
            # A constructor failure otherwise leaves a detached Docker container because
            # the caller has not yet received a JoshContainer instance to clean up.
            self.close()
            raise

    def _start(self, upstream: UpstreamServer) -> None:
        image = JOSH_IMAGE
        # The CI host used by this repository intentionally disables the default Docker
        # bridge. Host networking keeps the upstream loopback server private while still
        # giving the single Josh container a deterministic local HTTP hop.
        josh_port = find_free_port()
        ssh_port = find_free_port()
        cmd = [
            "docker", "run", "-d", "--name", self.name,
            "--network", "host",
            "-e", f"JOSH_REMOTE=http://127.0.0.1:{upstream.port}",
            "-e", f"JOSH_HTTP_PORT={josh_port}",
            "-e", f"JOSH_SSH_PORT={ssh_port}",
            "-e", "GIT_CONFIG_COUNT=3",
            "-e", "GIT_CONFIG_KEY_0=uploadpack.allowAnySHA1InWant",
            "-e", "GIT_CONFIG_VALUE_0=false",
            "-e", "GIT_CONFIG_KEY_1=uploadpack.allowReachableSHA1InWant",
            "-e", "GIT_CONFIG_VALUE_1=false",
            "-e", "GIT_CONFIG_KEY_2=uploadpack.allowTipSHA1InWant",
            "-e", "GIT_CONFIG_VALUE_2=false",
            image,
        ]
        result = run(cmd, check=False)
        if result.returncode:
            raise RuntimeError("docker run failed: " + result.stderr.decode("utf-8", "replace"))
        try:
            self.port = josh_port
        except Exception:
            self.close()
            raise
        self._wait_ready()

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def _wait_ready(self) -> None:
        deadline = time.monotonic() + self.timeout
        last_error = ""
        while time.monotonic() < deadline:
            try:
                with socket.create_connection(("127.0.0.1", self.port), timeout=0.5):
                    return
            except OSError as exc:
                last_error = str(exc)
            except Exception as exc:
                last_error = str(exc)
            time.sleep(0.2)
        logs = run(["docker", "logs", "--tail", "40", self.name], check=False)
        raise RuntimeError(
            f"josh-proxy did not become ready: {last_error}\n"
            + logs.stdout.decode("utf-8", "replace")
            + logs.stderr.decode("utf-8", "replace")
        )

    def close(self) -> None:
        run(["docker", "rm", "-f", self.name], check=False)


def encoded_filter(filter_text: str) -> str:
    # Match the repository's phase-0 encoder. Slashes and Josh punctuation remain path-safe.
    return quote(filter_text, safe=":/,[]()_-=~")


def find_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def view_url(josh: JoshContainer, repo_name: str, ref: str, filter_text: str) -> str:
    suffix = encoded_filter(filter_text)
    if not suffix:
        # An empty filter is the ordinary unfiltered repository. Fetching the plain URL
        # also handles branch and OID selectors without relying on Josh's URL parser.
        return f"{josh.base_url}/git/{repo_name}"
    if all(c in "0123456789abcdefABCDEF" for c in ref) and len(ref) == 40:
        pin = ref
    elif ref.startswith("refs/"):
        pin = ref
    else:
        pin = f"refs/heads/{ref}"
    # Josh's pinned syntax is <repo>.git@<ref><filter>.git. The final .git belongs to
    # the view URL, while the repository name already contains its upstream .git suffix.
    return f"{josh.base_url}/git/{repo_name}@{pin}{suffix}.git"


def git_output(repo: Path, args: list[str], *, check: bool = True) -> bytes:
    return run(["git", "-C", str(repo), *args], check=check).stdout


def resolve_head(repo: Path, ref: str) -> str | None:
    candidates = [
        ref,
        f"refs/heads/{ref}" if not ref.startswith("refs/") else ref,
        f"refs/remotes/origin/{ref}" if not ref.startswith("refs/") else "",
        "HEAD",
    ]
    for candidate in candidates:
        if not candidate:
            continue
        result = run(["git", "-C", str(repo), "rev-parse", "--verify", f"{candidate}^{{commit}}"], check=False)
        if result.returncode == 0:
            return result.stdout.decode().strip()
    # A pinned OID can be fetched without a named ref and checked out as FETCH_HEAD.
    result = run(["git", "-C", str(repo), "rev-parse", "--verify", "FETCH_HEAD^{commit}"], check=False)
    return result.stdout.decode().strip() if result.returncode == 0 else None


def fetch_view(josh: JoshContainer, repo_name: str, ref: str, filter_text: str, target: Path) -> str | None:
    target.mkdir()
    run(["git", "-C", str(target), "init", "-q"])
    url = view_url(josh, repo_name, ref, filter_text)
    run(["git", "-C", str(target), "remote", "add", "origin", url])
    # Fetch all advertised refs. A view with no visible commits is represented by a normal
    # Git empty fetch failure and maps to head_commit=null, commits=[].
    fetched = run(["git", "-C", str(target), "fetch", "--no-tags", "origin"], check=False)
    if fetched.returncode:
        detail = fetched.stderr.decode("utf-8", "replace").lower()
        if any(token in detail for token in ("couldn't find remote ref", "repository not found", "empty repository", "does not appear to be a git repository", "no such ref")):
            return None
        # Josh can return code 128 for an empty filtered advertisement. Probe refs before
        # treating any other failure as fatal.
        refs = git_output(target, ["for-each-ref", "--format=%(objectname)"])
        if not refs.strip():
            return None
        raise RuntimeError(f"git fetch failed for {url}: {fetched.stderr.decode('utf-8', 'replace')}")
    head = resolve_head(target, ref)
    if head is None:
        return None
    return head


def commit_record(repo: Path, oid: str) -> dict[str, Any]:
    raw = git_output(repo, ["cat-file", "commit", oid])
    headers, _, message_bytes = raw.partition(b"\n\n")
    tree = ""
    parents: list[str] = []
    author = ""
    committer = ""
    for line in headers.splitlines():
        key, sep, value = line.partition(b" ")
        if not sep:
            continue
        text = value.decode("utf-8", "surrogateescape")
        if key == b"tree":
            tree = text
        elif key == b"parent":
            parents.append(text)
        elif key == b"author":
            author = text
        elif key == b"committer":
            committer = text
    tree_entries = git_output(repo, ["ls-tree", "-r", "-z", tree])
    files: dict[str, dict[str, str]] = {}
    for entry in tree_entries.split(b"\0"):
        if not entry:
            continue
        left, tab, path_bytes = entry.partition(b"\t")
        if not tab:
            continue
        mode, _type, blob = left.split(b" ", 2)
        path = path_bytes.decode("utf-8", "surrogateescape")
        files[path] = {"mode": mode.decode("ascii"), "blob_oid": blob.decode("ascii")}
    return {
        "commit_oid": oid,
        "tree_oid": tree,
        "parents": parents,
        "author": author,
        "committer": committer,
        "message": message_bytes.decode("utf-8", "surrogateescape"),
        "files": files,
    }


def query(josh: JoshContainer, repo_name: str, item: dict[str, Any], scratch: Path) -> dict[str, Any]:
    query_id = str(item.get("id", ""))
    ref = str(item.get("ref", ""))
    filter_text = str(item.get("filter", ""))
    if not ref:
        raise ValueError(f"query {query_id!r} has no ref")
    checkout = scratch / ("q-" + str(len(list(scratch.iterdir()))))
    head = fetch_view(josh, repo_name, ref, filter_text, checkout)
    if head is None:
        return {"id": query_id, "head_commit": None, "commits": []}
    revs = git_output(checkout, ["rev-list", "--topo-order", "--reverse", head]).decode().splitlines()
    return {
        "id": query_id,
        "head_commit": head,
        "commits": [commit_record(checkout, oid) for oid in revs],
    }


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", required=True, help="absolute path to a local bare upstream repository")
    parser.add_argument("--ref", help="single-query branch, refs/heads/name, or 40-hex commit")
    parser.add_argument("--filter", default="", help="single-query Josh filter")
    parser.add_argument("--batch", type=Path, help="JSON array of {id, ref, filter} queries")
    parser.add_argument("--timeout", type=float, default=45.0, help="Josh startup timeout in seconds")
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    repo = Path(args.repo).resolve()
    if not repo.is_absolute() or not repo.is_dir():
        raise SystemExit(f"--repo must name an existing bare repository: {repo}")
    bare_check = run(["git", "-C", str(repo), "rev-parse", "--is-bare-repository"], check=False)
    if bare_check.returncode or bare_check.stdout.strip() != b"true":
        raise SystemExit(f"--repo must name an existing bare repository: {repo}")
    if args.batch and (args.ref is not None or args.filter != ""):
        raise SystemExit("--batch cannot be combined with --ref or --filter")
    if args.batch:
        payload = json.loads(args.batch.read_text(encoding="utf-8"))
        if not isinstance(payload, list):
            raise SystemExit("batch JSON must be an array")
        queries = payload
    else:
        if args.ref is None:
            raise SystemExit("single-query mode requires --ref")
        queries = [{"id": "query", "ref": args.ref, "filter": args.filter}]
    for item in queries:
        if not isinstance(item, dict):
            raise SystemExit("each batch query must be an object")
        if "ref" not in item or "filter" not in item:
            raise SystemExit("each batch query needs ref and filter")
    scratch_path = Path(tempfile.mkdtemp(prefix="gitfacet-josh-oracle."))
    upstream: UpstreamServer | None = None
    josh: JoshContainer | None = None
    stopping = False

    def cleanup() -> None:
        nonlocal stopping
        if stopping:
            return
        stopping = True
        if josh is not None:
            josh.close()
        if upstream is not None:
            upstream.close()
        import shutil
        shutil.rmtree(scratch_path, ignore_errors=True)

    atexit.register(cleanup)

    def on_signal(signum: int, _frame: Any) -> None:
        cleanup()
        raise SystemExit(128 + signum)

    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    try:
        upstream = UpstreamServer(repo.parent)
        josh = JoshContainer(upstream, timeout=args.timeout)
        results = [query(josh, repo.name, item, scratch_path) for item in queries]
        print(json.dumps({"results": results}, ensure_ascii=False, separators=(",", ":")))
        return 0
    finally:
        cleanup()


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except KeyboardInterrupt:
        raise SystemExit(130)
