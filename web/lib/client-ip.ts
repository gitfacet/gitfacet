import { BlockList, isIP } from "node:net";
import { isValidIP, normalizeIP } from "@better-auth/core/utils/ip";

// https://api.cloudflare.com/client/v4/ips (2026-12-18). A new, unlisted edge
// falls back to its own address. Never trust a client-supplied forwarding chain.
const cloudflare = new BlockList();
for (const cidr of [
  "173.245.48.0/20", "103.21.244.0/22", "103.22.200.0/22", "103.31.4.0/22", "141.101.64.0/18",
  "108.162.192.0/18", "190.93.240.0/20", "188.114.96.0/20", "197.234.240.0/22", "198.41.128.0/17",
  "162.158.0.0/15", "104.16.0.0/13", "104.24.0.0/14", "172.64.0.0/13", "131.0.72.0/22",
  "2400:cb00::/32", "2606:4700::/32", "2803:f800::/32", "2405:b500::/32", "2405:8100::/32",
  "2a06:98c0::/29", "2c0f:f248::/32",
]) {
  const [addr, bits] = cidr.split("/");
  cloudflare.addSubnet(addr, Number(bits), isIP(addr) === 6 ? "ipv6" : "ipv4");
}

function singleIP(value: string | null) {
  if (!value || value.includes("%") || !isIP(value) || !isValidIP(value)) return null;
  return normalizeIP(value, { ipv6Subnet: 128 });
}

/** Only enable on an ingress that overwrites X-Real-IP with the remote peer. */
export function clientIP(headers: Headers, railway = process.env.GITFACET_TRUST_RAILWAY_PROXY === "1"): string {
  const peer = railway ? singleIP(headers.get("x-real-ip")) : null;
  if (!peer) return "unknown";
  const behindEdge = cloudflare.check(peer, isIP(peer) === 6 ? "ipv6" : "ipv4");
  const ip = behindEdge ? singleIP(headers.get("cf-connecting-ip")) : peer;
  return ip ? normalizeIP(ip, { ipv6Subnet: 64 }) : "unknown";
}

export const AUTH_IP_HEADER = "x-gitfacet-client-ip";

/** Apply both at the public auth router and on direct calls to auth().api. */
export function authHeaders(input: Headers, railway?: boolean) {
  const ip = clientIP(input, railway);
  const headers = new Headers(input);
  for (const key of [AUTH_IP_HEADER, "x-forwarded-for", "cf-connecting-ip", "x-real-ip"]) headers.delete(key);
  if (ip !== "unknown") headers.set(AUTH_IP_HEADER, ip);
  return headers;
}

/** Preserve the original request's stream, method and cancellation signal. */
export function authRequest(req: Request, railway?: boolean) {
  const init = { headers: authHeaders(req.headers, railway), duplex: "half" as const };
  return new Request(req, init);
}
