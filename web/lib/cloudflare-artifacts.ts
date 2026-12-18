// The API credential never goes to the gateway. The repository token never enters a URL.
import { z } from "zod";

export const accountId = z.string().regex(/^[0-9a-f]{32}$/);
export const artifactName = z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/);
const tokenId = z.string().regex(/^[a-zA-Z0-9_-]+$/);
const repo = z.object({ id: z.string().min(1), name: artifactName });
const envelope = z.object({
  success: z.literal(true), result: z.unknown(),
  result_info: z.object({ total_pages: z.number().int().nonnegative() }).optional(),
});
export type ArtifactsConfig = { accountId: string; namespace: string; apiToken: string; fetch?: typeof fetch };

function valid<T>(schema: z.ZodType<T>, value: unknown): T {
  const parsed = schema.safeParse(value);
  if (!parsed.success) throw new Error("Invalid Artifacts data");
  return parsed.data;
}

export function buildArtifactsGitRemoteUrl(account: string, namespace: string, name: string) {
  return `https://${valid(accountId, account)}.artifacts.cloudflare.net/git/${valid(artifactName, namespace)}/${valid(artifactName, name)}.git`;
}

async function request(cfg: ArtifactsConfig, path: string, method = "GET", body?: object, allowMissing = false) {
  const base = `https://api.cloudflare.com/client/v4/accounts/${valid(accountId, cfg.accountId)}/artifacts/namespaces/${valid(artifactName, cfg.namespace)}`;
  try {
    const response = await (cfg.fetch ?? fetch)(base + path, {
      method, redirect: "error", cache: "no-store", signal: AbortSignal.timeout(8_000),
      headers: { Authorization: `Bearer ${cfg.apiToken}`, "Content-Type": "application/json" },
      body: body && JSON.stringify(body),
    });
    if (response.status === 404 && allowMissing) return null;
    if (!response.ok) throw new Error();
    if (method === "DELETE" && [202, 204].includes(response.status)) return null;
    return valid(envelope, await response.json());
  } catch {
    // Network exceptions and provider error bodies can echo request headers or plaintext.
    throw new Error("Artifacts request failed");
  }
}

export async function createArtifactsRepo(cfg: ArtifactsConfig, repoName: string) {
  const name = valid(artifactName, repoName);
  const response = await request(cfg, "/repos", "POST", { name, default_branch: "main" });
  const result = valid(repo, response?.result); // Discard the implicit creation token.
  if (result.name !== name) throw new Error("Unexpected Artifacts repository");
  return result;
}

export async function artifactsRepoId(cfg: ArtifactsConfig, name: string) {
  const response = await request(cfg, `/repos/${valid(artifactName, name)}`, "GET", undefined, true);
  if (!response) return null;
  const result = valid(repo, response.result);
  if (result.name !== name) throw new Error("Unexpected Artifacts repository");
  return result.id;
}

export async function mintArtifactsWriteToken(cfg: ArtifactsConfig, repoName: string, ttlSeconds: number) {
  const ttl = Math.max(60, Math.min(3600, Math.floor(ttlSeconds)));
  if (!Number.isFinite(ttl)) throw new Error("Invalid token lifetime");
  const response = await request(cfg, "/tokens", "POST", { repo: valid(artifactName, repoName), scope: "write", ttl });
  return valid(z.object({ id: tokenId, plaintext: z.string().regex(/^[!-~]+$/), scope: z.literal("write") }), response?.result);
}

export async function listArtifactsTokens(cfg: ArtifactsConfig, repoName: string) {
  const tokens: { id: string }[] = [];
  for (let page = 1; ; page++) {
    const response = await request(cfg, `/repos/${valid(artifactName, repoName)}/tokens?state=active&per_page=100&page=${page}`);
    const batch = valid(z.array(z.object({ id: tokenId })), response?.result);
    tokens.push(...batch);
    if (response?.result_info ? page >= response.result_info.total_pages : batch.length < 100) return tokens;
  }
}

export async function revokeArtifactsToken(cfg: ArtifactsConfig, id: string, repoName: string) {
  await request(cfg, `/tokens/${valid(tokenId, id)}?repo=${valid(artifactName, repoName)}`, "DELETE", undefined, true);
}

export async function deleteArtifactsRepo(cfg: ArtifactsConfig, repoName: string) {
  await request(cfg, `/repos/${valid(artifactName, repoName)}`, "DELETE", undefined, true);
}
