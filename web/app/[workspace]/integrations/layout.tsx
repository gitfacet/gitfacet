import { notFound } from "next/navigation";
import { PlugZap } from "lucide-react";
import { IntegrationsNav } from "@/components/integrations/integrations-nav";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

/** /<workspace>/integrations/*: the ways to use the workspace outside this site, open to every member. */
// `params` is typed loosely for the same reason as the settings layout.
export default async function IntegrationsLayout({ params, children }: { params: Promise<unknown>; children: React.ReactNode }) {
  const { workspace: slug } = (await params) as { workspace: string };
  const access = await workspaceAccess(slug);
  if (access.kind === "none") notFound();
  if (access.kind === "switch") return <ActivateWorkspace orgId={access.workspace.orgId} name={access.workspace.name} />;
  const { workspace } = access;

  return (
    <main className="mx-auto w-full max-w-5xl space-y-6 px-4 py-8 sm:px-6">
      <div className="space-y-1">
        <p className="text-sm text-muted-foreground">{workspace.name}</p>
        <h1 className="flex items-center gap-2 text-2xl font-semibold tracking-tight">
          <PlugZap className="size-6" />
          Integrations
        </h1>
      </div>
      <div className="flex flex-col gap-6 md:flex-row md:gap-10">
        <IntegrationsNav slug={workspace.slug} />
        <div className="min-w-0 flex-1 space-y-6">{children}</div>
      </div>
    </main>
  );
}
