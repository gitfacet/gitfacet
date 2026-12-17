import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { INSTALL_SCRIPT } from "./install-script.ts";

function hostTarget(): string {
  if (process.platform === "darwin" && process.arch === "arm64") return "aarch64-apple-darwin";
  if (process.platform === "darwin" && process.arch === "x64") return "x86_64-apple-darwin";
  if (process.platform === "linux" && process.arch === "x64") return "x86_64-unknown-linux-musl";
  if (process.platform === "linux" && process.arch === "arm64") return "aarch64-unknown-linux-musl";
  throw new Error(`Unsupported test host: ${process.platform}/${process.arch}`);
}

function createReleaseArchive(
  dir: string,
  archiveName: string,
  version: string,
  scriptBody = `#!/bin/sh\necho "gfct ${version}"\n`,
): { archive: Buffer; sha256: string } {
  const stage = join(dir, "stage");
  const binPath = join(stage, "gfct");
  mkdirSync(stage, { recursive: true });
  writeFileSync(binPath, scriptBody, "utf8");
  chmodSync(binPath, 0o755);
  const tarPath = join(dir, archiveName);
  const tarRes = spawnSync("tar", ["-C", stage, "-czf", tarPath, "gfct"], { encoding: "utf8" });
  assert.equal(tarRes.status, 0, tarRes.stderr);
  const archive = readFileSync(tarPath);
  const sha256 = createHash("sha256").update(archive).digest("hex");
  return { archive, sha256 };
}

function runShell(script: string, env: NodeJS.ProcessEnv): Promise<{ status: number | null; stdout: string; stderr: string }> {
  return new Promise((resolve, reject) => {
    const child = spawn("sh", [], { env, stdio: ["pipe", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk: string) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk: string) => {
      stderr += chunk;
    });
    child.on("error", reject);
    child.on("close", (status) => resolve({ status, stdout, stderr }));
    child.stdin.end(script);
  });
}

test("install.sh has valid POSIX shell syntax", () => {
  const res = spawnSync("sh", ["-n"], { input: INSTALL_SCRIPT, encoding: "utf8" });
  assert.equal(res.status, 0, res.stderr);
});

test("install.sh installs from latest redirect, supports explicit version, and rejects checksum mismatch", async (t) => {
  const work = mkdtempSync(join(tmpdir(), "gfct-install-test-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));

  const target = hostTarget();
  const archiveName = `gfct-v0.1.0-${target}.tar.gz`;
  let { archive, sha256 } = createReleaseArchive(work, archiveName, "0.1.0");
  let checksumBody = `${sha256}  ${archiveName}\n`;
  let latestHits = 0;

  const server = createServer((req, res) => {
    if (req.url === "/releases/latest") {
      latestHits += 1;
      res.writeHead(302, { Location: "/releases/tag/v0.1.0" });
      res.end();
      return;
    }
    if (req.url === "/releases/tag/v0.1.0") {
      res.writeHead(200, { "Content-Type": "text/plain" });
      res.end("v0.1.0");
      return;
    }
    if (req.url === `/releases/download/v0.1.0/${archiveName}`) {
      res.writeHead(200, { "Content-Type": "application/gzip" });
      res.end(archive);
      return;
    }
    if (req.url === "/releases/download/v0.1.0/SHA256SUMS") {
      res.writeHead(200, { "Content-Type": "text/plain" });
      res.end(checksumBody);
      return;
    }
    res.writeHead(404);
    res.end("not found");
  });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });

  const addr = server.address();
  assert.ok(addr && typeof addr === "object");
  const releaseBase = `http://127.0.0.1:${addr.port}/releases`;

  // 1. Happy path resolving /latest redirect.
  const installDir1 = join(work, "bin-latest");
  const run1 = await runShell(INSTALL_SCRIPT, {
    ...process.env,
    GFCT_RELEASE_BASE: releaseBase,
    GFCT_INSTALL_DIR: installDir1,
  });
  assert.equal(run1.status, 0, run1.stderr);
  assert.equal(latestHits, 1);
  assert.ok(run1.stdout.includes(`export PATH="${installDir1}:$PATH"`), run1.stdout);
  assert.equal(run1.stdout.includes(`\\$PATH`), false, run1.stdout);
  const installed1 = join(installDir1, "gfct");
  assert.ok(existsSync(installed1));
  const ver1 = spawnSync(installed1, ["--version"], { encoding: "utf8" });
  assert.equal(ver1.status, 0);
  assert.equal(ver1.stdout.trim(), "gfct 0.1.0");

  // 2. Explicit GFCT_VERSION=0.1.0 skips /latest.
  const installDir2 = join(work, "bin-pinned");
  const run2 = await runShell(INSTALL_SCRIPT, {
    ...process.env,
    GFCT_RELEASE_BASE: releaseBase,
    GFCT_INSTALL_DIR: installDir2,
    GFCT_VERSION: "0.1.0",
  });
  assert.equal(run2.status, 0, run2.stderr);
  assert.equal(latestHits, 1);
  assert.ok(existsSync(join(installDir2, "gfct")));

  // 3. Tampered SHA256SUMS fails closed and writes no binary.
  checksumBody = `${"0".repeat(64)}  ${archiveName}\n`;
  const installDir3 = join(work, "bin-bad");
  const run3 = await runShell(INSTALL_SCRIPT, {
    ...process.env,
    GFCT_RELEASE_BASE: releaseBase,
    GFCT_INSTALL_DIR: installDir3,
    GFCT_VERSION: "0.1.0",
  });
  assert.notEqual(run3.status, 0);
  assert.match(run3.stderr, /checksum mismatch/);
  assert.equal(existsSync(join(installDir3, "gfct")), false);

  // 4. Unrunnable extracted binary fails closed and leaves no binary or staging file behind.
  ({ archive, sha256 } = createReleaseArchive(
    join(work, "bad-archive"),
    archiveName,
    "0.1.0",
    '#!/bin/sh\necho "exec format error" >&2\nexit 126\n',
  ));
  checksumBody = `${sha256}  ${archiveName}\n`;
  const installDir4 = join(work, "bin-unrunnable");
  const run4 = await runShell(INSTALL_SCRIPT, {
    ...process.env,
    GFCT_RELEASE_BASE: releaseBase,
    GFCT_INSTALL_DIR: installDir4,
    GFCT_VERSION: "0.1.0",
  });
  assert.notEqual(run4.status, 0);
  assert.match(run4.stderr, /could not run/);
  assert.equal(existsSync(join(installDir4, "gfct")), false);
  assert.deepEqual(readdirSync(installDir4), []);
});
