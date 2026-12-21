import { z } from "zod";
import { checkInternalSecret, checkRequestSignature, claimInternalNonce, parseSigningRequired, readLimited } from "@/lib/internal-api";
import { getPool, query } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
import { issuerUrl } from "@/lib/server/auth";

const requestSchema = z.strictObject({
  repo_id: z.string().optional(),
  commits: z.array(z.string().regex(/^[0-9a-f]{40}$/)).max(512).optional(),
  pusher_identity: z.string().min(1).max(255).optional(),
  pusher_sub: z.string().max(255).nullable().optional(),
  pusher_iss: z.string().max(255).nullable().optional(),
  action: z.enum(["record", "rollback"]).optional(),
});
const envelopeSchema = z.strictObject({ workspace: z.string().uuid(), repo: z.string().min(1).max(255), sub: z.string().min(1), iss: z.string(), request: requestSchema });

export async function POST(req: Request) {
  const env = { current: process.env.INTERNAL_API_SECRET, previous: process.env.INTERNAL_API_SECRET_PREVIOUS, signingRequired: parseSigningRequired(process.env.INTERNAL_API_SIGNING_REQUIRED) };
  if (!checkInternalSecret(req.headers.get("authorization"), env)) return Response.json({ error: "unauthorized" }, { status: 401 });
  if ((req.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase() !== "application/json") return Response.json({ error: "invalid_request" }, { status: 400 });
  const raw = await readLimited(req, 256 * 1024);
  const signed = ["x-gitfacet-timestamp", "x-gitfacet-nonce", "x-gitfacet-signature"].some((name) => req.headers.has(name));
  if (!raw || (env.signingRequired || signed) && !checkRequestSignature(req, raw, env)) return Response.json({ error: "unauthorized" }, { status: 401 });
  if ((env.signingRequired || signed) && !(await claimInternalNonce(getPool(), requireEnv("BETTER_AUTH_SECRET"), req))) return Response.json({ error: "unauthorized" }, { status: 401 });
  let envelope: z.infer<typeof envelopeSchema>;
  try { const parsed = envelopeSchema.safeParse(JSON.parse(new TextDecoder().decode(raw))); if (!parsed.success || parsed.data.iss !== issuerUrl()) return Response.json({ error: "not_found" }, { status: 404 }); envelope = parsed.data; } catch { return Response.json({ error: "invalid_request" }, { status: 400 }); }
  const { rows: [repo] } = await query<{ id: string }>(
    `SELECT r.id FROM workspace_repos r WHERE r.workspace_id = $1 AND (lower(r.github_repo) = lower($2) OR lower(coalesce(r.storage_org, '') || '/' || coalesce(r.storage_repo_name, '')) = lower($2))`,
    [envelope.workspace, envelope.repo],
  );
  const request = envelope.request;
  if (!repo || !request.commits || !request.pusher_identity) return Response.json({ error: "not_found" }, { status: 404 });
  if ((request.action ?? "record") === "rollback") {
    await query("DELETE FROM ci_branch_pushers WHERE repo_id = $1 AND commit_sha = ANY($2::text[]) AND pusher_identity = $3", [repo.id, request.commits, request.pusher_identity]);
    return Response.json({ ok: true, rolled_back: request.commits.length });
  }
  const inserted: string[] = [];
  for (const sha of request.commits) {
    const result = await query<{ commit_sha: string }>(
      "INSERT INTO ci_branch_pushers(repo_id,commit_sha,pusher_identity,pusher_sub,pusher_iss) VALUES($1,$2,$3,$4,$5) ON CONFLICT (repo_id,commit_sha) DO NOTHING RETURNING commit_sha",
      [repo.id, sha, request.pusher_identity, request.pusher_sub ?? envelope.sub, request.pusher_iss ?? envelope.iss],
    );
    if (result.rows[0]) inserted.push(result.rows[0].commit_sha);
  }
  return Response.json({ ok: true, inserted });
}
