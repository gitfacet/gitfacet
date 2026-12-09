import Link from "next/link";
import { notFound } from "next/navigation";
import { auth } from "@clerk/nextjs/server";
import { ArrowLeft, GitBranch, Lock, Globe } from "lucide-react";
import { CopyCommand } from "@/components/dashboard/copy-command";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { repoCommands } from "@/lib/commands";
import { loadRepo } from "@/lib/github";
import { isValidRepo } from "@/lib/repo-token";
import { gatewayUrl, githubApiUrl, githubWebUrl } from "@/lib/server/env";
import { tokens } from "@/lib/server/github-token";
import { findOrgRepo } from "@/lib/server/repo-access";
import Explorer from "../../../explorer";

export const dynamic = "force-dynamic";

export default async function RepoPage({
  params,
  searchParams,
}: {
  params: Promise<{ owner: string; repo: string }>;
  searchParams: Promise<{ path?: string; as?: string }>;
}) {
  const [{ owner, repo }, sp] = await Promise.all([params, searchParams]);
  const { orgId } = await auth.protect();
  const fullName = `${owner}/${repo}`.toLowerCase();
  if (!orgId || !isValidRepo(fullName)) notFound();

  const record = await findOrgRepo(orgId, fullName);
  if (!record) notFound();

  const commands = repoCommands(gatewayUrl(), record.githubRepo);
  let explorer: React.ReactNode;
  if (!record.enabled) {
    explorer = (
      <p className="text-sm text-muted-foreground">Ce dépôt n&apos;est pas exposé par GitFacet. Un administrateur peut l&apos;activer depuis le tableau de bord.</p>
    );
  } else {
    try {
      const token = await tokens().readToken(record);
      const [o, n] = record.githubRepo.split("/");
      const data = await loadRepo({ apiUrl: githubApiUrl(), owner: o, name: n, branch: record.defaultBranch, token });
      explorer = (
        <Explorer
          model={data.model}
          sha={data.sha}
          repo={{ owner: o, name: n, url: `${githubWebUrl()}/${record.githubRepo}`, rawBase: `/api/org/repos/${record.id}/raw` }}
          initialPath={sp.path ?? ""}
          initialAs={sp.as ?? ""}
        />
      );
    } catch (err) {
      console.error("explorateur :", (err as Error).message);
      explorer = <p className="text-sm text-muted-foreground">Les droits de ce dépôt n&apos;ont pas pu être lus sur GitHub. Réessayez dans un instant.</p>;
    }
  }

  return (
    <div className="w-full">
      <div className="mx-auto w-full max-w-4xl space-y-6 px-4 pt-6 sm:px-6">
        <Link href="/" className="inline-flex items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
          <ArrowLeft className="size-4" />
          Tableau de bord
        </Link>
        <div className="space-y-1">
          <h1 className="break-all font-mono text-xl font-semibold tracking-tight sm:text-2xl">{record.githubRepo}</h1>
          <p className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted-foreground">
            <span className="inline-flex items-center gap-1">
              {record.private ? <Lock className="size-3.5" /> : <Globe className="size-3.5" />}
              {record.private ? "Privé" : "Public"}
            </span>
            <span className="inline-flex items-center gap-1">
              <GitBranch className="size-3.5" />
              Branche servie : {record.defaultBranch}
            </span>
          </p>
        </div>
        {record.enabled && (
          <Card>
            <CardHeader>
              <CardTitle>Cloner avec GitFacet</CardTitle>
              <CardDescription>Connectez-vous une fois avec gfct, puis clonez : vous ne recevez que ce que vos droits permettent de lire.</CardDescription>
            </CardHeader>
            <CardContent className="space-y-2">
              {commands.map((c) => (
                <CopyCommand key={c} command={c} />
              ))}
            </CardContent>
          </Card>
        )}
      </div>
      <div className="mt-6">{explorer}</div>
    </div>
  );
}
