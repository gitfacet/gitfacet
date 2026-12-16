import Link from "next/link";
import { currentSession } from "@/lib/server/session";
import { currentPlatformAdmin } from "@/lib/server/admin";
import { UserMenu, WorkspaceSwitcher } from "@/components/workspace/workspace-menu";
import { RememberWorkspace } from "@/components/workspace/remember-workspace";

export async function AppHeader() {
  const session = await currentSession();
  if (!session) return null;
  const admin = await currentPlatformAdmin();
  return (
    <header className="flex items-center justify-between gap-2 border-b px-4 py-2">
      {session.orgId && <RememberWorkspace orgId={session.orgId} />}
      <nav className="flex items-center gap-4 text-sm">
        <Link href="/" className="flex items-center gap-2 font-semibold">
          <span className="flex size-6 items-center justify-center rounded-md bg-primary text-[10px] font-bold text-primary-foreground">GF</span>
          GitFacet
        </Link>
        <Link href="/" className="text-muted-foreground hover:text-foreground">
          Repositories
        </Link>
        <Link href="/integrations" className="text-muted-foreground hover:text-foreground">
          Integrations
        </Link>
        <Link href="/docs" className="text-muted-foreground hover:text-foreground">
          Docs
        </Link>
        {admin && (
          <Link href="/admin" className="text-muted-foreground hover:text-foreground">
            Admin
          </Link>
        )}
      </nav>
      <div className="flex min-w-0 items-center gap-3">
        <WorkspaceSwitcher />
        <UserMenu />
      </div>
    </header>
  );
}
