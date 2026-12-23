import "server-only";
import { createHash, createHmac, randomBytes } from "node:crypto";
import { z } from "zod";
import { comparePulls, fetchFacetBranches } from "@/lib/gateway-facet";
import { PullError, pullStore } from "@/lib/pull-store";
import { isPullWrite, pullService, recordCheck, type PullCollaboration } from "@/lib/pulls";
import { pullRoute } from "@/lib/pull-routes";
import { deleteBranch } from "@/lib/branch-delete";
import { repoCloneUrl } from "@/lib/commands";
import { checkInternalSecret, checkRequestSignature, claimInternalNonce, readLimited } from "@/lib/internal-api";
import { repoPublicId } from "@/lib/workspace-paths";
import { issuerUrl, appUrl } from "./auth";
import { pgPool, query } from "./db";
import { gatewayUrl, requireEnv } from "./env";
import { rateLimits } from "./rate-limit";
import { store } from "./store";
import { workspaceMembership } from "./workspace";
import { currentIdentity, mintIdentityToken } from "./session";
import { checkOrigin } from "@/lib/org";
import { directoryName } from "@/lib/acl";
import { readableRepo } from "./repo-write";
import { loadMergeProtection } from "./pull-protection-settings";

const headers = { "Cache-Control": "private, no-store", Vary: "Cookie, Authorization" };
export async function pullResponse(run: () => Promise<unknown>) {
  try {
    return Response.json(await run(), { headers });
  } catch (error) {
    const failure = error instanceof PullError ? error : new PullError(503, "unavailable");
    const retry = failure.status === 429 && failure.retryAfter;
    return Response.json(
      { error: failure.message },
      {
        status: failure.status,
        headers: retry ? { ...headers, "Retry-After": String(retry) } : headers,
      },
    );
  }
}

async function resolveActor(slug: string, sub: string) {
  const workspace = await workspaceMembership(sub, slug);
  if (!workspace) throw new PullError();
  const { rows } = await query<{ email: string }>(`SELECT email FROM "user" WHERE id=$1 AND "emailVerified"`, [sub]);
  if (!rows.length) throw new PullError();
  return { workspace, actor: { iss: issuerUrl(), sub, emails: rows.map((r) => r.email) } };
}

export async function pullsFor(slug: string, repoKey: string, sub: string, byName = false) {
  const { actor, workspace } = await resolveActor(slug, sub);
  const repos = (await store.listWorkspaceRepos(workspace.id)).filter(
    (r) =>
      r.enabled &&
      (!r.provisioningState || r.provisioningState === "ready") &&
      (byName ? repoPublicId(workspace.slug, r) === repoKey : r.id === repoKey),
  );
  if (repos.length !== 1) throw new PullError();
  const repo = repos[0];
  const path =
    repo.storageProvider === "managed_github"
      ? `${workspace.slug}/${repo.repoSlug}`
      : `${workspace.slug}/gh/${repo.githubRepo}`;
  const dispatchCi = async (input: { prNumber: number; headSha: string; triggerIdentity: string; explicitApproval: boolean; changedPaths: string[]; sourceBranch: string; unmergedCommits: string[]; unmergedCommitsTruncated?: boolean }) => {
    const secret = process.env.INTERNAL_API_SECRET;
    if (!secret || secret.length < 32) return;
    const upstreamRepo = repo.storageProvider === "managed_github" ? `${repo.storageOrg}/${repo.storageRepoName}` : repo.githubRepo;
    const readable = await readableRepo(workspace.orgId, repo.id).catch(() => null);
    const head = readable && !(readable instanceof Response) ? await readable.deps.loadHead().catch(() => null) : null;
    const triggerIdentity = head ? directoryName(head.model.org, actor.sub, actor.emails, actor.iss) : null;
    if (!triggerIdentity) return;
    const url = new URL("/api/internal/ci/dispatch", appUrl());
    const body = new TextEncoder().encode(JSON.stringify({ workspace: workspace.id, repo: upstreamRepo, sub: actor.sub, iss: actor.iss, request: { trigger_event: "pull_request", repo_id: repo.id, ref: input.sourceBranch, head_sha: input.headSha, trigger_identity: triggerIdentity, changed_paths: input.changedPaths, unmerged_commits: input.unmergedCommits, unmerged_commits_truncated: Boolean(input.unmergedCommitsTruncated), permissions_changed: false, pr_number: input.prNumber, explicitApproval: input.explicitApproval, ...(input.explicitApproval ? { explicit_head_sha: input.headSha } : {}) } }));
    const timestamp = String(Math.floor(Date.now() / 1000));
    const nonce = randomBytes(16).toString("base64url");
    const canonical = `POST\n${url.pathname}\n${timestamp}\n${nonce}\n${createHash("sha256").update(body).digest("hex")}`;
    const signature = `sha256=${createHmac("sha256", secret).update(canonical).digest("hex")}`;
    await fetch(url, { method: "POST", headers: { Authorization: `Bearer ${secret}`, "Content-Type": "application/json", "X-GitFacet-Timestamp": timestamp, "X-GitFacet-Nonce": nonce, "X-GitFacet-Signature": signature }, body }).catch(() => undefined);
  };
  const collaboration: PullCollaboration = {
    // Members only: resolveActor checks the live membership and the verified email.
    async reviewer(identity) {
      const { rows } = await query<{ id: string }>(
        `SELECT id FROM "user" WHERE "emailVerified" AND (id=$1 OR lower(email)=lower($1)) ORDER BY (id=$1) DESC LIMIT 1`,
        [identity],
      );
      if (!rows.length) return null;
      try {
        const { actor: person } = await resolveActor(slug, rows[0].id);
        return { sub: person.sub, compare: (items) => comparePulls(path, person, items) };
      } catch (error) {
        if (error instanceof PullError) return null;
        throw error;
      }
    },
    branches: {
      async tip(branch) {
        const visible = await fetchFacetBranches({ repoPath: path, caller: actor });
        return visible.branches.find((b) => b.name === branch)?.facet_commit ?? null;
      },
      remove: async (branch, tip) =>
        deleteBranch({
          cloneUrl: repoCloneUrl(gatewayUrl(), workspace.slug, repo),
          token: await mintIdentityToken(actor),
          branch,
          tip,
        }),
    },
  };
  const run = pullService(
    pullStore(pgPool, workspace.id, repo.id),
    actor,
    repo.defaultBranch,
    (items) => comparePulls(path, actor, items),
    dispatchCi,
    async () => loadMergeProtection(pgPool, workspace.id, repo.id),
    collaboration,
  );
  return async (number: number | undefined, command: unknown) => {
    const action = command && typeof command === "object" && "action" in command && command.action;
    const isWrite = isPullWrite(action);
    const key = isWrite ? `${workspace.id}:${repo.id}:${actor.sub}` : `${workspace.id}:${actor.sub}`;
    const decision = await rateLimits().take(isWrite ? "pulls.write" : "pulls.read", key);
    if (!decision.allowed) throw new PullError(429, "slow_down", decision.retryAfter);
    return run(number, command);
  };
}

async function readJson(req: Request, internal?: { current?: string; previous?: string }) {
  if (internal && !checkInternalSecret(req.headers.get("authorization"), internal))
    throw new PullError(401, "unauthorized");
  const raw = await readLimited(req, internal ? 1024 * 1024 : 128 * 1024);
  if (!raw) throw new PullError(413, "too_large");
  if (internal) {
    if (!checkRequestSignature(req, raw, internal)) throw new PullError(401, "unauthorized");
    if (!(await claimInternalNonce(pgPool, requireEnv("BETTER_AUTH_SECRET"), req)))
      throw new PullError(401, "unauthorized");
  }
  try {
    return JSON.parse(new TextDecoder().decode(raw));
  } catch {
    throw new PullError(400, "invalid_request");
  }
}

export async function pullHttp(req: Request, slug: string, repoId: string, parts: string[] = []) {
  const identity = await currentIdentity();
  if (!identity) throw new PullError(401, "unauthorized");
  const route = pullRoute(req.method, parts);
  if (req.method !== "GET") {
    if (!checkOrigin(req.headers.get("origin"), appUrl())) throw new PullError(403, "forbidden");
    if (route.body && req.headers.get("content-type")?.split(";")[0] !== "application/json") throw new PullError(403, "forbidden");
  }
  const search = Object.fromEntries(new URL(req.url).searchParams);
  const input = route.body ? await readJson(req) : search;
  if (!input || typeof input !== "object" || Array.isArray(input) || "action" in input)
    throw new PullError(400, "invalid_request");
  // The path names its target once. A body or query repeating it is ambiguous.
  if (Object.keys(route.fields).some((key) => key in input)) throw new PullError(400, "invalid_request");
  return (await pullsFor(slug, repoId, identity.sub))(route.number, { ...input, ...route.fields, action: route.action });
}

export async function forwardedPull(req: Request) {
  const data = await readJson(req, {
    current: process.env.INTERNAL_API_SECRET,
    previous: process.env.INTERNAL_API_SECRET_PREVIOUS,
  });
  const parsed = z
    .strictObject({
      workspace: z.uuid(),
      repo: z.string(),
      sub: z.string(),
      iss: z.string(),
      request: z.strictObject({
        number: z.number().int().positive().optional(),
        command: z.record(z.string(), z.unknown()),
      }),
    })
    .safeParse(data);
  if (!parsed.success || parsed.data.iss !== issuerUrl()) throw new PullError();
  const { workspace, repo, sub, request } = parsed.data;
  const {
    rows: [row],
  } = await query(
    `SELECT w.slug,r.id FROM workspace_repos r JOIN workspaces w ON w.id=r.workspace_id WHERE w.id=$1 AND r.github_repo=$2`,
    [workspace, repo],
  );
  if (!row) throw new PullError();
  return (await pullsFor(row.slug, row.id, sub))(request.number, request.command);
}

export async function producerCheck(req: Request, repoId: string) {
  if (!z.uuid().safeParse(repoId).success) throw new PullError();
  // Distinct per-repository producer key. The gateway secret cannot submit results.
  const key = process.env["GITFACET_CHECK_KEY_" + repoId.replaceAll("-", "").toUpperCase()];
  if (!key) throw new PullError();
  const data = await readJson(req, { current: key });
  const decision = await rateLimits().take("pulls.check", repoId);
  if (!decision.allowed) throw new PullError(429, "slow_down", decision.retryAfter);
  const parsed = z.strictObject({ number: z.number().int().positive(), run: z.unknown() }).safeParse(data);
  if (!parsed.success) throw new PullError(400, "invalid_request");
  const repo = await store.getRepo(repoId);
  if (!repo?.enabled || (repo.provisioningState && repo.provisioningState !== "ready")) throw new PullError();
  const {
    rows: [ws],
  } = await query("SELECT slug FROM workspaces WHERE id=$1", [repo.workspaceId]);
  if (!ws) throw new PullError();
  const path =
    repo.storageProvider === "managed_github" ? `${ws.slug}/${repo.repoSlug}` : `${ws.slug}/gh/${repo.githubRepo}`;
  return recordCheck(
    pullStore(pgPool, repo.workspaceId, repo.id),
    parsed.data.number,
    "ci",
    parsed.data.run,
    async (p) => {
      if (p.issuer !== issuerUrl()) throw new PullError();
      const { actor } = await resolveActor(ws.slug, p.opener);
      return (items) => comparePulls(path, actor, items);
    },
  );
}
