"use client";

import { useEffect, useState } from "react";
import { Dialog } from "@base-ui/react/dialog";
import { GitCommitHorizontal, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { RemovalPreview } from "@/lib/identity-removal";
import type { DiffLine } from "@/lib/line-diff";
import { identitiesUrl, post } from "./identity-changes";

type Props = {
  repoId: string;
  repoName: string;
  name: string;
  onClose: () => void;
  onCommitted: (commit: { commitSha: string; commitUrl: string }) => void;
};

/**
 * Removes someone from a repository: shows what the commit changes, then commits exactly that. If the
 * repository moved in a way that changes the result, the new diff is shown and nothing is written.
 */
export function RemovalDialog({ repoId, repoName, name, onClose, onCommitted }: Props) {
  const [preview, setPreview] = useState<RemovalPreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const base = identitiesUrl(repoId);

  async function load() {
    const r = await post(`${base}/removal`, { name });
    if (r.ok) setPreview(r.data as unknown as RemovalPreview);
    else setError(r.message);
  }

  useEffect(() => {
    void load();
    // Loaded once: the pop-up is mounted for one person of one repository.
  }, [base, name]);

  async function commit() {
    if (!preview) return;
    setBusy(true);
    setError(null);
    const r = await post(base, { action: "remove", name, digest: preview.digest });
    if (r.ok) {
      onCommitted({ commitSha: String(r.data.commitSha), commitUrl: String(r.data.commitUrl) });
      return onClose();
    }
    setError(r.message);
    if (r.error === "changed") {
      setPreview(null);
      await load();
    }
    setBusy(false);
  }

  return (
    <Dialog.Root open onOpenChange={(open) => !open && !busy && onClose()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/40" />
        <Dialog.Popup className="fixed top-1/2 left-1/2 z-50 flex max-h-[calc(100dvh-2rem)] w-[calc(100vw-2rem)] max-w-2xl -translate-x-1/2 -translate-y-1/2 flex-col rounded-xl border bg-background text-sm shadow-lg outline-none">
          <div className="space-y-1 border-b p-4">
            <Dialog.Title className="text-base font-medium">
              Remove <span className="font-mono">{name}</span> from <span className="font-mono">{repoName}</span>?
            </Dialog.Title>
            <Dialog.Description className="text-muted-foreground">Review the changes, then commit them. Nothing is written until you do.</Dialog.Description>
          </div>
          <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
            {preview ? (
              <>
                <Summary {...preview.summary} />
                <Files files={preview.files} />
              </>
            ) : (
              !error && (
                <p className="flex items-center gap-2 text-muted-foreground">
                  <Loader2 className="size-4 animate-spin" /> Looking for everything that names {name}…
                </p>
              )
            )}
          </div>
          <div className="space-y-3 border-t p-4">
            {error && (
              <p role="alert" className="text-destructive">
                {error}
              </p>
            )}
            <div className="flex flex-wrap justify-end gap-2">
              <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
                Cancel
              </Button>
              <Button variant="destructive" size="sm" disabled={busy || !preview} onClick={() => void commit()}>
                {busy ? <Loader2 className="animate-spin" /> : <GitCommitHorizontal />}
                Commit and push
              </Button>
            </div>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

const folder = (path: string) => `${path}/`; // the root shows as "/"

function Names({ items }: { items: string[] }) {
  return items.map((item, i) => (
    <span key={item}>
      {i > 0 && ", "}
      <span className="font-mono">{item}</span>
    </span>
  ));
}

/** The diff in words: what they lose, and what it leaves behind. */
function Summary({ name, service, groups, emptied, folders, services, closed }: RemovalPreview["summary"]) {
  return (
    <ul className="list-disc space-y-1 pl-5">
      <li>
        {service ? "Deletes the service account and revokes its client secrets. Its jobs can no longer clone or push." : "They can no longer clone, push or read this repository through GitFacet."}
      </li>
      {groups.length > 0 && (
        <li>
          Leaves {groups.length === 1 ? "the group" : "the groups"} <Names items={groups.map((g) => `@${g}`)} />.
        </li>
      )}
      {folders.length > 0 && (
        <li>
          Loses the access given by name on <Names items={folders.map(folder)} />.
        </li>
      )}
      {emptied.length > 0 && (
        <li className="text-amber-700 dark:text-amber-400">
          Nobody is left in <Names items={emptied.map((g) => `@${g}`)} />: folders only open to {emptied.length === 1 ? "that group" : "those groups"} close for everyone but super-admins.
        </li>
      )}
      {closed.length > 0 && (
        <li className="text-amber-700 dark:text-amber-400">
          Nobody else has access to <Names items={closed.map(folder)} />: only super-admins will. The files stay there.
        </li>
      )}
      {services.length > 0 && (
        <li className="text-amber-700 dark:text-amber-400">
          <Names items={services} /> {services.length === 1 ? "keeps" : "keep"} working without an owner: only super-admins can manage {services.length === 1 ? "it" : "them"}.
        </li>
      )}
      {!service && (
        <li className="text-muted-foreground">
          Not changed: copies {name} already cloned, their place in the workspace, and other repositories.
        </li>
      )}
    </ul>
  );
}

function Files({ files }: { files: RemovalPreview["files"] }) {
  return (
    <section className="space-y-2" aria-label="Changed files">
      <p className="text-xs text-muted-foreground">
        One commit, {files.length} {files.length === 1 ? "file" : "files"}
      </p>
      {files.map((f) => (
        <div key={f.path} className="overflow-hidden rounded-lg border">
          <p className="border-b bg-muted/40 px-3 py-1.5 font-mono text-xs break-all">{f.from ? `${f.from} → ${f.path}` : f.path}</p>
          <div className="overflow-x-auto">
            <div className="w-fit min-w-full py-1 font-mono text-xs leading-5">
              {f.lines.map((l, i) => (
                <Line key={i} {...l} />
              ))}
            </div>
          </div>
        </div>
      ))}
    </section>
  );
}

function Line({ kind, text }: DiffLine) {
  if (kind === "gap") return <div className="px-3 text-muted-foreground select-none">⋯</div>;
  const tone = kind === "del" ? "bg-red-500/10 text-red-800 dark:text-red-300" : kind === "add" ? "bg-emerald-500/10 text-emerald-800 dark:text-emerald-300" : "text-muted-foreground";
  return (
    <div className={`px-3 whitespace-pre ${tone}`}>
      <span className="inline-block w-4 select-none">{kind === "del" ? "-" : kind === "add" ? "+" : ""}</span>
      {text}
    </div>
  );
}
