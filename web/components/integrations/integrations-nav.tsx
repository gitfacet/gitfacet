"use client";

import { Bot, KeyRound, Sparkles, Terminal } from "lucide-react";
import { SectionNav } from "@/components/section-nav";
import { workspaceIntegrationsPath } from "@/lib/workspace-paths";

export function IntegrationsNav({ slug }: { slug: string }) {
  return (
    <SectionNav
      label="Integrations"
      links={[
        { href: workspaceIntegrationsPath(slug), label: "AI assistant", icon: Sparkles },
        { href: workspaceIntegrationsPath(slug, "git"), label: "Git", icon: Terminal },
        { href: workspaceIntegrationsPath(slug, "service-accounts"), label: "Service accounts", icon: Bot },
        { href: workspaceIntegrationsPath(slug, "tokens"), label: "Tokens", icon: KeyRound, soon: true },
      ]}
    />
  );
}
