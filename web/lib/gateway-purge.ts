// Best-effort cache invalidation from the web control plane to the SaaS gateway.
// Database mutations remain authoritative when the gateway is unavailable.
import { createHash, createHmac, randomBytes } from "node:crypto";

export type GatewayPurgeOperation =
  | { operation: "repository"; tenant_id: string; repo: string }
  | { operation: "tenant_uninstall"; tenant_id: string };

export type GatewayPurgeOptions = {
  fetchImpl?: typeof fetch;
  now?: () => number;
  nonce?: () => string;
  log?: (message: string) => void;
};

export type GatewayPurgeRequest = { body: string; headers: Record<string, string> };

export function signedGatewayPurgeRequest(
  operation: GatewayPurgeOperation,
  secret: string,
  timestamp = Math.floor(Date.now() / 1000),
  nonce = randomBytes(16).toString("hex"),
): GatewayPurgeRequest {
  return signedGatewayRequest("/internal/cache-purge", operation, secret, timestamp, nonce);
}

export function signedGatewayRequest(
  path: "/internal/cache-purge" | "/internal/facet-push",
  operation: object,
  secret: string,
  timestamp = Math.floor(Date.now() / 1000),
  nonce = randomBytes(16).toString("hex"),
): GatewayPurgeRequest {
  const body = JSON.stringify(operation);
  const bodyHash = createHash("sha256").update(body).digest("hex");
  const canonical = `POST\n${path}\n${timestamp}\n${nonce}\n${bodyHash}`;
  const signature = createHmac("sha256", secret).update(canonical).digest("hex");
  return {
    body,
    headers: {
      "content-type": "application/json",
      "x-gitfacet-timestamp": String(timestamp),
      "x-gitfacet-nonce": nonce,
      "x-gitfacet-signature": `sha256=${signature}`,
    },
  };
}

function gatewayEndpoint(): string | undefined {
  const raw = process.env.GITACL_GATEWAY_INTERNAL_URL || process.env.GITACL_GATEWAY_URL || process.env.GITACL_PUBLIC_URL;
  if (!raw) return undefined;
  try {
    const url = new URL(raw);
    if (url.protocol !== "http:" && url.protocol !== "https:") return undefined;
    return `${url.origin}/internal/cache-purge`;
  } catch {
    return undefined;
  }
}

function warning(log: (message: string) => void, code: string, fields: Record<string, unknown> = {}) {
  log(JSON.stringify({ level: "warn", event: code, ...fields }));
}

/** Dispatch one signed purge request. Missing local configuration is a safe no-op. */
export async function purgeGateway(operation: GatewayPurgeOperation, options: GatewayPurgeOptions = {}): Promise<boolean> {
  const log = options.log ?? ((message: string) => console.warn(message));
  const secret = process.env.INTERNAL_API_SECRET;
  const endpoint = gatewayEndpoint();
  const missing: string[] = [];
  if (!secret || secret.length < 32) missing.push("INTERNAL_API_SECRET");
  if (!endpoint) missing.push("GITACL_GATEWAY_INTERNAL_URL");
  if (missing.length) {
    warning(log, "gateway_purge_config_missing", { missing });
    return false;
  }
  const configuredSecret = secret as string;
  const configuredEndpoint = endpoint as string;
  const request = signedGatewayPurgeRequest(
    operation,
    configuredSecret,
    Math.floor((options.now?.() ?? Date.now()) / 1000),
    options.nonce?.() ?? randomBytes(16).toString("hex"),
  );
  const fetchImpl = options.fetchImpl ?? fetch;
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 3000);
  try {
    const response = await fetchImpl(configuredEndpoint, {
      method: "POST",
      headers: request.headers,
      body: request.body,
      signal: controller.signal,
    });
    if (response.ok) return true;
    warning(log, "gateway_purge_failed", { status: response.status });
    return false;
  } catch (error) {
    warning(log, "gateway_purge_unavailable", {
      reason: (error as Error).name === "AbortError" ? "timeout" : "transport_error",
    });
    return false;
  } finally {
    clearTimeout(timer);
  }
}

/** Run purges with a fixed concurrency bound so a webhook cannot serialize repository work. */
export async function purgeGatewayMany(
  operations: GatewayPurgeOperation[],
  options: GatewayPurgeOptions & { concurrency?: number } = {},
): Promise<boolean[]> {
  const concurrency = Math.max(1, Math.min(16, options.concurrency ?? 8));
  const results = new Array<boolean>(operations.length).fill(false);
  let next = 0;
  const worker = async () => {
    while (true) {
      const index = next++;
      if (index >= operations.length) return;
      results[index] = await purgeGateway(operations[index], options);
    }
  };
  await Promise.all(Array.from({ length: Math.min(concurrency, operations.length) }, worker));
  return results;
}
