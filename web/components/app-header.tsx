import Link from "next/link";
import { OrganizationSwitcher, Show, UserButton } from "@clerk/nextjs";

export function AppHeader() {
  return (
    <Show when="signed-in">
      <header className="flex items-center justify-between border-b px-4 py-2">
        <span className="text-sm font-semibold">GitFacet</span>
        <div className="flex items-center gap-3">
          <Link href="/git-token" className="text-sm text-muted-foreground hover:text-foreground">
            Jeton Git
          </Link>
          <OrganizationSwitcher hidePersonal afterSelectOrganizationUrl="/" afterCreateOrganizationUrl="/" />
          <UserButton />
        </div>
      </header>
    </Show>
  );
}
