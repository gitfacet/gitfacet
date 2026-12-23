import Link from "next/link";
import { repositoryLink } from "@/lib/listed-repos";
import { currentSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { canCreateWorkspace, currentPlatformAdmin } from "@/lib/server/admin";
import { UserMenu, WorkspaceSwitcher } from "@/components/workspace/workspace-menu";
import { RememberWorkspace } from "@/components/workspace/remember-workspace";

async function repositoryNav(orgId: string | null, admin: boolean) {
  try {
    const ws = orgId ? await store.getWorkspaceByOrg(orgId) : null;
    if (ws) return repositoryLink(ws.slug, await store.listWorkspaceRepos(ws.id), admin);
  } catch (err) {
    // The header is on every page: it must not take them down.
    console.error("header:", (err as Error).message);
  }
  return repositoryLink("", [], admin);
}

export async function AppHeader() {
  const session = await currentSession();
  if (!session) return null;
  const admin = session.orgRole === "org:admin";
  const [platformAdmin, canCreate, repository] = await Promise.all([
    currentPlatformAdmin(),
    canCreateWorkspace(),
    repositoryNav(session.orgId, admin),
  ]);
  return (
    <header className="flex flex-wrap items-center gap-x-4 gap-y-1.5 border-b px-4 py-2 text-sm">
      {session.orgId && <RememberWorkspace orgId={session.orgId} />}
      <Link href="/" className="flex items-center gap-2 font-semibold">
        <span className="flex size-6 items-center justify-center rounded-md bg-primary text-[10px] font-bold text-primary-foreground">GF</span>
        GitFacet
      </Link>
      {/* On a phone the links take their own row, so the workspace and account menus stay on screen. */}
      <nav aria-label="Main" className="order-last flex w-full items-center gap-4 sm:order-none sm:w-auto">
        <Link href={repository.href} className="text-muted-foreground hover:text-foreground">
          {repository.label}
        </Link>
        <Link href="/integrations" className="text-muted-foreground hover:text-foreground">
          Integrations
        </Link>
        <Link href="/docs" className="text-muted-foreground hover:text-foreground">
          Docs
        </Link>
      </nav>
      <div className="ml-auto flex min-w-0 items-center gap-3">
        <WorkspaceSwitcher admin={admin} canCreate={canCreate} />
        <UserMenu platformAdmin={platformAdmin !== null} />
      </div>
    </header>
  );
}
