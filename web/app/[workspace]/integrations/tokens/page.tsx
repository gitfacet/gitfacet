import Link from "next/link";
import { notFound } from "next/navigation";
import { Badge } from "@/components/ui/badge";
import { Card, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { workspaceAccess } from "@/lib/server/workspace";
import { workspaceIntegrationsPath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

/** /<workspace>/integrations/tokens: announced, not built yet. Nothing here creates a credential. */
export default async function TokensPage({ params }: { params: Promise<{ workspace: string }> }) {
  const access = await workspaceAccess((await params).workspace);
  if (access.kind !== "active") notFound();
  return (
    <>
      <Card>
        <CardHeader>
          <CardTitle className="flex items-center gap-2">
            Personal access tokens <Badge variant="secondary">Coming soon</Badge>
          </CardTitle>
          <CardDescription>For your own scripts. A token acts as you, with your rights, until the expiry date you choose.</CardDescription>
        </CardHeader>
      </Card>
      <p className="text-sm text-muted-foreground">
        For a CI job today, use a{" "}
        <Link href={workspaceIntegrationsPath(access.workspace.slug, "service-accounts")} className="underline underline-offset-4">
          service account for a repository
        </Link>
        .
      </p>
    </>
  );
}
