"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import type { LucideIcon } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { cn } from "@/lib/utils";

export type SectionLink = { href: string; label: string; icon: LucideIcon; soon?: boolean };

/** Second-level menu of a section (Settings, Integrations): beside the page, or above it on a phone. */
export function SectionNav({ label, links }: { label: string; links: SectionLink[] }) {
  const pathname = usePathname();
  return (
    <nav aria-label={label} className="flex gap-1 overflow-x-auto md:w-48 md:shrink-0 md:flex-col md:overflow-visible">
      {links.map(({ href, label: text, icon: Icon, soon }) => {
        const active = pathname === href;
        return (
          <Link
            key={href}
            href={href}
            aria-current={active ? "page" : undefined}
            className={cn(
              "flex shrink-0 items-center gap-2 rounded-md px-2.5 py-1.5 text-sm whitespace-nowrap hover:bg-muted",
              active ? "bg-muted font-medium text-foreground" : "text-muted-foreground",
            )}
          >
            <Icon className="size-4 shrink-0" />
            {text}
            {soon && (
              <Badge variant="secondary" className="ml-auto">
                Soon
              </Badge>
            )}
          </Link>
        );
      })}
    </nav>
  );
}
