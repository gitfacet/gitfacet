// Helpers shared by the sign-in and sign-up screens.

/**
 * Only same-origin paths are accepted as a post-auth destination. The session check passes an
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

/** A readable message from a Better Auth error (`{ message, code }`). */
export function authMessage(err: unknown, fallback = "Something went wrong. Please try again."): string {
  const e = err as { message?: string; statusText?: string } | null;
  return e?.message || e?.statusText || fallback;
}
