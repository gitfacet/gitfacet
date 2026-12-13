"use client";

import { useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { Bot, Check, Copy, ExternalLink, KeyRound, Loader2, Plus, Trash2, User } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";

export type PanelIdentity = {
  name: string;
  type: "user" | "service";
  admin: boolean;
  email?: string;
  bound: boolean;
  owner?: string;
  machineId?: string;
  machineRegistered?: boolean;
};

type Props = {
  repoId: string;
  repoName: string;
  directoryPath: string | null;
  identities: PanelIdentity[];
  me: string | null;
  superAdmin: boolean;
  cloneUrl: string;
};

const inputClass =
  "block h-8 rounded-lg border border-input bg-transparent px-2.5 text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30";

type Committed = { commitSha: string; commitUrl: string } | null;

async function post(url: string, body: unknown): Promise<{ ok: true; data: Record<string, unknown> } | { ok: false; message: string }> {
  try {
    const res = await fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
    const data = (await res.json().catch(() => ({}))) as Record<string, unknown>;
    if (res.ok) return { ok: true, data };
    return { ok: false, message: typeof data.message === "string" ? data.message : "That didn't work. Please try again." };
  } catch {
    return { ok: false, message: "Couldn't reach the server. Check your connection." };
  }
}

/**
 * People and service accounts of a repository's `.org/identities.yaml`. Every change is one commit
 * pushed to the repository's branch; super-admins of the directory make them. A service account's
 * owner (or a super-admin) creates short-lived tokens for it.
 */
export function IdentitiesPanel(props: Props) {
  const { repoId, identities, me, superAdmin } = props;
  const router = useRouter();
  const [, startTransition] = useTransition();
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [committed, setCommitted] = useState<Committed>(null);
  const [token, setToken] = useState<{ name: string; token: string; expiresAt: number } | null>(null);
  const base = `/api/org/repos/${encodeURIComponent(repoId)}/identities`;
  const people = identities.filter((i) => i.type === "user");

  async function change(key: string, body: Record<string, unknown>): Promise<boolean> {
    setBusy(key);
    setError(null);
    setCommitted(null);
    const r = await post(base, body);
    setBusy(null);
    if (!r.ok) {
      setError(r.message);
      return false;
    }
    setCommitted({ commitSha: String(r.data.commitSha), commitUrl: String(r.data.commitUrl) });
    startTransition(() => router.refresh());
    return true;
  }

  async function mint(name: string, seconds: number) {
    setBusy(`token:${name}`);
    setError(null);
    setToken(null);
    const r = await post(`${base}/token`, { name, seconds });
    setBusy(null);
    if (!r.ok) setError(r.message);
    else setToken({ name, token: String(r.data.token), expiresAt: Number(r.data.expiresAt) });
  }

  return (
    <div className="space-y-4">
      {props.directoryPath === ".org/users.yaml" && superAdmin && (
        <p className="rounded-lg border border-dashed px-3 py-2 text-xs text-muted-foreground">
          This repository still uses <code>.org/users.yaml</code>. Your first change here renames it to <code>.org/identities.yaml</code> in the same commit.
        </p>
      )}

      <ul className="divide-y rounded-lg border">
        {identities.length === 0 && <li className="px-3 py-2.5 text-sm text-muted-foreground">No identities yet.</li>}
        {identities.map((i) => {
          const canMint = i.type === "service" && i.machineRegistered !== false && (superAdmin || i.owner === me);
          return (
            <li key={i.name} className="flex flex-wrap items-center gap-3 px-3 py-2.5">
              <span className="flex size-8 items-center justify-center rounded-full bg-muted text-muted-foreground">
                {i.type === "service" ? <Bot className="size-4" /> : <User className="size-4" />}
              </span>
              <div className="min-w-0 flex-1">
                <p className="truncate font-mono text-sm">
                  {i.name}
                  {i.name === me && <span className="font-sans text-muted-foreground"> (you)</span>}
                </p>
                <p className="truncate text-xs text-muted-foreground">
                  {i.type === "service"
                    ? `Service account · ${i.owner ? `owned by ${i.owner}` : "no owner"}${i.machineId ? ` · ${i.machineId}` : ""}${i.machineRegistered === false ? " · unavailable for this repository" : ""}`
                    : `${i.email ?? "no email"} · ${i.bound ? "signed in" : "not signed in yet"}`}
                </p>
              </div>
              {i.admin && <Badge variant="secondary">Super-admin</Badge>}
              {i.type === "service" && <Badge variant="outline">Service</Badge>}
              {canMint && (
                <span className="flex gap-1">
                  <Button variant="outline" size="sm" disabled={!!busy} onClick={() => mint(i.name, 3600)}>
                    {busy === `token:${i.name}` ? <Loader2 className="animate-spin" /> : <KeyRound />}
                    Create token
                  </Button>
                  <Button variant="ghost" size="sm" disabled={!!busy} onClick={() => mint(i.name, 900)} title="Token valid 15 minutes">
                    15 min
                  </Button>
                </span>
              )}
              {superAdmin && i.name !== me && (
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={!!busy}
                  aria-label={`Remove ${i.name}`}
                  onClick={() => {
                    if (confirm(`Remove ${i.name} from ${props.repoName}? This commits to the repository${i.type === "service" ? " and deletes the machine at Clerk" : ""}.`))
                      void change(`remove:${i.name}`, { action: "remove", name: i.name });
                  }}
                >
                  {busy === `remove:${i.name}` ? <Loader2 className="animate-spin" /> : <Trash2 />}
                </Button>
              )}
            </li>
          );
        })}
      </ul>

      <div aria-live="polite" className="space-y-2 text-sm">
        {error && <p className="text-destructive">{error}</p>}
        {committed && (
          <p className="text-emerald-700 dark:text-emerald-400">
            Committed and pushed{" "}
            <a href={committed.commitUrl} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 font-mono underline">
              {committed.commitSha.slice(0, 7)} <ExternalLink className="size-3" />
            </a>
          </p>
        )}
        {token && <TokenBox {...token} cloneUrl={props.cloneUrl} onClose={() => setToken(null)} />}
      </div>

      {superAdmin && (
        <div className="grid gap-4 md:grid-cols-2">
          <AddPerson busy={busy === "add_user"} onSubmit={(b) => change("add_user", { action: "add_user", ...b })} />
          <AddService busy={busy === "add_service"} people={people.map((p) => p.name)} me={me} onSubmit={(b) => change("add_service", { action: "add_service", ...b })} />
        </div>
      )}
      {!superAdmin && (
        <p className="text-xs text-muted-foreground">Only super-admins of this repository (admin: true in its directory) can add or remove identities.</p>
      )}
    </div>
  );
}

function AddPerson({ busy, onSubmit }: { busy: boolean; onSubmit: (b: { name: string; email: string; admin: boolean }) => Promise<boolean> }) {
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [admin, setAdmin] = useState(false);
  return (
    <form
      className="space-y-2 rounded-lg border p-3"
      onSubmit={async (e) => {
        e.preventDefault();
        if (await onSubmit({ name, email, admin })) {
          setName("");
          setEmail("");
          setAdmin(false);
        }
      }}
    >
      <p className="text-sm font-medium">Add a person</p>
      <div className="flex flex-wrap gap-2">
        <input aria-label="Name" required value={name} onChange={(e) => setName(e.target.value.toLowerCase())} placeholder="alice" className={`${inputClass} w-32 font-mono`} />
        <input aria-label="Email" required type="email" value={email} onChange={(e) => setEmail(e.target.value)} placeholder="alice@acme.io" className={`${inputClass} min-w-0 flex-1`} />
      </div>
      <label className="flex items-center gap-2 text-xs text-muted-foreground">
        <input type="checkbox" checked={admin} onChange={(e) => setAdmin(e.target.checked)} /> Super-admin (every right, edits .org/)
      </label>
      <Button type="submit" size="sm" disabled={busy || !name || !email}>
        {busy ? <Loader2 className="animate-spin" /> : <Plus />}
        Add and commit
      </Button>
    </form>
  );
}

function AddService({
  busy,
  people,
  me,
  onSubmit,
}: {
  busy: boolean;
  people: string[];
  me: string | null;
  onSubmit: (b: { name: string; owner?: string }) => Promise<boolean>;
}) {
  const [suffix, setSuffix] = useState("");
  const [owner, setOwner] = useState(me && people.includes(me) ? me : "");
  return (
    <form
      className="space-y-2 rounded-lg border p-3"
      onSubmit={async (e) => {
        e.preventDefault();
        if (await onSubmit({ name: `agent-${suffix}`, ...(owner ? { owner } : {}) })) setSuffix("");
      }}
    >
      <p className="text-sm font-medium">Add a service account</p>
      <div className="flex flex-wrap items-center gap-2">
        <span className="flex items-center rounded-lg border border-input font-mono text-sm">
          <span className="pl-2.5 text-muted-foreground">agent-</span>
          <input
            aria-label="Service account name"
            required
            value={suffix}
            onChange={(e) => setSuffix(e.target.value.toLowerCase())}
            placeholder="ci"
            className="h-8 w-28 bg-transparent pr-2.5 outline-none"
          />
        </span>
        <select aria-label="Owner" value={owner} onChange={(e) => setOwner(e.target.value)} className={inputClass}>
          <option value="">no owner (super-admins only)</option>
          {people.map((p) => (
            <option key={p} value={p}>
              owner: {p}
            </option>
          ))}
        </select>
      </div>
      <p className="text-xs text-muted-foreground">
        Creates a Clerk machine for it. It gets only the folders you grant it by name: never @all, never Full access. Its owner, if any, can
        create tokens for it too.
      </p>
      <Button type="submit" size="sm" disabled={busy || !suffix}>
        {busy ? <Loader2 className="animate-spin" /> : <Plus />}
        Create and commit
      </Button>
    </form>
  );
}

function TokenBox({ name, token, expiresAt, cloneUrl, onClose }: { name: string; token: string; expiresAt: number; cloneUrl: string; onClose: () => void }) {
  const [copied, setCopied] = useState(false);
  const until = new Date(expiresAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return (
    <div className="space-y-2 rounded-lg border bg-muted/40 p-3">
      <p className="font-medium">
        Token for <span className="font-mono">{name}</span>, valid until {until}
      </p>
      <p className="text-xs text-muted-foreground">Copy it now: it isn&apos;t shown again. Anyone holding it acts as {name} until it expires.</p>
      <textarea readOnly value={token} rows={3} className="w-full resize-none rounded-lg border bg-background p-2 font-mono text-xs" onFocus={(e) => e.currentTarget.select()} />
      <pre className="overflow-x-auto rounded-lg bg-background p-2 text-xs">{`GITFACET_TOKEN=<token>\ngit -c http.extraHeader="Authorization: Basic $(printf '%s:%s' ${name} "$GITFACET_TOKEN" | base64 | tr -d '\\n')" clone ${cloneUrl}`}</pre>
      <div className="flex gap-2">
        <Button
          size="sm"
          variant="outline"
          onClick={async () => {
            await navigator.clipboard.writeText(token);
            setCopied(true);
          }}
        >
          {copied ? <Check /> : <Copy />}
          {copied ? "Copied" : "Copy token"}
        </Button>
        <Button size="sm" variant="ghost" onClick={onClose}>
          Done
        </Button>
      </div>
    </div>
  );
}
