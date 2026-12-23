"use client";

import { FolderGit2, ScrollText, SlidersHorizontal, Users, Webhook } from "lucide-react";
import { SectionNav } from "@/components/section-nav";
import { workspaceSettingsPath } from "@/lib/workspace-paths";

/** The sections of the workspace settings, for admins. */
export function SettingsNav({ slug }: { slug: string }) {
  return (
    <SectionNav
      label="Settings"
      links={[
        { href: workspaceSettingsPath(slug), label: "General", icon: SlidersHorizontal },
        { href: workspaceSettingsPath(slug, "repositories"), label: "Repositories", icon: FolderGit2 },
        { href: workspaceSettingsPath(slug, "team"), label: "Members", icon: Users },
        { href: workspaceSettingsPath(slug, "webhooks"), label: "Webhooks", icon: Webhook },
        { href: workspaceSettingsPath(slug, "audit-log"), label: "Audit log", icon: ScrollText },
      ]}
    />
  );
}
