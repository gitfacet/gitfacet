"use client";

import { useState, type FormEvent } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { Webhook, WebhookDelivery } from "@/lib/server/webhooks";
import type { WebhookEventName } from "@/lib/webhooks";

const ENDPOINT = "/api/org/workspace/webhooks";
const EVENT_LABELS: Record<WebhookEventName, string> = {
  push: "Push to the default branch",
  branch: "Push to another branch",
  pull_request: "Pull request opened or approved",
  ci_run: "CI job finished",
  permissions: "Permission files changed",
};
const errors: Record<string, string> = {
  invalid_url: "Enter an https:// address without a user name, password or fragment.",
  address_blocked: "That address is private or reserved. Use a public one.",
  invalid_request: "Choose at least one event and a service account named agent-….",
  too_many_webhooks: "This workspace already has the maximum of 20 webhooks.",
  not_admin: "Only workspace admins can manage webhooks.",
  bad_origin: "Request refused. Reload the page and try again.",
  not_found: "Not available any more. Reload the page.",
  unavailable: "Something went wrong. Try again.",
};
const failures: Record<string, string> = {
  address_blocked: "private or reserved address",
  dns_failed: "host not found",
  timeout: "no answer within 5 seconds",
  redirect_refused: "redirects are not followed",
  http_error: "error answer",
  connection_failed: "could not connect",
  secret_unavailable: "signing secret unreadable: delete and create the webhook again",
};

class RequestError extends Error {}

async function call<T>(path: string, method = "GET", body?: unknown): Promise<T> {
  const response = await fetch(`${ENDPOINT}${path}`, {
    method,
    ...(body === undefined ? {} : { headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) }),
  });
  const data = await response.json();
  if (!response.ok) throw new RequestError(errors[data.error] ?? errors.unavailable);
  return data as T;
}

type Repo = { id: string; name: string };
type Fields = { url: string; as_identity: string; repo_id: string | null; events: WebhookEventName[] };

function WebhookForm({ initial, events, repos, busy, label, onSubmit, onCancel }: {
  initial: Fields; events: WebhookEventName[]; repos: Repo[]; busy: boolean; label: string;
  onSubmit: (fields: Fields) => void; onCancel?: () => void;
}) {
  const [fields, setFields] = useState(initial);
  function submit(event: FormEvent) {
    event.preventDefault();
    onSubmit(fields);
  }
  return (
    <form onSubmit={submit} className="space-y-3">
      <label className="grid max-w-xl gap-1.5">Payload URL
        <Input type="url" required maxLength={2048} placeholder="https://example.com/gitfacet" value={fields.url} onChange={(e) => setFields({ ...fields, url: e.target.value })} />
      </label>
      <label className="grid max-w-md gap-1.5">Service account
        <Input required maxLength={64} pattern="agent-[a-z0-9._\-]+" placeholder="agent-notifier" value={fields.as_identity} onChange={(e) => setFields({ ...fields, as_identity: e.target.value })} />
        <span className="text-muted-foreground">Must be declared in the repository. If it is not, nothing is sent.</span>
      </label>
      <label className="grid max-w-md gap-1.5">Repository
        <select className="h-9 rounded-lg border px-3" value={fields.repo_id ?? ""} onChange={(e) => setFields({ ...fields, repo_id: e.target.value || null })}>
          <option value="">All repositories</option>
          {repos.map((repo) => <option key={repo.id} value={repo.id}>{repo.name}</option>)}
        </select>
      </label>
      <fieldset className="space-y-1.5">
        <legend className="mb-1.5">Events</legend>
        {events.map((name) => (
          <label key={name} className="flex items-center gap-2">
            <input type="checkbox" checked={fields.events.includes(name)}
              onChange={(e) => setFields({ ...fields, events: e.target.checked ? [...fields.events, name] : fields.events.filter((n) => n !== name) })} />
            {EVENT_LABELS[name]}
          </label>
        ))}
      </fieldset>
      <div className="flex gap-2">
        <Button type="submit" disabled={busy || !fields.events.length}>{label}</Button>
        {onCancel && <Button type="button" variant="outline" disabled={busy} onClick={onCancel}>Cancel</Button>}
      </div>
    </form>
  );
}

function Deliveries({ items, busy, onRedeliver }: { items: WebhookDelivery[]; busy: boolean; onRedeliver: (id: string) => void }) {
  if (!items.length) return <p className="text-muted-foreground">No deliveries yet.</p>;
  return (
    <ul className="space-y-1.5">
      {items.map((d) => (
        <li key={d.id} className="flex flex-wrap items-center gap-2">
          <span className={d.status === "success" ? "text-green-700" : "text-destructive"}>{d.status === "success" ? "Sent" : "Failed"}</span>
          <span>{d.event}</span>
          <span className="text-muted-foreground">
            {[d.attempted_at.slice(0, 19).replace("T", " ") + " UTC", d.http_status && `HTTP ${d.http_status}`, d.error && failures[d.error], `${d.duration_ms} ms`].filter(Boolean).join(" · ")}
          </span>
          <Button type="button" size="xs" variant="outline" disabled={busy} onClick={() => onRedeliver(d.id)}>Send again</Button>
        </li>
      ))}
    </ul>
  );
}

export function WebhooksPanel({ initial, events, repos }: { initial: Webhook[]; events: WebhookEventName[]; repos: Repo[] }) {
  const [webhooks, setWebhooks] = useState(initial);
  const [editing, setEditing] = useState<string | null>(null);
  const [history, setHistory] = useState<{ id: string; items: WebhookDelivery[] } | null>(null);
  const [secret, setSecret] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ ok: boolean; text: string } | null>(null);

  async function run(action: () => Promise<string | void>) {
    setBusy(true);
    setMessage(null);
    try {
      const text = await action();
      if (text) setMessage({ ok: true, text });
    } catch (error) {
      setMessage({ ok: false, text: error instanceof RequestError ? error.message : errors.unavailable });
    } finally {
      setBusy(false);
    }
  }

  const patch = (id: string, body: Partial<Fields> & { enabled?: boolean }) => run(async () => {
    const { webhook } = await call<{ webhook: Webhook }>(`/${id}`, "PATCH", body);
    setWebhooks((items) => items.map((w) => (w.id === id ? webhook : w)));
    setEditing(null);
    return "Webhook saved.";
  });
  const add = (fields: Fields) => run(async () => {
    const created = await call<{ webhook: Webhook; secret: string }>("", "POST", fields);
    setWebhooks((items) => [...items, created.webhook]);
    setSecret(created.secret);
    setEditing(null);
  });
  const remove = (id: string) => run(async () => {
    if (!window.confirm("Delete this webhook and its delivery history?")) return;
    await call(`/${id}`, "DELETE");
    setWebhooks((items) => items.filter((w) => w.id !== id));
    setHistory((shown) => (shown?.id === id ? null : shown));
    return "Webhook deleted.";
  });
  const show = async (id: string) => {
    const { deliveries } = await call<{ deliveries: WebhookDelivery[] }>(`/${id}/deliveries`);
    setHistory({ id, items: deliveries });
  };
  const send = (id: string, body: { action: "test" } | { action: "redeliver"; id: string }) => run(async () => {
    const { delivery } = await call<{ delivery: WebhookDelivery }>(`/${id}/deliveries`, "POST", body);
    await show(id);
    if (delivery.status === "failed") throw new RequestError(`Not delivered: ${failures[delivery.error ?? ""] ?? "error"}.`);
    return "Delivered.";
  });

  return (
    <div className="space-y-5 text-sm">
      {secret && (
        <div role="status" className="space-y-2 rounded-lg border bg-muted/30 p-3">
          <p>Copy the signing secret now. It won&apos;t be shown again.</p>
          <code className="block break-all">{secret}</code>
          <div className="flex gap-2">
            <Button type="button" size="sm" onClick={() => void navigator.clipboard.writeText(secret)}>Copy</Button>
            <Button type="button" size="sm" variant="outline" onClick={() => setSecret(null)}>Done</Button>
          </div>
        </div>
      )}
      {message && <p role="status" className={message.ok ? "text-green-700" : "text-destructive"}>{message.text}</p>}
      {!webhooks.length && editing !== "new" && <p className="text-muted-foreground">No webhooks yet.</p>}
      {webhooks.map((webhook) => (
        <section key={webhook.id} className="space-y-3 border-b pb-4" aria-label={webhook.url}>
          {editing === webhook.id ? (
            <WebhookForm initial={webhook} events={events} repos={repos} busy={busy} label="Save" onCancel={() => setEditing(null)}
              onSubmit={({ url, as_identity, repo_id, events: selected }) => void patch(webhook.id, { url, as_identity, repo_id, events: selected })} />
          ) : (
            <>
              <div>
                <p className="font-medium break-all">{webhook.url}{!webhook.enabled && <span className="font-normal text-muted-foreground"> (paused)</span>}</p>
                <p className="text-muted-foreground">
                  {webhook.events.join(", ")} · as {webhook.as_identity} · {webhook.repo_id ? repos.find((r) => r.id === webhook.repo_id)?.name ?? "disabled repository" : "all repositories"}
                </p>
              </div>
              <div className="flex flex-wrap gap-2">
                <Button type="button" size="sm" variant="outline" disabled={busy} onClick={() => void send(webhook.id, { action: "test" })}>Send test</Button>
                <Button type="button" size="sm" variant="outline" disabled={busy}
                  onClick={() => (history?.id === webhook.id ? setHistory(null) : void run(() => show(webhook.id)))}>
                  {history?.id === webhook.id ? "Hide deliveries" : "Deliveries"}
                </Button>
                <Button type="button" size="sm" variant="outline" disabled={busy} onClick={() => setEditing(webhook.id)}>Edit</Button>
                <Button type="button" size="sm" variant="outline" disabled={busy} onClick={() => void patch(webhook.id, { enabled: !webhook.enabled })}>{webhook.enabled ? "Pause" : "Resume"}</Button>
                <Button type="button" size="sm" variant="outline" disabled={busy} onClick={() => void remove(webhook.id)}>Delete</Button>
              </div>
            </>
          )}
          {history?.id === webhook.id && <Deliveries items={history.items} busy={busy} onRedeliver={(id) => void send(webhook.id, { action: "redeliver", id })} />}
        </section>
      ))}
      {editing === "new" ? (
        <WebhookForm initial={{ url: "", as_identity: "", repo_id: null, events: [] }} events={events} repos={repos} busy={busy} label="Add webhook" onSubmit={(fields) => void add(fields)} onCancel={() => setEditing(null)} />
      ) : (
        <Button type="button" disabled={busy} onClick={() => setEditing("new")}>Add webhook</Button>
      )}
    </div>
  );
}
