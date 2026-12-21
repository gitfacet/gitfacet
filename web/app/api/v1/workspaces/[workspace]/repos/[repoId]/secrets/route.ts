import { z } from "zod";
import { contextForSecret, declaredSecrets, declarationCommit, fail, noStore, OPAQUE, ciRunnerClient, visibleSecretFolders } from "@/lib/server/ci-secrets";
import { checkOrigin } from "@/lib/org";
import { recordCiRunnerRepo } from "@/lib/server/ci-runners";
import { validSecretName } from "@/lib/ci-secret-policy";
import { RunnerRepoNotFoundError } from "@/lib/ci-runners";

export const dynamic = "force-dynamic";
type Ctx = { params: Promise<{ workspace: string; repoId: string }> };
const folderSchema = z.string().min(1).max(1024).refine((v) => !v.split("/").some((p) => !p || p === "." || p === ".."));

export async function GET(req: Request, ctx: Ctx) {
  const { repoId } = await ctx.params;
  const folder = new URL(req.url).searchParams.get("folder");
  if (folder === null) {
    const folders = await visibleSecretFolders(repoId);
    return folders ? noStore({ folders }) : noStore(OPAQUE, 404);
  }
  const parsed = folderSchema.safeParse(folder);
  if (!parsed.success) return noStore(OPAQUE, 404);
  const c = await contextForSecret(req, repoId, parsed.data);
  if (!c) return noStore(OPAQUE, 404);
  const names = declaredSecrets(c.model, c.folder);
  try {
    const configured = new Set(await ciRunnerClient().listSecrets(c.target));
    return noStore({ folder: c.folder, secrets: names.map((name) => ({ name, configured: configured.has(name) })) });
  } catch (error) {
    if (error instanceof RunnerRepoNotFoundError || (error as { status?: number }).status === 404) return noStore({ folder: c.folder, secrets: names.map((name) => ({ name, configured: false })) });
    return fail(503, "unavailable", "CI secret service unavailable");
  }
}

const putSchema = z.strictObject({ folder: folderSchema, name: z.string(), key_id: z.string().min(1), encrypted_value: z.string().min(1) });
export async function PUT(req: Request, ctx: Ctx) {
  if (req.headers.has("origin") && !checkOrigin(req.headers.get("origin"), process.env.APP_URL)) return fail(403, "bad_origin", "Request refused (unexpected origin).");
  if ((req.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase() !== "application/json") return fail(400, "invalid_request", "Invalid secret request");
  const { repoId } = await ctx.params;
  const body = await req.json().catch(() => null);
  const parsed = putSchema.safeParse(body);
  if (!parsed.success || !validSecretName(parsed.data?.name)) return fail(400, "invalid_request", "Invalid secret request");
  const c = await contextForSecret(req, repoId, parsed.data.folder);
  if (!c) return noStore(OPAQUE, 404);
  const names = declaredSecrets(c.model, c.folder);
  if (!names.includes(parsed.data.name) && names.length >= 100) return fail(422, "quota", "A folder may declare at most 100 CI secrets.");
  try {
    const client = ciRunnerClient();
    await client.provisionRunner(c.target);
    await recordCiRunnerRepo(c.repo.id, c.target);
    const key = await client.publicKey(c.target);
    if (key.key_id !== parsed.data.key_id) return fail(409, "stale_key", "The CI public key changed. Fetch it again and retry.");
    await client.putSecret(c.target, parsed.data.name, parsed.data.encrypted_value, parsed.data.key_id);
    if (!names.includes(parsed.data.name)) await declarationCommit(repoId, c, [...names, parsed.data.name]);
    return noStore({ ok: true });
  } catch (error) {
    if (error instanceof Error && /stale CI public key/.test(error.message)) return fail(409, "stale_key", "The CI public key changed. Fetch it again and retry.");
    return fail(503, "retryable", "The secret was uploaded but its declaration could not be committed. Retry the operation.");
  }
}

const deleteSchema = z.strictObject({ folder: folderSchema, name: z.string() });
export async function DELETE(req: Request, ctx: Ctx) {
  if (req.headers.has("origin") && !checkOrigin(req.headers.get("origin"), process.env.APP_URL)) return fail(403, "bad_origin", "Request refused (unexpected origin).");
  if ((req.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase() !== "application/json") return fail(400, "invalid_request", "Invalid secret request");
  const { repoId } = await ctx.params;
  const parsed = deleteSchema.safeParse(await req.json().catch(() => null));
  if (!parsed.success) return fail(400, "invalid_request", "Invalid secret request");
  const c = await contextForSecret(req, repoId, parsed.data.folder);
  if (!c) return noStore(OPAQUE, 404);
  const names = declaredSecrets(c.model, c.folder);
  if (!names.includes(parsed.data.name)) return noStore(OPAQUE, 404);
  try {
    await ciRunnerClient().deleteSecret(c.target, parsed.data.name);
    await declarationCommit(repoId, c, names.filter((name) => name !== parsed.data.name));
    return noStore({ ok: true });
  } catch { return fail(503, "retryable", "The declaration could not be committed. Retry the operation."); }
}
