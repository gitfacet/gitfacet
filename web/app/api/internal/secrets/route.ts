import { z } from "zod";
import { checkInternalSecret, checkRequestSignature, claimInternalNonce, parseSigningRequired, readLimited } from "@/lib/internal-api";
import { getPool, query } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
import { issuerUrl } from "@/lib/server/auth";
import { runnerErrorResponse, contextForSecretAs, declaredSecrets, declarationCommitAs, fail, noStore, OPAQUE, ciRunnerClient } from "@/lib/server/ci-secrets";
import { recordCiRunnerRepo } from "@/lib/server/ci-runners";
import { reconcileRepositoryCiSecrets } from "@/lib/server/ci-reconcile";
import { StaleCiPublicKeyError, validSecretName } from "@/lib/ci-secret-policy";
import { RunnerRepoNotFoundError } from "@/lib/ci-runners";

const requestSchema = z.union([
  z.strictObject({ action: z.literal("list"), folder: z.string() }),
  z.strictObject({ action: z.literal("public_key"), folder: z.string() }),
  z.strictObject({ action: z.literal("set"), folder: z.string(), name: z.string(), key_id: z.string().min(1), encrypted_value: z.string().min(1) }),
  z.strictObject({ action: z.literal("rm"), folder: z.string(), name: z.string() }),
]);
const envelopeSchema = z.strictObject({ workspace: z.string().uuid(), repo: z.string(), sub: z.string(), iss: z.string(), request: requestSchema });

export async function POST(req: Request) {
  const current = process.env.INTERNAL_API_SECRET;
  const previous = process.env.INTERNAL_API_SECRET_PREVIOUS;
  const env = { current, previous, signingRequired: parseSigningRequired(process.env.INTERNAL_API_SIGNING_REQUIRED) };
  if (!checkInternalSecret(req.headers.get("authorization"), env)) return noStore({ error: "unauthorized" }, 401);
  if ((req.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase() !== "application/json") return noStore({ error: "invalid_request" }, 400);
  const raw = await readLimited(req, 128 * 1024);
  const signed = ["x-gitfacet-timestamp", "x-gitfacet-nonce", "x-gitfacet-signature"].some((name) => req.headers.has(name));
  if (!raw || (env.signingRequired || signed) && !checkRequestSignature(req, raw, env)) return noStore({ error: "unauthorized" }, 401);
  if ((env.signingRequired || signed) && !(await claimInternalNonce(getPool(), requireEnv("BETTER_AUTH_SECRET"), req))) return noStore({ error: "unauthorized" }, 401);
  let parsed;
  try { parsed = envelopeSchema.safeParse(JSON.parse(new TextDecoder().decode(raw))); } catch { return noStore({ error: "invalid_request" }, 400); }
  if (!parsed.success || parsed.data.iss !== issuerUrl()) return noStore(OPAQUE, 404);
  const { workspace, repo, sub, request } = parsed.data;
  const { rows: [repoRow] } = await query<{ org_id: string; repo_id: string; workspace_slug: string }>(
    "SELECT w.org_id, w.slug AS workspace_slug, r.id AS repo_id FROM workspace_repos r JOIN workspaces w ON w.id = r.workspace_id WHERE w.id = $1 AND r.github_repo = $2",
    [workspace, repo],
  );
  const { rows: [user] } = await query<{ email: string }>('SELECT email FROM "user" WHERE id = $1 AND "emailVerified"', [sub]);
  if (!repoRow || !user) return noStore(OPAQUE, 404);
  const ctx = await contextForSecretAs(repoRow.org_id, repoRow.repo_id, request.folder, { sub, emails: [user.email], iss: parsed.data.iss }).catch(runnerErrorResponse);
  if (ctx instanceof Response) return ctx;
  if (!ctx) return noStore(OPAQUE, 404);
  const client = ciRunnerClient();
  if (request.action === "list") {
    const names = declaredSecrets(ctx.model, ctx.folder);
    try {
      const configured = new Set(await client.listSecrets(ctx.target));
      return noStore({ folder: ctx.folder, secrets: names.map((name) => ({ name, configured: configured.has(name) })) });
    } catch (error) {
      if (error instanceof RunnerRepoNotFoundError || (error as { status?: number }).status === 404) return noStore({ folder: ctx.folder, secrets: names.map((name) => ({ name, configured: false })) });
      return fail(503, "unavailable", "CI secret service unavailable");
    }
  }
  if (request.action === "public_key") {
    try { await client.provisionRunner(ctx.target, false, declaredSecrets(ctx.model, ctx.folder)); await recordCiRunnerRepo(ctx.repo.id, ctx.target); return noStore(await client.publicKey(ctx.target)); }
    catch { return fail(503, "unavailable", "CI secret service unavailable"); }
  }
  const names = declaredSecrets(ctx.model, ctx.folder);
  if (request.action === "set") {
    if (!validSecretName(request.name)) return fail(400, "invalid_request", "Invalid secret request");
    if (!names.includes(request.name) && names.length >= 100) return fail(422, "quota", "A folder may declare at most 100 CI secrets.");
    try {
      await client.provisionRunner(ctx.target, false, declaredSecrets(ctx.model, ctx.folder));
      await recordCiRunnerRepo(ctx.repo.id, ctx.target);
      const key = await client.publicKey(ctx.target);
      if (key.key_id !== request.key_id) return fail(409, "stale_key", "The CI public key changed. Fetch it again and retry.");
      await client.putSecret(ctx.target, request.name, request.encrypted_value, request.key_id);
      if (!names.includes(request.name)) {
        try {
          await declarationCommitAs(repoRow.org_id, ctx, [...names, request.name]);
        } catch {
          void reconcileRepositoryCiSecrets(repoRow.workspace_slug, ctx.repo.id).catch(() => undefined);
          return fail(503, "retryable", "The secret was uploaded but its declaration could not be committed. Retry the operation.");
        }
        await client.provisionRunner(ctx.target, false, [...names, request.name]);
      }
      return noStore({ ok: true });
    } catch (error) {
      if (error instanceof StaleCiPublicKeyError || (error instanceof Error && (error.name === "StaleCiPublicKeyError" || error.message.includes("stale CI public key")))) {
        return fail(409, "stale_key", "The CI public key changed. Fetch it again and retry.");
      }
      return fail(503, "unavailable", "CI secret service unavailable");
    }
  }
  if (!names.includes(request.name)) return noStore(OPAQUE, 404);
  try {
    await client.deleteSecret(ctx.target, request.name);
    const next = names.filter((name) => name !== request.name);
    await declarationCommitAs(repoRow.org_id, ctx, next);
    try { await client.provisionRunner(ctx.target, false, next); }
    catch { return fail(503, "unavailable", "CI runner synchronization failed"); }
    return noStore({ ok: true });
  } catch { return fail(503, "retryable", "The declaration could not be committed. Retry the operation."); }
}
