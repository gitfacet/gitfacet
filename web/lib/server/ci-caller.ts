import type { FacetCaller } from "../gateway-facet.ts";

// Rust resolves bound people and machines by subject. A current verified
// email also lets it match a pending person. Never persist that email in a run.
export async function verifiedCiCaller(
  sub: string,
  iss: string,
  query: (sql: string, values: unknown[]) => Promise<{ rows: { email: string }[] }>,
): Promise<FacetCaller> {
  const { rows: [user] } = await query('SELECT email FROM "user" WHERE id = $1 AND "emailVerified"', [sub]);
  return { sub, iss, emails: user?.email ? [user.email] : [] };
}
