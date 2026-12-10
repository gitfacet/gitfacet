"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { SlidersHorizontal, Users } from "lucide-react";
import { cn } from "@/lib/utils";
import { workspaceSettingsPath } from "@/lib/workspace-paths";

export function SettingsNav({ slug }: { slug: string }) {
  const pathname = usePathname();
  const links = [
    { href: workspaceSettingsPath(slug), label: "General", icon: SlidersHorizontal },
    { href: workspaceSettingsPath(slug, "team"), label: "Team", icon: Users },
  ];
  return (
    <nav aria-label="Settings" className="flex gap-1 md:w-48 md:shrink-0 md:flex-col">
      {links.map(({ href, label, icon: Icon }) => {
        const active = pathname === href;
        return (
          <Link
            key={href}
            href={href}
            aria-current={active ? "page" : undefined}
            className={cn(
              "flex items-center gap-2 rounded-md px-2.5 py-1.5 text-sm hover:bg-muted",
              active ? "bg-muted font-medium text-foreground" : "text-muted-foreground",
            )}
          >
            <Icon className="size-4" />
            {label}
          </Link>
        );
      })}
    </nav>
  );
}
