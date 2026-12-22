import type { FacetCaller } from "../gateway-facet.ts";

// Re-read on every dispatch, claim and sweep. A queued job stores only the subject.
export async function verifiedCiCaller(
  sub: string,
  iss: string,
  query: (sql: string, values: unknown[]) => Promise<{ rows: { email: string }[] }>,
): Promise<FacetCaller | null> {
  const { rows: [user] } = await query('SELECT email FROM "user" WHERE id = $1 AND "emailVerified"', [sub]);
  return user?.email ? { sub, iss, emails: [user.email] } : null;
}
