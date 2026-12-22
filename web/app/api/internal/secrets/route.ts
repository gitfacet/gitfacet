import { z } from "zod";
import { checkInternalSecret, checkRequestSignature, claimInternalNonce, parseSigningRequired, readLimited } from "@/lib/internal-api";
import { getPool, query } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
import { issuerUrl } from "@/lib/server/auth";
import { runnerErrorResponse, contextForSecretAs, noStore, OPAQUE } from "@/lib/server/ci-secrets";
import { secretHandlers } from "@/lib/server/ci-secret-handlers";
import { handleSecretsGet, handleSecretsPublicKey, handleSecretsPut, handleSecretsDelete } from "@/lib/ci-secrets-service";

const requestSchema = z.union([
  z.strictObject({ action: z.literal("list"), folder: z.string() }),
  z.strictObject({ action: z.literal("public_key"), folder: z.string() }),
  z.strictObject({ action: z.literal("set"), folder: z.string(), name: z.string(), key_id: z.string().min(1), encrypted_value: z.string().min(1) }),
  z.strictObject({ action: z.literal("set"), folder: z.string(), name: z.string(), value: z.string() }),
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
    "SELECT w.org_id, w.slug AS workspace_slug, r.id AS repo_id FROM workspace_repos r JOIN workspaces w ON w.id = r.workspace_id WHERE w.id = $1 AND (lower(r.github_repo) = lower($2) OR lower(r.storage_org || '/' || r.storage_repo_name) = lower($2))",
    [workspace, repo],
  );
  const { rows: [user] } = await query<{ email: string }>('SELECT email FROM "user" WHERE id = $1 AND "emailVerified"', [sub]);
  if (!repoRow || !user) return noStore(OPAQUE, 404);
  const ctx = await contextForSecretAs(repoRow.org_id, repoRow.repo_id, request.folder, { sub, emails: [user.email], iss: parsed.data.iss }).catch(runnerErrorResponse);
  if (ctx instanceof Response) return ctx;
  if (!ctx) return noStore(OPAQUE, 404);
  const deps = secretHandlers(req, repoRow.workspace_slug, ctx.repo.id, { orgId: repoRow.org_id, ctx });
  const { action, ...payload } = request;
  if (action === "public_key") return handleSecretsPublicKey(req, await deps.authorize(ctx.folder), deps);
  if (action === "list") {
    const url = new URL(req.url);
    url.searchParams.set("folder", ctx.folder);
    return handleSecretsGet(new Request(url), deps);
  }
  const mutation = new Request(req.url, {
    method: action === "set" ? "PUT" : "DELETE",
    headers: { "Content-Type": "application/json" }, body: JSON.stringify(payload),
  });
  return action === "set" ? handleSecretsPut(mutation, deps) : handleSecretsDelete(mutation, deps);
}
