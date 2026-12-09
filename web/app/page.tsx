import { auth } from "@clerk/nextjs/server";
import { OrganizationList } from "@clerk/nextjs";
import { DashboardView, flashFrom } from "@/components/dashboard/dashboard-view";
import { loadOrgView, type OrgView } from "@/lib/org";
import { getOrg } from "@/lib/server/clerk";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

type Search = { connected?: string; github?: string; github_error?: string };

export default async function Home({ searchParams }: { searchParams: Promise<Search> }) {
  const params = await searchParams;
  // Un espace de travail = une organisation Clerk. Sans organisation active, on la fait choisir.
  const { orgId, orgRole } = await auth.protect();
  if (!orgId) {
    return (
      <main className="flex min-h-[70vh] items-center justify-center p-4 sm:p-8">
        <OrganizationList hidePersonal afterSelectOrganizationUrl="/" afterCreateOrganizationUrl="/" />
      </main>
    );
  }

  let view: OrgView;
  let orgName = "";
  try {
    [view, orgName] = await Promise.all([loadOrgView(orgId, store), getOrg(orgId).then((o) => o.name)]);
  } catch (err) {
    console.error("tableau de bord :", (err as Error).message);
    return (
      <main className="mx-auto mt-[15vh] max-w-xl space-y-2 p-8">
        <h1 className="text-xl font-semibold">Service momentanément indisponible</h1>
        <p className="text-muted-foreground">Les dépôts de l&apos;organisation n&apos;ont pas pu être chargés. Réessayez dans un instant.</p>
      </main>
    );
  }
  return <DashboardView orgName={orgName} view={view} admin={orgRole === "org:admin"} flash={flashFrom(params)} />;
}
