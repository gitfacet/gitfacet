"use client";

import { useEffect, useMemo, useState } from "react";
import { useRouter } from "next/navigation";
import { Dialog } from "@base-ui/react/dialog";
import { AlertTriangle, Loader2, Unlink } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { InstallationDetachImpact } from "@/lib/store";

type ImpactResponse = InstallationDetachImpact & {
  repoCount: number;
  serviceAccountCount: number;
  secretCount: number;
};

type DetachInstallationDialogProps = {
  installationId: number;
  account: string;
  open: boolean;
  onClose: () => void;
};

const plural = (count: number, singular: string, pluralForm = `${singular}s`) => (count === 1 ? singular : pluralForm);

export function DetachInstallationDialog({ installationId, account, open, onClose }: DetachInstallationDialogProps) {
  const router = useRouter();
  const [impact, setImpact] = useState<ImpactResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    const controller = new AbortController();
    setImpact(null);
    setError(null);
    setBusy(false);
    setLoading(true);
    void fetch(`/api/org/installations/${installationId}`, { signal: controller.signal })
      .then(async (response) => {
        const data = (await response.json().catch(() => null)) as (ImpactResponse & { error?: string }) | null;
        if (!response.ok || !data || data.error) throw new Error(data?.error === "not_found" ? "This installation is no longer available. Reload the page." : "Couldn't load the detach impact. Please try again.");
        setImpact(data);
      })
      .catch((reason: unknown) => {
        if ((reason as { name?: string })?.name !== "AbortError") setError(reason instanceof Error ? reason.message : "Couldn't load the detach impact. Please try again.");
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [installationId, open]);

  const groupedAccounts = useMemo(() => {
    const groups = new Map<string, InstallationDetachImpact["serviceAccounts"]>();
    for (const serviceAccount of impact?.serviceAccounts ?? []) {
      const list = groups.get(serviceAccount.githubRepo) ?? [];
      list.push(serviceAccount);
      groups.set(serviceAccount.githubRepo, list);
    }
    return [...groups.entries()];
  }, [impact]);

  async function disconnect() {
    if (!impact || busy) return;
    setBusy(true);
    setError(null);
    try {
      const response = await fetch(`/api/org/installations/${installationId}`, { method: "DELETE" });
      const data = (await response.json().catch(() => null)) as { error?: string } | null;
      if (!response.ok) throw new Error(data?.error === "not_found" ? "This installation is no longer available. Reload the page." : "Couldn't disconnect this installation. Please try again.");
      setBusy(false);
      onClose();
      router.refresh();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : "Couldn't disconnect this installation. Please try again.");
      setBusy(false);
    }
  }

  return (
    <Dialog.Root open={open} onOpenChange={(nextOpen) => !nextOpen && !busy && onClose()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/40" />
        <Dialog.Popup className="fixed top-1/2 left-1/2 z-50 flex max-h-[calc(100dvh-2rem)] w-[calc(100vw-2rem)] max-w-2xl -translate-x-1/2 -translate-y-1/2 flex-col rounded-xl border bg-background text-sm shadow-lg outline-none">
          <div className="space-y-1 border-b p-4">
            <Dialog.Title className="text-base font-medium">Disconnect {account}?</Dialog.Title>
            <Dialog.Description className="text-muted-foreground">
              Review everything that will be deleted before disconnecting this GitHub App installation.
            </Dialog.Description>
          </div>

          <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
            {loading && (
              <p role="status" className="flex items-center gap-2 text-muted-foreground">
                <Loader2 className="size-4 animate-spin" /> Loading detach impact…
              </p>
            )}
            {error && (
              <p role="alert" className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-destructive">
                {error}
              </p>
            )}
            {impact && (
              <>
                <div className="space-y-2 rounded-lg border bg-muted/30 px-3 py-3">
                  <p className="font-medium">Immediate effect</p>
                  {!!impact.backupCount && (
                    <p className="text-amber-700">This stops {impact.backupCount} automatic GitHub {impact.backupCount === 1 ? "backup" : "backups"}. Existing copies and GitFacet originals remain in place.</p>
                  )}
                  <p className="text-muted-foreground">
                    GitFacet removes this installation, its repository registrations, service account bindings, and client secrets immediately. GitHub repository files and <code className="font-mono">.org/identities.yaml</code> are not modified. The GitHub App remains installed on GitHub until you uninstall it there.
                  </p>
                </div>

                <section className="space-y-2" aria-labelledby="detach-repositories-title">
                  <h3 id="detach-repositories-title" className="font-medium">
                    Connected repositories ({impact.repoCount})
                  </h3>
                  {impact.repos.length ? (
                    <ul className="list-disc space-y-1 pl-5 font-mono text-sm">
                      {impact.repos.map((repo) => <li key={repo.id}>{repo.githubRepo}</li>)}
                    </ul>
                  ) : (
                    <p className="text-muted-foreground">No connected repositories.</p>
                  )}
                </section>

                {impact.serviceAccounts.length > 0 ? (
                  <section className="space-y-3 rounded-lg border border-amber-500/50 bg-amber-500/10 px-3 py-3" aria-labelledby="detach-service-accounts-title">
                    <div className="flex items-start gap-2 text-amber-950 dark:text-amber-100">
                      <AlertTriangle className="mt-0.5 size-4 shrink-0" />
                      <div className="space-y-1">
                        <h3 id="detach-service-accounts-title" className="font-medium">Service accounts and client secrets will be deleted</h3>
                        <p>
                          {impact.serviceAccountCount} {plural(impact.serviceAccountCount, "service account")} and {impact.secretCount} {plural(impact.secretCount, "client secret")} will be permanently revoked and deleted. CI jobs and agents using them will lose access immediately and must be provisioned new credentials if reconnected.
                        </p>
                      </div>
                    </div>
                    <div className="space-y-3 border-t border-amber-500/30 pt-3">
                      {groupedAccounts.map(([repo, accounts]) => (
                        <div key={repo} className="space-y-2">
                          <h4 className="font-mono font-medium">{repo}</h4>
                          <ul className="space-y-2 pl-3">
                            {accounts.map((serviceAccount) => (
                              <li key={serviceAccount.machineId} className="space-y-1">
                                <p><span className="font-medium">Client ID</span> <code className="font-mono">{serviceAccount.clientId}</code></p>
                                <p><span className="font-medium">Machine ID</span> <code className="font-mono">{serviceAccount.machineId}</code></p>
                                <p><span className="font-medium">Secrets</span> {serviceAccount.secrets.length ? serviceAccount.secrets.map((secret) => secret.name).join(", ") : "No active secrets"}</p>
                              </li>
                            ))}
                          </ul>
                        </div>
                      ))}
                    </div>
                  </section>
                ) : (
                  <p className="rounded-lg border bg-muted/30 px-3 py-3 text-muted-foreground">No service accounts or client secrets are attached to this installation.</p>
                )}
              </>
            )}
          </div>

          <div className="space-y-3 border-t p-4">
            <div className="flex flex-wrap items-center justify-end gap-2">
              <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>Cancel</Button>
              <Button variant="destructive" size="sm" disabled={busy || loading || !impact} onClick={() => void disconnect()}>
                {busy ? <Loader2 className="animate-spin" /> : <Unlink />}
                {busy ? `Disconnecting ${account}…` : `Disconnect ${account}`}
              </Button>
            </div>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
