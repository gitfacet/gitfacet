import { jobOidcKey } from "@/lib/ci-job-oidc";

export const dynamic = "force-dynamic";

/** Public keys that verify the identity tokens of CI jobs. */
export function GET() {
  try { return Response.json({ keys: [jobOidcKey().jwk] }, { headers: { "Cache-Control": "private, no-store" } }); }
  catch { return Response.json({ error: "not_configured" }, { status: 503, headers: { "Cache-Control": "private, no-store" } }); }
}
