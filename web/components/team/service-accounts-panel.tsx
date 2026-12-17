"use client";

import { useEffect, useState } from "react";
import { Bot, Check, Copy, Loader2, Plus, Trash2 } from "lucide-react";
import { ReviewCommit } from "@/components/commit-dialog";
import { Button } from "@/components/ui/button";
import { identitiesUrl, inputClass, useLanded } from "./identity-changes";
import { RemovalDialog } from "./removal-dialog";

export type ServiceAccount = { name: string; owner?: string; machineId?: string; registered: boolean };

type Props = {
  repoId: string;
  repoName: string;
  accounts: ServiceAccount[];
  me: string | null;
  superAdmin: boolean;
  cloneUrl: string;
};

/**
 * Service accounts of a repository's `.org/identities.yaml`. Repository admins of the directory remove
 * them, one commit each. An account's owner (or a repository admin) creates client secrets for it,
 * that CI jobs and agents exchange for short-lived tokens.
 */
export function ServiceAccountsPanel({ repoId, repoName, accounts, me, superAdmin, cloneUrl }: Props) {
  const { landed, status } = useLanded();
  const [removing, setRemoving] = useState<string | null>(null);

  return (
    <div className="space-y-4">
      <ul className="space-y-6">
        {accounts.length === 0 && <li className="text-sm text-muted-foreground">No service accounts yet.</li>}
        {accounts.map((a) => {
          const canManage = a.registered && (superAdmin || a.owner === me);
          return (
            <li key={a.name} className="flex flex-wrap items-center gap-3">
              <span className="flex size-8 items-center justify-center rounded-full bg-muted text-muted-foreground">
                <Bot className="size-4" />
              </span>
              <div className="min-w-0 flex-1">
                <p className="truncate font-mono text-sm">{a.name}</p>
                <p className="truncate text-xs text-muted-foreground">
                  {a.owner ? `Owned by ${a.owner}` : "No owner"}
                  {a.machineId && ` · ${a.machineId}`}
                  {!a.registered && " · unavailable for this repository"}
                </p>
              </div>
              {superAdmin && (
                <Button
                  variant="ghost"
                  size="sm"
                  aria-label={`Remove ${a.name}`}
                  onClick={() => setRemoving(a.name)}
                >
                  <Trash2 />
                </Button>
              )}
              {canManage && <ClientSecrets account={a.name} base={identitiesUrl(repoId)} cloneUrl={cloneUrl} />}
            </li>
          );
        })}
      </ul>
      {status}
      {removing && <RemovalDialog repoId={repoId} repoName={repoName} name={removing} onClose={() => setRemoving(null)} onCommitted={landed} />}
    </div>
  );
}

export type AddServiceRepo = {
  id: string;
  name: string;
  /** Names of the people in the directory, who can own a service account. */
  people: string[];
  me: string | null;
};

/** Creates a service account in one of `repos`, those the reader is a repository admin of. */
export function AddServiceAccount({ repos }: { repos: AddServiceRepo[] }) {
  const { landed, status } = useLanded();
  const [reviewing, setReviewing] = useState(false);
  const [suffix, setSuffix] = useState("");
  const [repoId, setRepoId] = useState(repos[0].id);
  /** `null` until chosen: the reader, by their name in the selected repository. */
  const [picked, setPicked] = useState<string | null>(null);
  const repo = repos.find((r) => r.id === repoId) ?? repos[0];
  const owner = picked ?? (repo.me && repo.people.includes(repo.me) ? repo.me : "");
  return (
    <form
      className="space-y-3"
      onSubmit={(e) => {
        e.preventDefault();
        setReviewing(true);
      }}
    >
      <div className="flex flex-wrap items-end gap-3">
        <label className="space-y-1 text-sm">
          <span className="block font-medium">Name</span>
          <span className="flex h-8 items-center rounded-lg border border-input font-mono text-sm">
            <span className="pl-2.5 text-muted-foreground">agent-</span>
            <input required value={suffix} onChange={(e) => setSuffix(e.target.value.toLowerCase())} placeholder="ci" className="w-28 bg-transparent pr-2.5 outline-none" />
          </span>
        </label>
        <label className="space-y-1 text-sm">
          <span className="block font-medium">Repository</span>
          {repos.length > 1 ? (
            <select
              value={repo.id}
              onChange={(e) => {
                setRepoId(e.target.value);
                setPicked(null); // owners are people of the selected repository
              }}
              className={`${inputClass} max-w-full font-mono`}
            >
              {repos.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.name}
                </option>
              ))}
            </select>
          ) : (
            <span className="flex h-8 items-center font-mono">{repo.name}</span>
          )}
        </label>
        <label className="space-y-1 text-sm">
          <span className="block font-medium">Owner</span>
          <select value={owner} onChange={(e) => setPicked(e.target.value)} className={inputClass}>
            <option value="">No owner (repository admins only)</option>
            {repo.people.map((p) => (
              <option key={p} value={p}>
                {p}
              </option>
            ))}
          </select>
        </label>
        <Button type="submit" disabled={!suffix}>
          <Plus />
          Create
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">
        It follows the same folder, group, and @all grants as any member, capped at Write (never Full access). Its owner, if any, can create client secrets for it too.
      </p>
      {status}
      {reviewing && (
        <ReviewCommit
          title={
            <>
              Create <span className="font-mono">agent-{suffix}</span> in <span className="font-mono">{repo.name}</span>
            </>
          }
          url={identitiesUrl(repo.id)}
          body={{ action: "add_service", name: `agent-${suffix}`, ...(owner ? { owner } : {}) }}
          note="Its ID (sub) is made when you commit."
          onClose={() => setReviewing(false)}
          onCommitted={(commit) => {
            setReviewing(false);
            setSuffix("");
            landed(commit);
          }}
        />
      )}
    </form>
  );
}

/** Same limit as the server (lib/client-credentials.ts), which enforces it. */
const MAX_SECRETS = 5;

type SecretInfo = { id: string; name: string; createdBy: string; createdAt: string; lastUsedAt: string | null };

const day = (iso: string) => new Date(iso).toLocaleDateString([], { year: "numeric", month: "short", day: "numeric" });

/**
 * Client ID and secrets of one service account. A secret is shown once, right after it is created;
 * the server only keeps its hash. CI jobs and agents exchange it for short-lived tokens with gfct.
 */
function ClientSecrets({ account, base, cloneUrl }: { account: string; base: string; cloneUrl: string }) {
  const url = `${base}/${encodeURIComponent(account)}/secrets`;
  const [state, setState] = useState<{ clientId: string; secrets: SecretInfo[] } | { error: string } | null>(null);
  /** Name of the secret being added, `null` while the form is closed. */
  const [name, setName] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [fresh, setFresh] = useState<{ clientId: string; secret: string; name: string } | null>(null);
  /** Secret whose revocation is waiting for a second click. */
  const [confirming, setConfirming] = useState<string | null>(null);
  let gateway = cloneUrl;
  try {
    gateway = new URL(cloneUrl).origin;
  } catch {}

  async function call(method: "GET" | "POST" | "DELETE", body?: unknown) {
    try {
      const res = await fetch(url, { method, headers: body ? { "Content-Type": "application/json" } : undefined, body: body ? JSON.stringify(body) : undefined });
      const data = (await res.json().catch(() => ({}))) as Record<string, unknown>;
      return res.ok ? { ok: true as const, data } : { ok: false as const, message: typeof data.message === "string" ? data.message : "That didn't work. Please try again." };
    } catch {
      return { ok: false as const, message: "Couldn't reach the server. Check your connection." };
    }
  }

  /** `created`: a secret just made, kept in the list even if the refresh doesn't show it yet. */
  async function load(created?: SecretInfo) {
    const r = await call("GET");
    if (!r.ok) return setState({ error: r.message });
    const secrets = r.data.secrets as SecretInfo[];
    setState({ clientId: String(r.data.clientId), secrets: created && !secrets.some((x) => x.id === created.id) ? [...secrets, created] : secrets });
  }

  useEffect(() => {
    void load();
    // Loaded once when the account shows; later refreshes follow create and revoke.
  }, [url]);

  return (
    <div className="basis-full space-y-3 rounded-lg border bg-muted/30 p-3 text-sm">
      {!state && (
        <p className="flex items-center gap-2 text-muted-foreground">
          <Loader2 className="size-4 animate-spin" /> Loading…
        </p>
      )}
      {state && "error" in state && <p className="text-destructive">{state.error}</p>}
      {state && "clientId" in state && (
        <>
          <div className="space-y-1">
            <p className="text-xs text-muted-foreground">Client ID (public)</p>
            <p className="font-mono text-xs">{state.clientId}</p>
          </div>
          <div className="flex items-center justify-between gap-2">
            <p className="text-xs text-muted-foreground">Client secrets</p>
            {name === null && (
              <Button
                variant="outline"
                size="sm"
                disabled={!!busy || state.secrets.length >= MAX_SECRETS}
                title={state.secrets.length >= MAX_SECRETS ? `At most ${MAX_SECRETS} secrets: revoke one first` : undefined}
                onClick={() => {
                  setError(null);
                  setFresh(null);
                  setName("");
                }}
              >
                <Plus />
                Add a secret
              </Button>
            )}
          </div>
          <ul className="divide-y rounded-lg border bg-background">
            {state.secrets.length === 0 && !fresh && <li className="px-3 py-2 text-xs text-muted-foreground">No secrets yet.</li>}
            {state.secrets.map((s) => (
              <li key={s.id} className="flex flex-wrap items-center gap-2 px-3 py-2">
                <div className="min-w-0 flex-1">
                  <p className="truncate font-medium">{s.name}</p>
                  <p className="truncate text-xs text-muted-foreground">
                    Created by {s.createdBy} on {day(s.createdAt)} · {s.lastUsedAt ? `last used ${day(s.lastUsedAt)}` : "never used"}
                  </p>
                </div>
                {confirming === s.id ? (
                  <div role="group" aria-label={`Confirm revoking ${s.name}`} className="flex basis-full flex-wrap items-center justify-end gap-2 sm:basis-auto">
                    <span className="text-xs text-muted-foreground">Jobs using it can&apos;t get new tokens; issued tokens last until they expire.</span>
                    <Button variant="ghost" size="sm" disabled={!!busy} onClick={() => setConfirming(null)}>
                      Cancel
                    </Button>
                    <Button
                      variant="destructive"
                      size="sm"
                      disabled={!!busy}
                      onClick={async () => {
                        setBusy(`revoke:${s.id}`);
                        setError(null);
                        const r = await call("DELETE", { secretId: s.id });
                        setBusy(null);
                        setConfirming(null);
                        if (!r.ok) setError(r.message);
                        else await load();
                      }}
                    >
                      {busy === `revoke:${s.id}` ? <Loader2 className="animate-spin" /> : <Trash2 />}
                      Revoke {s.name}
                    </Button>
                  </div>
                ) : (
                  <Button variant="ghost" size="sm" disabled={!!busy} onClick={() => setConfirming(s.id)}>
                    <Trash2 />
                    Revoke
                  </Button>
                )}
              </li>
            ))}
          </ul>
          {name !== null && (
            <form
              className="flex flex-wrap items-center gap-2"
              onSubmit={async (e) => {
                e.preventDefault();
                setBusy("create");
                setError(null);
                const r = await call("POST", { name });
                setBusy(null);
                if (!r.ok) return setError(r.message);
                setFresh({ clientId: String(r.data.clientId), secret: String(r.data.secret), name });
                setName(null);
                // Listed at once from the answer, then with a fresh list that keeps it.
                const info = r.data.info as SecretInfo | undefined;
                if (info) setState((cur) => (cur && "secrets" in cur && !cur.secrets.some((x) => x.id === info.id) ? { ...cur, secrets: [...cur.secrets, info] } : cur));
                await load(info);
              }}
            >
              <input
                autoFocus
                aria-label="Secret name"
                required
                maxLength={80}
                value={name}
                onChange={(e) => setName(e.target.value)}
                onKeyDown={(e) => e.key === "Escape" && setName(null)}
                placeholder="Name, e.g. github-actions"
                className={`${inputClass} min-w-0 flex-1 bg-background`}
              />
              <Button type="button" variant="ghost" size="sm" disabled={busy === "create"} onClick={() => setName(null)}>
                Cancel
              </Button>
              <Button type="submit" size="sm" disabled={!!busy || !name.trim()}>
                {busy === "create" && <Loader2 className="animate-spin" />}
                Create
              </Button>
              <p className="basis-full text-xs text-muted-foreground">Use one per job, so you can revoke one without the others.</p>
            </form>
          )}
        </>
      )}
      {error && <p className="text-destructive">{error}</p>}
      {fresh && <SecretBox {...fresh} gateway={gateway} cloneUrl={cloneUrl} onClose={() => setFresh(null)} />}
    </div>
  );
}

function SecretBox({ clientId, secret, name, gateway, cloneUrl, onClose }: { clientId: string; secret: string; name: string; gateway: string; cloneUrl: string; onClose: () => void }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="space-y-2 rounded-lg border bg-background p-3">
      <p className="font-medium">
        Secret <span className="font-mono">{name}</span>
      </p>
      <p className="text-xs text-muted-foreground">
        Copy it now: it isn&apos;t shown again. Store it in your CI&apos;s secrets as <code>GITFACET_CLIENT_SECRET</code>.
      </p>
      <textarea readOnly value={secret} rows={2} className="w-full resize-none rounded-lg border bg-muted/40 p-2 font-mono text-xs" onFocus={(e) => e.currentTarget.select()} />
      <pre className="overflow-x-auto rounded-lg bg-muted/40 p-2 text-xs">{`# In CI: GITFACET_CLIENT_SECRET comes from the CI's secret store
curl -fsSL https://gitfacet.com/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
export GITFACET_CLIENT_ID=${clientId}
gfct auth login --url ${gateway}
git clone ${cloneUrl}`}</pre>
      <div className="flex gap-2">
        <Button
          size="sm"
          variant="outline"
          onClick={async () => {
            await navigator.clipboard.writeText(secret);
            setCopied(true);
          }}
        >
          {copied ? <Check /> : <Copy />}
          {copied ? "Copied" : "Copy secret"}
        </Button>
        <Button size="sm" variant="ghost" onClick={onClose}>
          Done
        </Button>
      </div>
    </div>
  );
}
