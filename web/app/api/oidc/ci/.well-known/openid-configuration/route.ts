// OpenID discovery of the CI job identity issuer, <app>/api/oidc/ci (ADR-030).
import { jobOidcDiscovery, jobOidcKey } from "@/lib/ci-job-oidc";
import { ciJobIssuer } from "@/lib/server/ci-job-oidc";

export const dynamic = "force-dynamic";

export function GET() {
  try { return Response.json(jobOidcDiscovery(ciJobIssuer(), jobOidcKey()), { headers: { "Cache-Control": "private, no-store" } }); }
  catch { return Response.json({ error: "not_configured" }, { status: 503, headers: { "Cache-Control": "private, no-store" } }); }
}
