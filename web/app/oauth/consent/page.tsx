import { ConsentForm } from "@/components/oauth/consent-form";
import { query } from "@/lib/server/db";
import { requireWorkspaceSession } from "@/lib/server/session";

export const dynamic = "force-dynamic";

/** OAuth consent for third-party clients (MCP). gfct is trusted and never lands here. */
export default async function ConsentPage({ searchParams }: { searchParams: Promise<{ client_id?: string; scope?: string }> }) {
  await requireWorkspaceSession();
  const { client_id, scope } = await searchParams;
  const { rows } = client_id ? await query<{ name: string | null }>(`SELECT name FROM "oauthClient" WHERE "clientId" = $1`, [client_id]) : { rows: [] };
  const clientName = (rows[0]?.name || "An application").slice(0, 80);
  const scopes = (scope ?? "openid").split(" ").filter((s) => /^[a-z_:.]{1,64}$/.test(s)).slice(0, 20);
  return <ConsentForm clientName={clientName} scopes={scopes} />;
}
