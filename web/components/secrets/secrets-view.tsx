"use client";
import { useEffect, useState } from "react";

type Secret = { name: string; configured: boolean };
export function SecretsView({ workspace, repoId }: { workspace: string; repoId: string }) {
  const [folder, setFolder] = useState("");
  const [folders, setFolders] = useState<string[]>([]);
  const [secrets, setSecrets] = useState<Secret[]>([]);
  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [multiline, setMultiline] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const load = async () => {
    if (!folder) return;
    const response = await fetch(`/api/v1/workspaces/${encodeURIComponent(workspace)}/repos/${repoId}/secrets?folder=${encodeURIComponent(folder)}`, { cache: "no-store" });
    const data = await response.json();
    setError(response.ok ? "" : data.message || "Could not load secrets.");
    setSecrets(response.ok ? data.secrets : []);
  };
  useEffect(() => { void (async () => { const response = await fetch(`/api/v1/workspaces/${encodeURIComponent(workspace)}/repos/${repoId}/secrets`, { cache: "no-store" }); if (response.ok) { const available = (await response.json()).folders || []; setFolders(available); if (!folder && available[0]) setFolder(available[0]); } })(); }, []);
  useEffect(() => { void load(); }, [folder]);
  async function deposit() {
    setBusy(true);
    try {
      const keyResponse = await fetch(`/api/v1/workspaces/${encodeURIComponent(workspace)}/repos/${repoId}/secrets/public-key?folder=${encodeURIComponent(folder)}`);
      const key = await keyResponse.json();
      if (!keyResponse.ok) return setError(key.message || "Could not fetch the encryption key.");
      if (key.mode !== "sealed_box" && key.mode !== "fly_vault") return setError("Unknown secret provider.");
      const payload = key.mode === "fly_vault" ? { folder, name, value } : {
        folder, name, key_id: key.key_id,
        encrypted_value: (await import("@/lib/sealed-box")).sealSecret(key.public_key, value),
      };
      const response = await fetch(`/api/v1/workspaces/${encodeURIComponent(workspace)}/repos/${repoId}/secrets`, {
        method: "PUT", cache: "no-store", redirect: "error", headers: { "Content-Type": "application/json" }, body: JSON.stringify(payload),
      });
      if (!response.ok) return setError((await response.json()).message || "Secret deposit failed.");
      setValue(""); setName(""); await load();
    } finally { setBusy(false); }
  }
  async function remove(secretName: string) {
    await fetch(`/api/v1/workspaces/${encodeURIComponent(workspace)}/repos/${repoId}/secrets`, { method: "DELETE", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ folder, name: secretName }) });
    await load();
  }
  return <section className="mx-auto max-w-3xl space-y-6 p-6">
    <header><h1 className="text-xl font-semibold">CI secrets</h1><p className="text-sm text-muted-foreground">Managed Fly deposits pass through GitFacet in memory over TLS to Fly Vault. GitHub BYO deposits are encrypted in your browser. Neither can be read back.</p></header>
    {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
    <label className="grid gap-1 text-sm">Closed folder<select className="rounded border p-2" value={folder} onChange={(event) => setFolder(event.target.value)}><option value="">Select a folder</option>{folders.map((item) => <option key={item} value={item}>{item}</option>)}</select></label>
    <div className="rounded border p-4">
      <h2 className="font-medium">Deposit a secret</h2>
      <div className="mt-3 grid gap-2 sm:grid-cols-3">
        <input aria-label="Secret name" className="rounded border p-2" value={name} onChange={event => setName(event.target.value)} placeholder="DEPLOY_TOKEN" />
        {multiline
          ? <textarea aria-label="Multiline secret value" rows={5} className="rounded border p-2 font-mono sm:col-span-2" autoComplete="off" spellCheck={false} value={value} onChange={event => setValue(event.target.value)} />
          : <input aria-label="Secret value" className="rounded border p-2 sm:col-span-2" type="password" autoComplete="off" value={value} onChange={event => setValue(event.target.value)} placeholder="Secret value" />}
      </div>
      <label className="mt-2 flex items-center gap-2 text-sm">
        <input type="checkbox" checked={multiline} onChange={event => { setValue(""); setMultiline(event.target.checked); }} />
        Enter a multiline value (visible while editing)
      </label>
      <button className="mt-3 rounded bg-primary px-3 py-2 text-primary-foreground disabled:opacity-50" disabled={busy || !folder || !name || !value} onClick={() => void deposit()}>{busy ? "Depositing…" : "Deposit"}</button>
    </div>
    <ul className="divide-y rounded border">{secrets.map((secret) => <li className="flex items-center justify-between p-3" key={secret.name}><span className="font-mono text-sm">{secret.name}<span className="ml-2 rounded bg-muted px-2 py-1 text-xs font-sans">{secret.configured ? "Configured" : "Missing"}</span></span><span className="flex gap-3"><button className="text-sm underline" onClick={() => { setName(secret.name); setValue(""); }}>Rotate</button><button className="text-sm underline" onClick={() => void remove(secret.name)}>Delete</button></span></li>)}{!secrets.length && <li className="p-3 text-sm text-muted-foreground">No declared secrets.</li>}</ul>
  </section>;
}
