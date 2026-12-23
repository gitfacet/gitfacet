"use client";

import { useState, type FormEvent } from "react";
import { Button, buttonVariants } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import type { AuditEvent } from "@/lib/audit-log";

const ENDPOINT = "/api/org/workspace/audit-log";
const EXPORT_LIMIT = "5000";
const noFilters = { action: "", actor_id: "", resource_type: "", from: "", to: "" };
type Filters = typeof noFilters;
const FIELDS: { name: keyof Filters; label: string; type: string; placeholder?: string }[] = [
  { name: "action", label: "Action", type: "text", placeholder: "webhook.created" },
  { name: "actor_id", label: "Actor ID", type: "text", placeholder: "user_…" },
  { name: "resource_type", label: "Resource type", type: "text", placeholder: "member" },
  { name: "from", label: "From (UTC)", type: "date" },
  { name: "to", label: "To (UTC)", type: "date" },
];

function link(filters: Filters, extra: Record<string, string> = {}) {
  const query = new URLSearchParams(Object.entries({ ...filters, ...extra }).filter(([, value]) => value));
  return `${ENDPOINT}?${query}`;
}

export function AuditLogView({ initial, initialCursor }: { initial: AuditEvent[]; initialCursor: string | null }) {
  const [draft, setDraft] = useState(noFilters);
  const [applied, setApplied] = useState(noFilters);
  const [events, setEvents] = useState(initial);
  const [cursor, setCursor] = useState(initialCursor);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function load(filters: Filters, after?: string) {
    setBusy(true);
    setError("");
    try {
      const response = await fetch(link(filters, after ? { cursor: after } : {}));
      const data = await response.json();
      if (!response.ok) {
        setError(data.error === "invalid_request" ? "Check the filters and try again." : "Could not load the audit log. Try again.");
        return;
      }
      setApplied(filters);
      setEvents((shown) => (after ? [...shown, ...data.events] : data.events));
      setCursor(data.next_cursor);
    } catch {
      setError("Could not load the audit log. Try again.");
    } finally {
      setBusy(false);
    }
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    void load(draft);
  }

  const exportLink = (format: "csv" | "json") => link(applied, { format, limit: EXPORT_LIMIT });
  return (
    <div className="space-y-4 text-sm">
      <form onSubmit={submit} className="flex flex-wrap items-end gap-3">
        {FIELDS.map(({ name, label, type, placeholder }) => (
          <label key={name} className="grid w-40 gap-1.5">{label}
            <Input type={type} value={draft[name]} placeholder={placeholder} maxLength={128} onChange={(e) => setDraft({ ...draft, [name]: e.target.value })} />
          </label>
        ))}
        <Button type="submit" disabled={busy}>Filter</Button>
        <Button type="button" variant="outline" disabled={busy} onClick={() => { setDraft(noFilters); void load(noFilters); }}>Clear</Button>
      </form>
      <div className="flex flex-wrap items-center gap-2">
        <a className={buttonVariants({ variant: "outline", size: "sm" })} href={exportLink("csv")} download="gitfacet-audit-log.csv">Export CSV</a>
        <a className={buttonVariants({ variant: "outline", size: "sm" })} href={exportLink("json")} download="gitfacet-audit-log.json">Export JSON</a>
        <span className="text-muted-foreground">Exports the {EXPORT_LIMIT} newest entries matching the applied filters.</span>
      </div>
      {error && <p role="alert" className="text-destructive">{error}</p>}
      <Table>
        <TableHeader>
          <TableRow>
            <TableHead>Date (UTC)</TableHead><TableHead>Actor</TableHead><TableHead>Action</TableHead><TableHead>Resource</TableHead><TableHead>Details</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {events.map((event) => (
            <TableRow key={event.id}>
              <TableCell className="whitespace-nowrap">{event.created_at.slice(0, 19).replace("T", " ")}</TableCell>
              <TableCell className="font-mono text-xs">{event.actor_id}</TableCell>
              <TableCell>{event.action}</TableCell>
              <TableCell>{event.resource_type}{event.resource_id && <span className="block font-mono text-xs text-muted-foreground">{event.resource_id}</span>}</TableCell>
              <TableCell className="max-w-72 font-mono text-xs break-all whitespace-normal">{Object.keys(event.metadata).length ? JSON.stringify(event.metadata) : ""}</TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
      {!events.length && <p className="text-muted-foreground">No matching events.</p>}
      {cursor && <Button type="button" variant="outline" disabled={busy} onClick={() => void load(applied, cursor)}>Load more</Button>}
    </div>
  );
}
