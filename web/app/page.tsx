import { auth } from "@clerk/nextjs/server";
import { redirect } from "next/navigation";
import { DashboardView, flashFrom } from "@/components/dashboard/dashboard-view";
import { loadOrgView, type OrgView } from "@/lib/org";
import { getOrg } from "@/lib/server/clerk";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

type Search = { connected?: string; github?: string; github_error?: string };

export default async function Home({ searchParams }: { searchParams: Promise<Search> }) {
  const params = await searchParams;
  const { orgId, orgRole } = await auth.protect();
  // A workspace is a Clerk organization. No active workspace yet: onboarding starts there.
  if (!orgId) redirect("/onboarding");

  let view: OrgView;
  let orgName = "";
  try {
    [view, orgName] = await Promise.all([loadOrgView(orgId, store), getOrg(orgId).then((o) => o.name)]);
  } catch (err) {
    console.error("dashboard:", (err as Error).message);
    return (
      <main className="mx-auto mt-[15vh] max-w-xl space-y-2 p-8">
        <h1 className="text-xl font-semibold">Temporarily unavailable</h1>
        <p className="text-muted-foreground">The workspace&apos;s repositories couldn&apos;t be loaded. Try again in a moment.</p>
      </main>
    );
  }
  // An admin with nothing connected yet resumes onboarding.
  if (orgRole === "org:admin" && view.installations.length === 0) redirect("/onboarding");
  return <DashboardView orgName={orgName} view={view} admin={orgRole === "org:admin"} flash={flashFrom(params)} />;
}
