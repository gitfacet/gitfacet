import { notFound } from "next/navigation";
import { SecretsView } from "@/components/secrets/secrets-view";
import { managedFlyAvailable } from "@/lib/fly-ci-config";
import { findOrgManagedRepo } from "@/lib/server/repo-access";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";
export default async function SecretsPage({ params }: { params: Promise<{ workspace: string; repo: string }> }) {
  const { workspace, repo } = await params;
  const access = await workspaceAccess(workspace);
  if (access.kind !== "active") notFound();
  const record = await findOrgManagedRepo(access.orgId, repo);
  if (!record) notFound();
  return <SecretsView workspace={workspace} repoId={record.id} managedFly={managedFlyAvailable()} />;
}
