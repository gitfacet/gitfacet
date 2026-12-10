// Helpers shared by the custom (headless) Clerk screens.

/**
 * Only same-origin paths are accepted as a post-auth destination. Clerk's middleware passes an
 * absolute `redirect_url`; we keep its path and query when it points at our own origin.
 */
export function safeRedirect(raw: string | null | undefined, origin: string, fallback: string): string {
  if (!raw) return fallback;
  try {
    const url = new URL(raw, origin);
    if (url.origin !== origin) return fallback;
    const path = `${url.pathname}${url.search}${url.hash}`;
    if (!path.startsWith("/") || path.startsWith("//") || /^\/(sign-in|sign-up|sso-callback)(\/|$|\?)/.test(path)) return fallback;
    return path;
  } catch {
    return fallback;
  }
}

/** Human-readable message from a Clerk error (FAPI errors carry `longMessage`). */
export function clerkMessage(err: unknown, fallback = "Something went wrong. Please try again."): string {
  const e = err as { longMessage?: string; message?: string; errors?: { longMessage?: string; message?: string }[] } | null;
  return e?.errors?.[0]?.longMessage || e?.errors?.[0]?.message || e?.longMessage || e?.message || fallback;
}
