import Link from "next/link";
import { OrganizationSwitcher, Show, UserButton } from "@clerk/nextjs";

export function AppHeader() {
  return (
    <Show when="signed-in">
      <header className="flex items-center justify-between gap-2 border-b px-4 py-2">
        <Link href="/" className="text-sm font-semibold">
          GitFacet
        </Link>
        <div className="flex min-w-0 items-center gap-3">
          <OrganizationSwitcher hidePersonal afterSelectOrganizationUrl="/" afterCreateOrganizationUrl="/" />
          <UserButton />
        </div>
      </header>
    </Show>
  );
}
