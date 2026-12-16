// POST /api/github/webhook (§4.3.7, SEC-09 §7.3).
// Order: bounded raw body -> constant-time HMAC-SHA256 signature -> anti-replay -> handling.
import { createHmac, timingSafeEqual } from "node:crypto";
import type { Store } from "./store.ts";

export const MAX_WEBHOOK_BYTES = 1024 * 1024;

export function verifySignature(raw: Uint8Array, header: string | null, secret: string): boolean {
  if (!header || !/^sha256=[0-9a-f]{64}$/.test(header)) return false;
  const want = createHmac("sha256", secret).update(raw).digest();
  const got = Buffer.from(header.slice(7), "hex");
  return got.length === want.length && timingSafeEqual(got, want);
}

export type WebhookDeps = {
  store: Store;
  syncInstallation(installationId: number): Promise<unknown>;
  forgetTokens(installationId: number): void;
  purgeTenant?(tenantId: string): Promise<boolean>;
  log?: (msg: string) => void;
};

export type WebhookInput = {
  raw: Uint8Array;
  signature: string | null;
  delivery: string | null;
  event: string | null;
};

const SYNC_EVENTS: Record<string, string[] | "*"> = {
  installation_repositories: ["added", "removed"],
  repository: ["renamed", "transferred", "deleted", "edited", "publicized", "privatized"],
  installation_target: ["renamed"],
};

export async function handleWebhook(input: WebhookInput, secret: string | undefined, deps: WebhookDeps): Promise<number> {
  if (!secret) {
    (deps.log ?? console.error)("webhook: GITHUB_WEBHOOK_SECRET missing");
    return 503;
  }
  if (input.raw.byteLength > MAX_WEBHOOK_BYTES) return 413;
  if (!verifySignature(input.raw, input.signature, secret)) return 401;

  const delivery = input.delivery ?? "";
  if (!/^[A-Za-z0-9-]{1,100}$/.test(delivery)) return 400;
  const event = (input.event ?? "").slice(0, 100);

  let payload: { action?: unknown; installation?: { id?: unknown } };
  try {
    payload = JSON.parse(new TextDecoder().decode(input.raw));
  } catch {
    return 400;
  }
  const action = typeof payload.action === "string" ? payload.action.slice(0, 100) : null;
  const rawId = payload.installation?.id;
  const installationId = typeof rawId === "number" && Number.isSafeInteger(rawId) && rawId > 0 ? rawId : null;

  if (!(await deps.store.recordDelivery(delivery, event, action, installationId))) return 200;
  if (installationId === null) return 200;

  const known = await deps.store.getInstallation(installationId);
  // Unknown installation: ignored. A webhook never links anything (SEC-09 §7.1).
  if (!known || known.status === "deleted") return 200;

  const sync = async () => {
    try {
      await deps.syncInstallation(installationId);
    } catch (err) {
      (deps.log ?? console.error)(`webhook: sync of ${installationId} failed: ${(err as Error).message}`);
    }
  };

  if (event === "installation") {
    switch (action) {
      case "created":
        await sync();
        break;
      case "deleted":
        await deps.store.withTransaction((tx) => tx.markInstallationDeleted(installationId));
        deps.forgetTokens(installationId);
        if (deps.purgeTenant) {
          try {
            await deps.purgeTenant(known.workspaceId);
          } catch (err) {
            (deps.log ?? console.error)(`webhook: gateway purge failed: ${(err as Error).message}`);
          }
        }
        break;
      case "suspend":
        await deps.store.updateInstallation(installationId, { status: "suspended" });
        deps.forgetTokens(installationId);
        break;
      case "unsuspend":
        await deps.store.updateInstallation(installationId, { status: "active" });
        await sync();
        break;
    }
    return 200;
  }
  const actions = SYNC_EVENTS[event];
  if (actions && (actions === "*" || (action !== null && actions.includes(action)))) await sync();
  return 200;
}
