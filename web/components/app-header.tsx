import Link from "next/link";
import { currentSession } from "@/lib/server/session";
import { canCreateWorkspace, currentPlatformAdmin } from "@/lib/server/admin";
import { UserMenu, WorkspaceSwitcher } from "@/components/workspace/workspace-menu";
import { RememberWorkspace } from "@/components/workspace/remember-workspace";

export async function AppHeader() {
  const session = await currentSession();
  if (!session) return null;
  const [platformAdmin, canCreate] = await Promise.all([currentPlatformAdmin(), canCreateWorkspace()]);
  return (
    <header className="flex flex-wrap items-center gap-x-4 gap-y-1.5 border-b px-4 py-2 text-sm">
      {session.orgId && <RememberWorkspace orgId={session.orgId} />}
      <Link href="/" className="flex items-center gap-2 font-semibold">
        <span className="flex size-6 items-center justify-center rounded-md bg-primary text-[10px] font-bold text-primary-foreground">GF</span>
        GitFacet
      </Link>
      {/* On a phone the links take their own row, so the workspace and account menus stay on screen. */}
      <nav aria-label="Main" className="order-last flex w-full items-center gap-4 sm:order-none sm:w-auto">
        <Link href="/" className="text-muted-foreground hover:text-foreground">
          Repositories
        </Link>
        <Link href="/integrations" className="text-muted-foreground hover:text-foreground">
          Integrations
        </Link>
        <Link href="/docs" className="text-muted-foreground hover:text-foreground">
          Docs
        </Link>
      </nav>
      <div className="ml-auto flex min-w-0 items-center gap-3">
        <WorkspaceSwitcher admin={session.orgRole === "org:admin"} canCreate={canCreate} />
        <UserMenu platformAdmin={platformAdmin !== null} />
      </div>
    </header>
  );
}
