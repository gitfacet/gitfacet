"use client";

import { useTransition } from "react";
import { usePathname, useRouter } from "next/navigation";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";

/** Chooses the repository the Git steps are written for. It is in the URL, so other pages can link to one. */
export function RepoPicker({ repos, selected }: { repos: { id: string; name: string }[]; selected: string }) {
  const router = useRouter();
  const pathname = usePathname();
  const [pending, start] = useTransition();
  return (
    <Select
      items={repos.map((r) => ({ value: r.id, label: r.name }))}
      value={selected}
      onValueChange={(id) => id && start(() => router.replace(`${pathname}?repo=${encodeURIComponent(String(id))}`, { scroll: false }))}
    >
      <SelectTrigger aria-label="Repository" disabled={pending} className="w-full max-w-sm font-mono">
        <SelectValue />
      </SelectTrigger>
      <SelectContent alignItemWithTrigger={false} align="start">
        {repos.map((r) => (
          <SelectItem key={r.id} value={r.id} className="font-mono">
            {r.name}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}
