import { promisify } from "node:util";
import { execFile } from "node:child_process";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import type { RepoRecord } from "./store.ts";
import { repoCloneUrl } from "./commands.ts";
import {
  classifyGatewayOutput,
  ensureGatewayParent,
  GatewayWriteError,
  gitEnvironment,
} from "./server/repo-write-git.ts";

const execFileAsync = promisify(execFile);

function basicHeader(token: string): string {
  return `Authorization: Basic ${Buffer.from(`gitfacet-web:${token}`, "utf8").toString("base64")}`;
}

type RunGit = (
  args: string[],
  cwd?: string,
  auth?: string,
) => Promise<{ stdout: string; stderr: string }>;
/** With `blob`, the change only applies to that exact version of an existing regular file. */
type GatewayChange = { path: string; text: string | null; blob?: string };

/**
 * Stages new contents for a file that must still be `blob` in the clone. It goes straight to the index:
 * a symbolic link is never followed, and `.gitattributes` can't change the bytes that were reviewed.
 */
async function stageExact(run: RunGit, dir: string, change: { path: string; text: string; blob: string }): Promise<void> {
  const { stdout } = await run(["ls-tree", "-z", "HEAD", "--", change.path], dir);
  const [mode, , sha] = stdout.split("\t")[0].split(" ");
  if (sha !== change.blob) throw new GatewayWriteError(409, "The file changed while this write was being prepared.");
  if (mode !== "100644" && mode !== "100755") throw new GatewayWriteError(403, "Only a regular file can be written.");
  const tmp = join(dir, ".git", "gitfacet-web-content");
  await writeFile(tmp, change.text, "utf8");
  const blob = (await run(["hash-object", "-w", "--no-filters", tmp], dir)).stdout.trim();
  await run(["update-index", "--cacheinfo", `${mode},${blob},${change.path}`], dir);
}


async function runGit(
  args: string[],
  cwd?: string,
  auth?: string,
): Promise<{ stdout: string; stderr: string }> {
  try {
    return await execFileAsync("git", args, {
      cwd,
      env: gitEnvironment(auth),
      maxBuffer: 8 * 1024 * 1024,
    });
  } catch (error) {
    const cause = error as { stdout?: string; stderr?: string; message?: string };
    const output = `${cause.stderr ?? ""}\n${cause.stdout ?? ""}\n${cause.message ?? ""}`;
    const classified = classifyGatewayOutput(output);
    throw new GatewayWriteError(classified.status, classified.message);
  }
}

export async function gatewayCommit(
  input: {
    gateway: string;
    workspaceSlug: string;
    repo: RepoRecord;
    branch: string;
    parent: string;
    token: string;
    changes: GatewayChange[];
    message: string;
    author?: { name: string; email: string };
    upstreamHead: () => Promise<string>;
  },
  deps: { runGit?: RunGit } = {},
): Promise<{ sha: string }> {
  const dir = await mkdtemp(join(tmpdir(), "gitfacet-web-write-"));
  const auth = basicHeader(input.token);
  const url = repoCloneUrl(input.gateway, input.workspaceSlug, input.repo);
  const run = deps.runGit ?? runGit;
  try {
    ensureGatewayParent(input.parent, await input.upstreamHead());
    await run(
      ["clone", "--branch", input.branch, "--single-branch", "--no-tags", url, dir],
      undefined,
      auth,
    );
    for (const change of input.changes) {
      if (change.blob !== undefined) continue;
      const path = join(dir, ...change.path.split("/"));
      if (change.text === null) {
        await rm(path, { force: true });
      } else {
        await mkdir(dirname(path), { recursive: true });
        await writeFile(path, change.text, "utf8");
      }
    }
    await run(["config", "user.name", input.author?.name || "GitFacet"], dir);
    await run(
      ["config", "user.email", input.author?.email || "gitfacet-web@localhost"],
      dir,
    );
    if (input.changes.some((c) => c.blob === undefined)) await run(["add", "-A", "--", "."], dir);
    for (const { path, text, blob } of input.changes) if (blob !== undefined && text !== null) await stageExact(run, dir, { path, text, blob });
    await run(["commit", "--no-verify", "-m", input.message], dir);
    ensureGatewayParent(input.parent, await input.upstreamHead());
    await run(["push", "origin", `HEAD:refs/heads/${input.branch}`], dir, auth);
    const sha = await input.upstreamHead();
    if (!/^[0-9a-f]{40}$/.test(sha)) {
      throw new GatewayWriteError(503, "The upstream did not return the updated branch head.");
    }
    return { sha };
  } finally {
    await rm(dir, { recursive: true, force: true }).catch(() => undefined);
  }
}
