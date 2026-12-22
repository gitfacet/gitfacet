"use client";

import { useEffect, useState } from "react";
import { CopyCommand } from "@/components/dashboard/copy-command";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";

type Runner = {
  id: string; name: string; ephemeral: boolean; last_seen_at: string | null;
  encryption_public_key_b64: string | null; opens_secrets: boolean;
};
type Pool = { id: string; name: string; labels: string[]; encryption_key_id: string | null; runners: Runner[] };
type Token = { registration_token: string; ephemeral_only: boolean; expires_at: string };

const API = "/api/org/workspace/runner-pools";
const errors: Record<string, string> = {
  invalid_request: "Use lowercase letters, digits, dots, dashes or underscores for the name and labels. Labels cannot start with “managed:”.",
  name_taken: "A pool with this name already exists.",
  not_found: "This pool or runner no longer exists. Reload the page.",
  not_admin: "Only workspace admins can manage runners.",
  bad_origin: "Request refused. Reload Workspace Settings and try again.",
  ci_job_oidc_not_configured: "External runners are not enabled on this server: it has no signing key for job identities.",
};
const failed = "Could not load or save runner pools. Try again.";

async function call(path = "", method = "GET", body?: unknown) {
  const response = await fetch(`${API}${path}`, {
    method,
    ...(body === undefined ? {} : { headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) }),
  });
  const data = await response.json();
  if (!response.ok) throw new Error(errors[data.error] ?? failed);
  return data;
}

export function RunnerPools() {
  const [pools, setPools] = useState<Pool[] | null>(null);
  const [token, setToken] = useState<(Token & { poolId: string }) | null>(null);
  const [name, setName] = useState("");
  const [labels, setLabels] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function run(action: () => Promise<unknown>) {
    setBusy(true);
    setError("");
    try {
      await action();
      setPools((await call()).pools);
    } catch (cause) {
      setError(cause instanceof Error && Object.values(errors).includes(cause.message) ? cause.message : failed);
    } finally { setBusy(false); }
  }
  useEffect(() => {
    let live = true;
    call().then((data) => { if (live) setPools(data.pools); }, () => { if (live) setError(failed); });
    return () => { live = false; };
  }, []);

  const create = () => run(async () => {
    const created = await call("", "POST", { name: name.trim(), labels: labels.split(/[\s,]+/).filter(Boolean) });
    setToken({ ...created, poolId: created.pool.id });
    setName("");
    setLabels("");
  });
  const mint = (poolId: string, ephemeral_only: boolean) => run(async () => setToken({ ...await call(`/${poolId}/tokens`, "POST", { ephemeral_only }), poolId }));

  return (
    <div className="space-y-6 text-sm">
      <p className="text-muted-foreground">
        Run jobs on your own machines. A job goes to the oldest pool that has all the labels in its <code>runs_on</code>.
        GitFacet stores the secrets of a pool encrypted for its runners, and cannot read them.
      </p>
      {pools === null && !error && <p role="status">Loading runner pools…</p>}
      {pools?.length === 0 && <p>No runner pools yet.</p>}
      {pools?.map((pool) => (
        <section key={pool.id} aria-label={`Runner pool ${pool.name}`} className="space-y-3 rounded-lg border p-4">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="font-medium">{pool.name}</h3>
            {pool.labels.map((label) => <Badge key={label} variant="outline">{label}</Badge>)}
            <span className="flex-1" />
            <Button variant="outline" size="sm" disabled={busy} onClick={() => void mint(pool.id, false)}>Add runner</Button>
            <Button variant="outline" size="sm" disabled={busy} onClick={() => void mint(pool.id, true)}>Add one-job runner</Button>
            <Button variant="ghost" size="sm" disabled={busy} onClick={() => {
              if (confirm(`Delete pool ${pool.name}? Its runners are revoked, its waiting jobs cancelled and its secrets deleted.`)) {
                void run(async () => { await call(`/${pool.id}`, "DELETE"); setToken((current) => current?.poolId === pool.id ? null : current); });
              }
            }}>Delete pool</Button>
          </div>
          {token?.poolId === pool.id && <RegisterCommand token={token} />}
          {!pool.encryption_key_id && (
            <p className="text-muted-foreground">No encryption key yet: jobs with secrets start working once a runner that is not limited to one job registers.</p>
          )}
          {pool.runners.length === 0 ? <p className="text-muted-foreground">No runners registered.</p> : (
            <ul className="divide-y">
              {pool.runners.map((runner) => (
                <li key={runner.id} className="flex flex-wrap items-center gap-2 py-2">
                  <span className="font-mono">{runner.name}</span>
                  {runner.ephemeral && <Badge variant="outline">one job</Badge>}
                  {pool.encryption_key_id && !runner.opens_secrets && <Badge variant="outline">no secrets</Badge>}
                  <span className="flex-1 text-xs text-muted-foreground">
                    {runner.last_seen_at ? `Last seen ${new Date(runner.last_seen_at).toLocaleString("en-US")}` : "Never seen"}
                  </span>
                  {!runner.ephemeral && !runner.opens_secrets && runner.encryption_public_key_b64 && (
                    <Button variant="ghost" size="sm" disabled={busy} onClick={() => {
                      if (confirm(`Encrypt the pool's secrets for ${runner.name}? Secrets already stored for this pool are deleted: deposit them again.`)) {
                        void run(() => call(`/${pool.id}`, "PATCH", { encryption_public_key_b64: runner.encryption_public_key_b64 }));
                      }
                    }}>Use for secrets</Button>
                  )}
                  <Button variant="ghost" size="sm" disabled={busy} aria-label={`Revoke ${runner.name}`} onClick={() => {
                    if (confirm(`Revoke ${runner.name}? It stops receiving jobs.`)) void run(() => call(`/${pool.id}/runners/${runner.id}`, "DELETE"));
                  }}>Revoke</Button>
                </li>
              ))}
            </ul>
          )}
        </section>
      ))}
      <form className="space-y-3" onSubmit={(event) => { event.preventDefault(); void create(); }}>
        <h3 className="font-medium">Create a runner pool</h3>
        <div className="grid gap-4 sm:grid-cols-2">
          <label className="grid gap-1.5">Name
            <Input required maxLength={64} disabled={busy} autoCapitalize="off" spellCheck={false} placeholder="gpu"
              value={name} onChange={(event) => setName(event.target.value)} />
          </label>
          <label className="grid gap-1.5">Labels, separated by commas
            <Input required disabled={busy} autoCapitalize="off" spellCheck={false} placeholder="gpu, linux"
              value={labels} onChange={(event) => setLabels(event.target.value)} />
          </label>
        </div>
        <Button type="submit" disabled={busy}>Create pool</Button>
      </form>
      {error && <p role="alert" className="text-destructive">{error}</p>}
    </div>
  );
}

/** Rendered only after a click, so `window` exists. */
function RegisterCommand({ token }: { token: Token }) {
  const flags = token.ephemeral_only ? " --ephemeral" : "";
  return (
    <div className="space-y-2">
      <p>
        Run this on the machine, then start it with <code>gfct-runner run</code>. The token is shown once, works once and
        expires at {new Date(token.expires_at).toLocaleTimeString("en-US")}.
      </p>
      <CopyCommand command={`GFCT_RUNNER_TOKEN='${token.registration_token}' gfct-runner register --url ${window.location.origin} --name "$(hostname)"${flags}`} />
    </div>
  );
}
