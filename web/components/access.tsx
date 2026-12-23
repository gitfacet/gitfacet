"use client";

import { Globe, Users } from "lucide-react";
import type { Role } from "@/lib/acl";
import { Select, SelectContent, SelectItem, SelectSeparator, SelectTrigger, SelectValue } from "@/components/ui/select";
import { cn } from "@/lib/utils";

// Building blocks of the sharing panel, shared by the reader's Permissions menu and the public home page.

export function Avatar({ name, className }: { name: string; className?: string }) {
  const hue = [...name].reduce((h, c) => (h * 31 + c.charCodeAt(0)) % 360, 7);
  return (
    <span
      className={cn("inline-flex size-6 shrink-0 items-center justify-center rounded-full text-[11px] font-semibold text-white", className)}
      style={{ background: `oklch(0.62 0.14 ${hue})` }}
    >
      {name[0]?.toUpperCase()}
    </span>
  );
}

export const ROLE_PLAIN: Record<Role, { label: string; desc: string }> = {
  admin: { label: "Full access", desc: "Read, edit, and manage access" },
  write: { label: "Can edit", desc: "Read and edit" },
  read: { label: "Can view", desc: "Read only" },
};

const REMOVE = "__remove__";
const ROLE_ITEMS = [
  { value: "admin", label: "Full access" },
  { value: "write", label: "Can edit" },
  { value: "read", label: "Can view" },
  { value: REMOVE, label: "Remove" },
];

/** Editable role: Full access / Can edit / Can view, or Remove. A service account never gets Full access. */
export function RoleSelect({ role, onChange, label, service = false }: { role: Role; onChange: (r: Role | null) => void; label?: string; service?: boolean }) {
  return (
    <Select items={ROLE_ITEMS} value={role} onValueChange={(v) => onChange(String(v) === REMOVE ? null : (v as Role))}>
      <SelectTrigger size="sm" aria-label={label} className="shrink-0 border-transparent text-muted-foreground shadow-none hover:bg-muted hover:text-foreground">
        <SelectValue />
      </SelectTrigger>
      <SelectContent alignItemWithTrigger={false} align="end" className="min-w-56">
        {(service ? (["write", "read"] as const) : (["admin", "write", "read"] as const)).map((r) => (
          <SelectItem key={r} value={r}>
            <span className="flex flex-col items-start">
              <span>{ROLE_PLAIN[r].label}</span>
              <span className="text-xs text-muted-foreground">{ROLE_PLAIN[r].desc}</span>
            </span>
          </SelectItem>
        ))}
        <SelectSeparator />
        <SelectItem value={REMOVE} className="text-destructive">
          Remove
        </SelectItem>
      </SelectContent>
    </Select>
  );
}

export function PrincipalAvatar({ principal, className }: { principal: string; className?: string }) {
  if (principal.startsWith("@"))
    return (
      <span className={cn("inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground", className)}>
        {principal === "@all" ? <Globe className="size-4" /> : <Users className="size-4" />}
      </span>
    );
  return <Avatar name={principal} className={cn("size-8 text-xs", className)} />;
}

export const displayName = (principal: string) => (principal === "@all" ? "Everyone (@all)" : principal);
