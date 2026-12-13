function normalizeIssuer(raw?: string): string {
  const trimmed = raw?.trim().replace(/\/+$/, "");
  if (!trimmed) return "";
  if (/^https?:\/\//i.test(trimmed)) return trimmed;
  return /^[a-z0-9.-]+(?::\d+)?$/i.test(trimmed) ? `https://${trimmed}` : "";
}

export function issuer(env: NodeJS.ProcessEnv = process.env): string {
  for (const raw of [env.CLERK_ISSUER, env.NEXT_PUBLIC_CLERK_FRONTEND_API, env.CLERK_DOMAIN]) {
    const normalized = normalizeIssuer(raw);
    if (normalized) return normalized;
  }
  const match = env.NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY?.match(/^pk_(?:test|live)_([A-Za-z0-9+/=_-]+)$/);
  if (!match) return "";
  try {
    return normalizeIssuer(Buffer.from(match[1], "base64").toString("utf8").replace(/\$$/, ""));
  } catch {
    return "";
  }
}

