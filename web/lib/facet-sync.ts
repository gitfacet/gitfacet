import { z } from "zod";
import {
  artifactsRepoId, buildArtifactsGitRemoteUrl, createArtifactsRepo, deleteArtifactsRepo,
  listArtifactsTokens, mintArtifactsWriteToken, revokeArtifactsToken, type ArtifactsConfig,
} from "./cloudflare-artifacts.ts";
import { decryptSyncToken } from "./facet-sync-crypto.ts";
import { syncBinding, type SyncJob, type syncLease } from "./facet-sync-store.ts";
import { signedGatewayRequest } from "./gateway-purge.ts";
import { issuer } from "./issuer.ts";

const oid = z.string().regex(/^[0-9a-f]{40}$/);
const snapshot = z.object({ main_head: oid, facet_tip: oid, filter_hash: z.string().regex(/^[0-9a-f]{64}$/) });
const inspection = z.union([
  z.object({ revoked: z.literal(true) }),
  z.object({ action: z.enum(["push", "rotate", "noop"]), snapshot }),
]);

export async function callSyncGateway(job: SyncJob, operation: object, send = fetch) {
  const secret = process.env.INTERNAL_API_SECRET;
  const url = new URL(process.env.GITACL_GATEWAY_INTERNAL_URL || process.env.GITACL_GATEWAY_URL || process.env.GITACL_PUBLIC_URL || "");
  const path = "/internal/facet-push";
  const iss = issuer();
  if (!secret || secret.length < 32 || !iss || url.protocol !== "https:") throw new Error("Sync gateway unavailable");
  const signed = signedGatewayRequest(path, {
    tenant_id: job.workspace_id, repo: job.repo, service_account_name: job.service_account_name,
    machine_id: job.machine_id, issuer: iss, ...operation,
  }, secret);
  try {
    const response = await send(url.origin + path, {
      method: "POST", ...signed, redirect: "error", cache: "no-store", signal: AbortSignal.timeout(95_000),
    });
    if (!response.ok) throw new Error();
    return await response.json() as unknown;
  } catch {
    throw new Error("Sync gateway unavailable");
  }
}

type Dependencies = {
  lease: ReturnType<typeof syncLease>;
  gateway: (operation: object) => Promise<unknown>;
  fetch?: typeof fetch;
};

async function revokeAll(cfg: ArtifactsConfig, name: string) {
  // List all pages before mutating a paginated collection.
  for (const token of await listArtifactsTokens(cfg, name)) await revokeArtifactsToken(cfg, token.id, name);
}

async function verifyRemote(cfg: ArtifactsConfig, name: string, id: string, retiring = false) {
  const current = await artifactsRepoId(cfg, name);
  if (!current && retiring) return false;
  if (current !== id) throw new Error("Artifacts repository changed");
  return true;
}

async function retire(cfg: ArtifactsConfig, name: string, id: string) {
  if (await verifyRemote(cfg, name, id, true)) {
    await revokeAll(cfg, name);
    await deleteArtifactsRepo(cfg, name);
  }
}

export async function syncFacet(job: SyncJob, { lease, gateway, fetch: send = fetch }: Dependencies) {
  let failure: "unavailable" | "cleanup" = "unavailable";
  try {
    const cfg: ArtifactsConfig = {
      accountId: job.account_id, namespace: job.namespace,
      // Long token lists must not let an expired worker continue remote mutations.
      fetch: async (url: string | URL | Request, init?: RequestInit) => {
        await lease.live();
        return send(url, init);
      },
      apiToken: decryptSyncToken(job.encrypted_api_token, syncBinding(job)),
    };
    const previous = job.active_remote_repo;
    const pending = job.pending_generation && `${job.repo_prefix}-g${job.pending_generation}`;
    async function finishRetirement() {
      if (!job.retiring_remote_repo) return;
      await retire(cfg, job.retiring_remote_repo, job.retiring_remote_id!);
      await lease.clearRetiring();
    }
    const view = !job.authorized || job.delete_requested ? { revoked: true } :
      inspection.parse(await gateway({
        operation: "inspect", previous_filter_hash: job.last_filter_hash, previous_tip: job.last_facet_tip,
      }));
    failure = "cleanup";
    if ("revoked" in view) {
      if (previous) await retire(cfg, previous, job.active_remote_id!);
      if (pending) {
        await retire(cfg, pending, job.pending_remote_id!);
        await lease.clearPending();
      }
      await finishRetirement();
      await lease.finish(job.delete_requested || !job.repo_id ? "delete" : "revoked");
      return;
    }
    const { snapshot: current, action } = view;
    const rotate = previous && current.filter_hash !== job.last_filter_hash;
    // Close old credentials even if creating or exporting the replacement later fails.
    if (rotate && await verifyRemote(cfg, previous, job.active_remote_id!, true)) await revokeAll(cfg, previous);
    // A previous asynchronous deletion must never block revocation of the active view.
    await finishRetirement();
    const reusePending = pending && current.filter_hash === job.pending_filter_hash && (!previous || rotate);
    if (pending && !reusePending) {
      await retire(cfg, pending, job.pending_remote_id!);
      await lease.clearPending();
    }
    failure = "unavailable";
    let name = previous;
    let id = job.active_remote_id;
    let generation = job.generation;
    if (!name || rotate) {
      await lease.authorized();
      if (reusePending) {
        generation = job.pending_generation!;
        name = `${job.repo_prefix}-g${generation}`;
        id = job.pending_remote_id!;
        await verifyRemote(cfg, name, id);
      } else {
        generation = await lease.reserve();
        name = `${job.repo_prefix}-g${generation}`;
        id = (await createArtifactsRepo(cfg, name)).id;
        await lease.stage(generation, id, current.filter_hash);
      }
      // Creation implicitly mints a token. Never publish a graph while it is active.
      await revokeAll(cfg, name);
    } else {
      await verifyRemote(cfg, name, id!);
    }
    if (action !== "noop" || rotate || !previous || current.facet_tip !== job.last_facet_tip) {
      await lease.authorized();
      const write = await mintArtifactsWriteToken(cfg, name, 180);
      try {
        await lease.authorized();
        const result = await gateway({
          operation: "push", snapshot: current, token: write.plaintext,
          remote: buildArtifactsGitRemoteUrl(cfg.accountId, cfg.namespace, name),
        });
        if (z.object({ pushed: oid }).parse(result).pushed !== current.facet_tip) throw new Error("Unexpected facet tip");
      } finally {
        await revokeArtifactsToken(cfg, write.id, name).catch(() => undefined);
      }
    }
    await lease.authorized();
    await lease.activate(current, generation, name, id!);
    if (rotate) {
      failure = "cleanup";
      await retire(cfg, previous, job.active_remote_id!);
      await lease.clearRetiring();
    }
    await lease.finish("ready");
  } catch {
    await lease.fail(failure);
  }
}
