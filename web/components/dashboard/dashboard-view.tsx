import Link from "next/link";
import { ExternalLink, FolderGit2, GitBranch, Globe, Lock, Plus } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { buttonVariants } from "@/components/ui/button";
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import type { OrgView } from "@/lib/org";
import { InstallationActions, RepoToggle } from "./actions";

export type Flash = { kind: "ok" | "info" | "error"; text: string } | null;

const ERRORS: Record<string, string> = {
  state: "Le lien d'installation a expiré ou ne vous appartient pas. Recommencez depuis ce tableau de bord.",
  not_admin: "Vous devez administrer à la fois cette organisation et le compte GitHub choisi.",
  already_linked: "Cette installation GitHub est déjà rattachée à une autre organisation.",
  none_found: "Aucune installation GitHub que vous administrez n'est disponible pour cette organisation.",
  github_unavailable: "GitHub ne répond pas. Réessayez dans un instant.",
};

export function flashFrom(params: { connected?: string; github?: string; github_error?: string }): Flash {
  if (params.github_error) return { kind: "error", text: ERRORS[params.github_error] ?? "L'installation n'a pas abouti." };
  if (params.github === "requested")
    return { kind: "info", text: "Demande envoyée au propriétaire du compte GitHub. Les dépôts apparaîtront après son accord." };
  if (params.connected && /^[a-z0-9][a-z0-9_-]{0,38}$/.test(params.connected))
    return { kind: "ok", text: `Compte GitHub ${params.connected} connecté.` };
  return null;
}

function since(iso: string | null): string {
  if (!iso) return "Jamais synchronisé";
  const min = Math.max(0, Math.round((Date.now() - Date.parse(iso)) / 60_000));
  if (min < 1) return "Synchronisé à l'instant";
  if (min < 60) return `Synchronisé il y a ${min} min`;
  const h = Math.round(min / 60);
  if (h < 48) return `Synchronisé il y a ${h} h`;
  return `Synchronisé il y a ${Math.round(h / 24)} j`;
}

function ConnectButton() {
  return (
    // Lien simple : la route redirige vers GitHub (pas de prélecture).
    <a href="/api/github/install" className={buttonVariants({ size: "lg" })}>
      <FolderGit2 />
      Connecter des dépôts GitHub
    </a>
  );
}

export function DashboardView({ orgName, view, admin, flash }: { orgName: string; view: OrgView; admin: boolean; flash: Flash }) {
  const empty = view.installations.length === 0;
  return (
    <main className="mx-auto w-full max-w-4xl space-y-6 px-4 py-8 sm:px-6">
      <div className="flex flex-col gap-4 sm:flex-row sm:items-end sm:justify-between">
        <div className="min-w-0 space-y-1">
          <p className="text-sm text-muted-foreground">Organisation</p>
          <h1 className="truncate text-2xl font-semibold tracking-tight">{orgName}</h1>
        </div>
        {admin && !empty && <ConnectButton />}
      </div>

      {flash && (
        <div
          role={flash.kind === "error" ? "alert" : "status"}
          className={
            flash.kind === "error"
              ? "rounded-lg border border-destructive/40 bg-destructive/10 px-4 py-3 text-sm text-destructive"
              : "rounded-lg border bg-muted px-4 py-3 text-sm"
          }
        >
          {flash.text}
        </div>
      )}

      {empty ? (
        <Card>
          <CardContent className="flex flex-col items-center gap-4 py-10 text-center">
            <FolderGit2 className="size-10 text-muted-foreground" />
            <div className="max-w-md space-y-1">
              <p className="font-medium">Aucun dépôt connecté</p>
              <p className="text-sm text-muted-foreground">
                Installez l&apos;application GitHub GitFacet sur votre compte ou votre organisation GitHub : chaque dépôt choisi
                devient clonable par les membres de cette organisation, filtré selon leurs droits.
              </p>
            </div>
            {admin ? (
              <ConnectButton />
            ) : (
              <p className="text-sm text-muted-foreground">Demandez à un administrateur de l&apos;organisation de connecter des dépôts.</p>
            )}
          </CardContent>
        </Card>
      ) : (
        view.installations.map((inst) => (
          <Card key={inst.installationId}>
            <CardHeader>
              <CardTitle className="flex flex-wrap items-center gap-2">
                <span className="font-mono">{inst.accountLogin}</span>
                <Badge variant="outline">{inst.accountType === "Organization" ? "Organisation GitHub" : "Compte personnel"}</Badge>
                {inst.status === "suspended" ? <Badge variant="destructive">Suspendue</Badge> : <Badge variant="secondary">Active</Badge>}
              </CardTitle>
              <CardDescription className="space-y-1">
                <span className="block">{inst.lastSyncError ? <span className="text-destructive">{inst.lastSyncError}</span> : since(inst.lastSyncedAt)}</span>
                <a href={inst.htmlUrl} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 hover:underline">
                  Gérer sur GitHub <ExternalLink className="size-3" />
                </a>
              </CardDescription>
              {admin && (
                <CardAction>
                  <InstallationActions installationId={inst.installationId} account={inst.accountLogin} />
                </CardAction>
              )}
            </CardHeader>
            <CardContent>
              {inst.repos.length === 0 ? (
                <p className="text-sm text-muted-foreground">Aucun dépôt dans cette installation.</p>
              ) : (
                <ul className="divide-y rounded-lg border">
                  {inst.repos.map((r) => (
                    <li key={r.id} className="flex items-center gap-3 px-3 py-2.5">
                      <div className="min-w-0 flex-1">
                        <Link href={`/repos/${r.githubRepo}`} className="block truncate font-mono text-sm font-medium hover:underline">
                          {r.githubRepo}
                        </Link>
                        <div className="mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
                          <span className="inline-flex items-center gap-1">
                            {r.private ? <Lock className="size-3" /> : <Globe className="size-3" />}
                            {r.private ? "Privé" : "Public"}
                          </span>
                          <span className="inline-flex items-center gap-1">
                            <GitBranch className="size-3" />
                            {r.defaultBranch}
                          </span>
                          {!r.enabled && <span>Non exposé</span>}
                        </div>
                      </div>
                      {admin && <RepoToggle repoId={r.id} enabled={r.enabled} name={r.githubRepo} />}
                    </li>
                  ))}
                </ul>
              )}
            </CardContent>
          </Card>
        ))
      )}
      {admin && !empty && (
        <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <Plus className="size-3" />
          L&apos;interrupteur décide si un dépôt est servi par GitFacet. Les droits fins restent dans les fichiers .permissions.
        </p>
      )}
    </main>
  );
}
