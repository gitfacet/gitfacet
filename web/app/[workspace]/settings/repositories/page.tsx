import { notFound } from "next/navigation";
import { FlashNotice, flashFrom } from "@/components/dashboard/dashboard-view";
import { RepositoriesView } from "@/components/settings/repositories-view";
import { loadOrgView } from "@/lib/org";
import { store } from "@/lib/server/store";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

/** /<workspace>/settings/repositories: which repositories are served, and the GitHub accounts, for workspace admins. */
export default async function RepositoriesSettingsPage({ params, searchParams }: {
  params: Promise<{ workspace: string }>;
  searchParams: Promise<{ connected?: string; github?: string; github_error?: string }>;
}) {
  const access = await workspaceAccess((await params).workspace);
  if (access.kind !== "active" || access.orgRole !== "org:admin") notFound();
  return (
    <>
      <FlashNotice flash={flashFrom(await searchParams)} />
      <RepositoriesView slug={access.workspace.slug} view={await loadOrgView(access.orgId, store)} />
    </>
  );
}
