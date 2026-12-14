"use client";

import { useRouter } from "next/navigation";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { buildCreateRepoUrl, validateDirectoryUsername, validateNewRepoName } from "@/lib/onboarding-bootstrap";

type Installation = { installationId: number; accountLogin: string; accountType: string; htmlUrl: string; repositorySelection: "all" | "selected" };
type Repo = { id: string; githubRepo: string; defaultBranch: string; enabled: boolean; installationId: number };
type Bootstrap = { status: string; branch: string; memberName: string; canDirectCommit: boolean; proposedFiles?: { path: string; text: string }[]; agentPrompt?: string; error?: string };

export function MemorySetup({ installations, repos, defaultName, defaultUsername, templateRepo, webUrl = "https://github.com" }: { installations: Installation[]; repos: Repo[]; defaultName: string; defaultUsername: string; templateRepo?: string; webUrl?: string }) {
  const router = useRouter();
  const [mode, setMode] = useState<"create" | "existing">(repos.length === 0 ? "create" : "existing");
  const [installationId, setInstallationId] = useState(installations[0]?.installationId ?? 0);
  const [name, setName] = useState(defaultName);
  const [privateRepo, setPrivateRepo] = useState(true);
  const [message, setMessage] = useState<{ kind: "ok" | "error" | "info"; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [open, setOpen] = useState<string | null>(null);
  const [bootstrap, setBootstrap] = useState<Record<string, Bootstrap>>({});
  const [usernames, setUsernames] = useState<Record<string, string>>({});
  const [confirmed, setConfirmed] = useState<Record<string, boolean>>({});
  const [copied, setCopied] = useState<string | null>(null);
  const [agentOpen, setAgentOpen] = useState<string | null>(null);
  const selectedInstallation = installations.find((i) => i.installationId === installationId);
  const nameCheck = validateNewRepoName(name);

  const load = async (repo: Repo, customUsername?: string) => {
    setOpen(repo.id);
    const query = customUsername !== undefined ? `?username=${encodeURIComponent(customUsername)}` : "";
    const response = await fetch(`/api/org/repos/${repo.id}/bootstrap${query}`, { cache: "no-store" });
    const body = (await response.json().catch(() => ({}))) as Partial<Bootstrap> & { message?: string };
    if (!response.ok || !body.status || !body.branch) {
      setMessage({ kind: "error", text: body.message ?? "Could not inspect repository." });
      return;
    }
    const value = body as Bootstrap;
    setBootstrap((x) => ({ ...x, [repo.id]: value }));
    setUsernames((x) => ({ ...x, [repo.id]: value.memberName || customUsername || defaultUsername }));
    setConfirmed((x) => ({ ...x, [repo.id]: false }));
  };

  const create = () => {
    setMessage(null);
    if (!selectedInstallation || !nameCheck.ok) return setMessage({ kind: "error", text: nameCheck.ok ? "Choose a GitHub account." : nameCheck.error });
    const url = buildCreateRepoUrl({ webUrl, accountLogin: selectedInstallation.accountLogin, accountType: selectedInstallation.accountType, repoName: nameCheck.name, templateRepo, visibility: privateRepo ? "private" : "public" });
    window.open(url, "_blank", "noopener,noreferrer");
    setMessage({ kind: "info", text: "Create the repository in the new GitHub tab, then return here and refresh repositories." });
  };

  const refresh = async (installation: Installation) => {
    setBusy(true);
    await fetch(`/api/org/installations/${installation.installationId}/sync`, { method: "POST" });
    setBusy(false);
    router.refresh();
  };

  const commit = async (repo: Repo) => {
    if (!confirmed[repo.id]) return setMessage({ kind: "error", text: `Confirm committing these files to ${repo.defaultBranch}.` });
    setBusy(true);
    const response = await fetch(`/api/org/repos/${repo.id}/bootstrap`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ confirm: true, username: usernames[repo.id] ?? defaultUsername }) });
    const body = await response.json().catch(() => ({})) as { message?: string; error?: string };
    setBusy(false);
    if (!response.ok) {
      if ((response.status === 409 && body.error === "protected") || (response.status === 403 && (body.error === "no_write" || body.error === "forbidden"))) setAgentOpen(repo.id);
      if (response.status === 403 && body.error === "forbidden") await load(repo);
      setMessage({ kind: "error", text: body.message ?? "GitHub refused the bootstrap commit." });
      return;
    }
    setMessage({ kind: "ok", text: "Access initialized successfully." });
    await load(repo);
    router.refresh();
  };

  const copyPrompt = async (repo: Repo) => {
    const prompt = bootstrap[repo.id]?.agentPrompt ?? "";
    await navigator.clipboard.writeText(prompt);
    setCopied(repo.id);
    window.setTimeout(() => setCopied((x) => x === repo.id ? null : x), 1500);
  };

  return <div className="space-y-5">
    <div className="flex gap-2" role="tablist">
      <Button type="button" variant={mode === "create" ? "default" : "outline"} onClick={() => setMode("create")}>Create empty memory</Button>
      <Button type="button" variant={mode === "existing" ? "default" : "outline"} onClick={() => setMode("existing")}>Use existing repository</Button>
    </div>
    {mode === "create" ? <div className="space-y-3 rounded-lg border p-4">
      <label className="block text-sm font-medium">GitHub account<select className="mt-1 block w-full rounded-md border bg-background p-2" value={installationId} onChange={(e) => setInstallationId(Number(e.target.value))}>{installations.map((i) => <option key={i.installationId} value={i.installationId}>{i.accountLogin} ({i.accountType})</option>)}</select></label>
      <label className="block text-sm font-medium">Repository name<Input value={name} onChange={(e) => setName(e.target.value)} /></label>
      {!nameCheck.ok && <p className="text-sm text-destructive">{nameCheck.error}</p>}
      <label className="flex items-center gap-2 text-sm"><input type="checkbox" checked={privateRepo} onChange={(e) => setPrivateRepo(e.target.checked)} /> Private repository</label>
      <pre className="max-h-48 overflow-auto rounded bg-muted p-3 text-xs">{`# .org/identities.yaml\nversion: 3\nidentities:\n  ${defaultUsername}:\n    admin: true\n    iss: (your GitFacet issuer)\n    sub: (your GitFacet user id)\n\n# .permissions\nversion: 2\ngrants:\n  "@all": read\n\n# README.md\n# Memory repository`}</pre>
      <div className="space-y-2 text-sm"><p><strong>1.</strong> Create the repository on GitHub</p><Button type="button" disabled={!installationId || !nameCheck.ok} onClick={create}>Create {privateRepo ? "private" : "public"} repository on GitHub</Button><p><strong>2.</strong> {selectedInstallation?.repositorySelection === "selected" ? "Grant GitFacet access, then refresh repositories." : "Refresh repositories after creating it."}</p>{selectedInstallation?.repositorySelection === "selected" && <a className="underline" href={selectedInstallation.htmlUrl} target="_blank" rel="noreferrer">Grant GitFacet access on GitHub</a>}<Button type="button" variant="outline" onClick={() => selectedInstallation && refresh(selectedInstallation)}>{busy ? "Refreshing…" : "Refresh repositories"}</Button><p><strong>3.</strong> Enable the new repository, open Access setup, review the preview, and confirm initialization.</p></div>
    </div> : <div className="space-y-3">
      {repos.filter((r) => r.enabled).length === 0 && <p className="rounded-lg border border-dashed px-3 py-6 text-center text-sm text-muted-foreground">No repository is enabled yet. Enable one below, then open Access setup to initialize it.</p>}
      {repos.filter((r) => r.enabled).map((repo) => { const b = bootstrap[repo.id]; const username = usernames[repo.id] ?? defaultUsername; const usernameError = validateDirectoryUsername(username); const canCommit = !!b?.canDirectCommit; return <div key={repo.id} className="rounded-lg border p-3"><div className="flex items-center justify-between gap-2"><span className="font-mono text-sm">{repo.githubRepo}</span><Button type="button" variant="outline" size="sm" onClick={() => open === repo.id ? setOpen(null) : load(repo)}>Access setup</Button></div>{open === repo.id && <div className="mt-3 space-y-3 text-sm">{!b ? <p className="text-muted-foreground">Loading…</p> : <><p>Status: <strong>{b.status === "ready" ? "Ready" : b.status === "invalid_directory" ? "Invalid .org/identities.yaml" : b.status === "needs_member" ? "Already initialized — ask a repository super-admin to add you" : "Setup needed"}</strong></p>{b.status === "needs_member" && <p className="text-muted-foreground">Workspace administrators cannot modify an existing repository directory directly. Ask a repository super-admin to add you, or use the agent prompt below to prepare a pull request.</p>}{canCommit && <><label className="block">Directory username<div className="mt-1 flex gap-2"><Input value={username} onChange={(e) => { const next = e.target.value; setUsernames((x) => ({ ...x, [repo.id]: next })); setConfirmed((x) => ({ ...x, [repo.id]: false })); }} onBlur={() => { if (!usernameError) void load(repo, username); }} /><Button type="button" variant="outline" size="sm" disabled={busy || !!usernameError} onClick={() => { setMessage(null); void load(repo, username); }}>Update preview</Button></div>{usernameError && <p className="mt-1 text-xs text-destructive">{usernameError}</p>}</label>{b.proposedFiles?.map((f) => <details key={f.path} open><summary className="cursor-pointer font-mono">{f.path}</summary><pre className="max-h-40 overflow-auto rounded bg-muted p-2 text-xs">{f.text}</pre></details>)}<label className="flex items-center gap-2"><input type="checkbox" checked={!!confirmed[repo.id]} onChange={(e) => setConfirmed((x) => ({ ...x, [repo.id]: e.target.checked }))} /> I confirm committing these files to {b.branch}</label><Button type="button" disabled={busy || !!usernameError || !confirmed[repo.id]} onClick={() => commit(repo)}>Commit to {b.branch}</Button></>}{b.status === "invalid_directory" && <p className="text-muted-foreground">{b.error ?? "Direct commits are unavailable. Use the agent prompt to preserve the repository safely."}</p>} {(b.agentPrompt && b.status !== "ready") && <div className={agentOpen === repo.id ? "rounded-lg border-2 border-amber-500 bg-amber-500/5 p-3" : "rounded-lg border border-amber-500/40 p-3"}><p className="font-medium">Agent Prompt</p>{agentOpen === repo.id && <p className="mt-1 text-xs text-amber-800 dark:text-amber-300">Direct commit was refused — use this prompt with your coding agent instead.</p>}<pre className="mt-2 max-h-56 overflow-auto whitespace-pre-wrap rounded bg-muted p-2 text-xs">{b.agentPrompt}</pre><div className="mt-2 flex gap-2"><Button type="button" variant="outline" onClick={() => copyPrompt(repo)}>{copied === repo.id ? "Copied" : "Copy prompt"}</Button><Button type="button" variant="outline" onClick={() => load(repo, usernames[repo.id])}>Re-check repository</Button></div></div>}</>}</div>}</div> })}
    </div>}
    {message && <p role="status" className={message.kind === "ok" ? "text-sm text-emerald-700" : message.kind === "error" ? "text-sm text-destructive" : "text-sm text-muted-foreground"}>{message.text}</p>}
  </div>;
}
