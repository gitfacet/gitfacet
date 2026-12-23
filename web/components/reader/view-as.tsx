"use client";

import { useTransition } from "react";
import { usePathname, useRouter } from "next/navigation";
import { Bot, Eye } from "lucide-react";
import { Avatar, ROLE_PLAIN } from "@/components/access";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger, SelectValue } from "@/components/ui/select";
import type { Role } from "@/lib/acl";
import { viewAsCookie, type ViewAs } from "@/lib/view-as";

/** Changes who the reader is viewed as, then reloads the tree and the page from the server. */
function useViewAs(repoId: string) {
  const router = useRouter();
  const [pending, start] = useTransition();
  const choose = (name: string | null) => {
    document.cookie = viewAsCookie(repoId, name);
    start(() => router.refresh());
  };
  return { pending, choose };
}

/** Workspace admins only: whose rights the reader shows. */
export function ViewAsSelect({ viewAs }: { viewAs: ViewAs }) {
  const { pending, choose } = useViewAs(viewAs.repoId);
  const { me, people, services, current } = viewAs;
  const items = [{ value: me, label: `${me} (you)` }, ...[...people, ...services].map((name) => ({ value: name, label: name }))];
  return (
    <Select items={items} value={current ?? me} onValueChange={(v) => v && choose(v === me ? null : String(v))}>
      <SelectTrigger size="sm" aria-label="View as" disabled={pending} className="min-w-0 flex-1 bg-background text-xs text-foreground">
        <SelectValue />
      </SelectTrigger>
      <SelectContent alignItemWithTrigger={false} align="end" className="max-h-80 min-w-52">
        <SelectGroup>
          <SelectLabel>People</SelectLabel>
          {[me, ...people].map((name) => (
            <SelectItem key={name} value={name}>
              <Avatar name={name} className="size-5 text-[10px]" />
              {name === me ? `${name} (you)` : name}
            </SelectItem>
          ))}
        </SelectGroup>
        {services.length > 0 && (
          <SelectGroup>
            <SelectLabel>Service accounts</SelectLabel>
            {services.map((name) => (
              <SelectItem key={name} value={name}>
                <Bot className="size-4 text-muted-foreground" />
                {name}
              </SelectItem>
            ))}
          </SelectGroup>
        )}
      </SelectContent>
    </Select>
  );
}

/** Bar across the repository, under the app header, whenever its tree (at `base`) isn't the admin's own view. */
export function ViewAsBar({ repoId, name, base }: { repoId: string; name: string; base: string }) {
  const pathname = usePathname();
  // Only files are filtered: pull requests and settings always use the admin's own rights.
  const reading = pathname === base || pathname.startsWith(`${base}/`);
  const { pending, choose } = useViewAs(repoId);
  return (
    <div
      role="status"
      className="flex shrink-0 items-center gap-2.5 border-b border-amber-300 bg-amber-100 px-4 py-2 text-sm text-amber-950 dark:border-amber-500/40 dark:bg-amber-500/15 dark:text-amber-100"
    >
      <Eye className="size-4 shrink-0" />
      <p className="min-w-0 flex-1">
        {reading ? "Viewing as" : "Viewing files as"} <span className="font-semibold">{name}</span>
        <span className="hidden opacity-80 sm:inline"> · {reading ? `You only see what ${name} can open. Pages you can't open yourself stay hidden.` : "This page uses your own rights."}</span>
      </p>
      <Button variant="outline" size="sm" disabled={pending} onClick={() => choose(null)}>
        Back to my view
      </Button>
    </div>
  );
}

/** What the person being viewed as can do on the page, in place of the Permissions menu. */
export function ViewAsRole({ name, role }: { name: string; role: string }) {
  return (
    <span className="px-2 py-1">
      <span className="font-medium text-foreground">{name}</span>: {ROLE_PLAIN[role as Role]?.label ?? "No access, only passes through"}
    </span>
  );
}
