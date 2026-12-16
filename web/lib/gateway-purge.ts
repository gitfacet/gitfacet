// Best-effort cache invalidation from the web control plane to the SaaS gateway.
// Database mutations remain authoritative when the gateway is unavailable.
import { createHmac } from "node:crypto";

export type GatewayPurgeOperation =
  | { operation: "repository"; tenant_id: string; repo: string }
  | { operation: "tenant_uninstall"; tenant_id: string };

export type GatewayPurgeOptions = {
  fetchImpl?: typeof fetch;
  now?: () => number;
  log?: (message: string) => void;
};

export function signedGatewayPurgeRequest(
  operation: GatewayPurgeOperation,
  secret: string,
  timestamp = Math.floor(Date.now() / 1000),
): { body: string; headers: Record<string, string> } {
  const body = JSON.stringify(operation);
  const signature = createHmac("sha256", secret).update(`${timestamp}.${body}`).digest("hex");
  return {
    body,
    headers: {
      "content-type": "application/json",
      "x-gitfacet-timestamp": String(timestamp),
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

/** Dispatch a signed purge request. Missing local configuration is a successful no-op. */
export async function purgeGateway(operation: GatewayPurgeOperation, options: GatewayPurgeOptions = {}): Promise<boolean> {
  const secret = process.env.INTERNAL_API_SECRET;
  const endpoint = gatewayEndpoint();
  if (!secret || secret.length < 32 || !endpoint) return false;
  const request = signedGatewayPurgeRequest(operation, secret, Math.floor((options.now?.() ?? Date.now()) / 1000));
  const fetchImpl = options.fetchImpl ?? fetch;
  const log = options.log ?? ((message: string) => console.error(message));
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 3000);
  try {
    const response = await fetchImpl(endpoint, { method: "POST", headers: request.headers, body: request.body, signal: controller.signal });
    if (response.ok) return true;
    log(`gateway cache purge failed (${response.status})`);
    return false;
  } catch (error) {
    log(`gateway cache purge unavailable: ${(error as Error).name === "AbortError" ? "timeout" : "transport error"}`);
    return false;
  } finally {
    clearTimeout(timer);
  }
}
