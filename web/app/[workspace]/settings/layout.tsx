import { notFound } from "next/navigation";
import { Settings } from "lucide-react";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { SettingsNav } from "@/components/settings/settings-nav";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

/** /<workspace>/settings/*: a side menu of sections (General, Team, and for admins Webhooks and Audit log) next to the open one. */
// `params` is typed loosely: Next's generated LayoutProps types it `Promise<unknown>`, and CI type-checks without them.
export default async function SettingsLayout({ params, children }: { params: Promise<unknown>; children: React.ReactNode }) {
  const { workspace: slug } = (await params) as { workspace: string };
  const access = await workspaceAccess(slug);
  if (access.kind === "none") notFound();
  if (access.kind === "switch") return <ActivateWorkspace orgId={access.workspace.orgId} name={access.workspace.name} />;
  const { workspace, orgRole } = access;

  return (
    <main className="mx-auto w-full max-w-5xl space-y-6 px-4 py-8 sm:px-6">
      <div className="space-y-1">
        <p className="text-sm text-muted-foreground">{workspace.name}</p>
        <h1 className="flex items-center gap-2 text-2xl font-semibold tracking-tight">
          <Settings className="size-6" />
          Workspace settings
        </h1>
      </div>
      <div className="flex flex-col gap-6 md:flex-row md:gap-10">
        <SettingsNav slug={workspace.slug} admin={orgRole === "org:admin"} />
        <div className="min-w-0 flex-1 space-y-6">{children}</div>
      </div>
    </main>
  );
}
