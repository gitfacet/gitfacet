import Link from "next/link";
import { auth } from "@clerk/nextjs/server";
import { UserMenu, WorkspaceSwitcher } from "@/components/workspace/workspace-menu";

export async function AppHeader() {
  const { userId } = await auth();
  if (!userId) return null;
  return (
    <header className="flex items-center justify-between gap-2 border-b px-4 py-2">
      <nav className="flex items-center gap-4 text-sm">
        <Link href="/" className="flex items-center gap-2 font-semibold">
          <span className="flex size-6 items-center justify-center rounded-md bg-primary text-[10px] font-bold text-primary-foreground">GF</span>
          GitFacet
        </Link>
        <Link href="/" className="text-muted-foreground hover:text-foreground">
          Repositories
        </Link>
        <Link href="/team" className="text-muted-foreground hover:text-foreground">
          Team
        </Link>
        <Link href="/docs" className="text-muted-foreground hover:text-foreground">
          Docs
        </Link>
      </nav>
      <div className="flex min-w-0 items-center gap-3">
        <WorkspaceSwitcher />
        <UserMenu />
      </div>
    </header>
  );
}
