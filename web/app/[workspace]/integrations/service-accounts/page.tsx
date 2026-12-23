import Link from "next/link";
import { notFound } from "next/navigation";
import { Badge } from "@/components/ui/badge";
import { buttonVariants } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { workspaceAccess } from "@/lib/server/workspace";
import { DIRECTORY_ALIAS } from "@/lib/identities";
import { myReadableRepos } from "@/lib/server/reader";
import { repoDisplayName, repoReaderPath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

/** /<workspace>/integrations/service-accounts: what a CI job or an unattended agent can sign in to. */
export default async function ServiceAccountsPage({ params }: { params: Promise<{ workspace: string }> }) {
  const access = await workspaceAccess((await params).workspace);
  if (access.kind !== "active") notFound();
  const repos = await myReadableRepos(access.workspace);
  return (
    <>
      <p className="text-sm text-muted-foreground">
        A service account lets a CI job or an agent work without a person signing in. It acts as itself, not as you.
      </p>
      <Card>
        <CardHeader>
          <CardTitle>For a repository</CardTitle>
          <CardDescription>Clones and pushes to one repository with Git, in the folders you give it.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <ol className="list-decimal space-y-2 pl-5 text-sm leading-6 marker:text-muted-foreground">
            <li>Open the repository below and add a service account. This takes full access to that repository.</li>
            <li>Create a client secret for it. The secret is shown once.</li>
            <li>
              Give the job <code className="font-mono text-xs">GITFACET_CLIENT_ID</code> and <code className="font-mono text-xs">GITFACET_CLIENT_SECRET</code>, then run{" "}
              <code className="font-mono text-xs">gfct auth login</code>. It gets tokens that last at most an hour.
            </li>
          </ol>
          <div className="flex flex-wrap gap-2">
            {repos.map((r) => (
              <Link key={r.id} href={`${repoReaderPath(access.workspace.slug, r, DIRECTORY_ALIAS)}#service-accounts`} className={buttonVariants({ variant: "outline" })}>
                {repoDisplayName(access.workspace.slug, r)}
              </Link>
            ))}
            <Link href="/docs#ci" className={buttonVariants({ variant: "ghost" })}>
              CI example
            </Link>
          </div>
        </CardContent>
      </Card>
      <Card>
        <CardHeader>
          <CardTitle className="flex items-center gap-2">
            For the GitFacet platform <Badge variant="secondary">Coming soon</Badge>
          </CardTitle>
          <CardDescription>One account for the whole workspace, for jobs that need more than a single repository.</CardDescription>
        </CardHeader>
      </Card>
    </>
  );
}
