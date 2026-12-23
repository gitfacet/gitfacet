"use client";

import { Bot, Terminal } from "lucide-react";
import { CopyCommand } from "@/components/dashboard/copy-command";
import { CopyBlock } from "@/components/docs/copy-block";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import type { RepoConnectPlan } from "@/lib/commands";

function StepNumber({ step }: { step: number }) {
  return (
    <span className="flex size-5 shrink-0 items-center justify-center rounded-full border bg-muted text-xs font-medium text-foreground">
      {step}
    </span>
  );
}

/** Two ways to connect Git to a repository: one prompt for a coding agent, or CLI commands to run by hand. */
export function ConnectRepo({
  plan,
  defaultTab = "agent",
}: {
  plan: RepoConnectPlan;
  defaultTab?: "agent" | "manual";
}) {
  return (
    <Tabs defaultValue={defaultTab}>
      <TabsList aria-label="Setup method" className="max-w-full justify-start overflow-x-auto">
        <TabsTrigger value="agent">
          <Bot />
          Start with a coding agent
        </TabsTrigger>
        <TabsTrigger value="manual">
          <Terminal />
          Set up manually
        </TabsTrigger>
      </TabsList>

      <TabsContent value="agent" className="space-y-2.5 pt-1">
        <div className="space-y-0.5">
          <p className="text-sm font-medium leading-5">Paste this prompt into your coding agent</p>
          <p className="text-xs text-muted-foreground">
            Use Claude Code, Codex, Cursor or a similar coding agent. The Claude and ChatGPT chat apps don&apos;t have
            the permissions this setup needs.
          </p>
        </div>
        <CopyBlock text={plan.agentPrompt} label="Copy prompt" wrap maxHeight="22rem" />
        <p className="text-xs text-muted-foreground">
          You sign in under your own account: your browser opens once, or the agent shows a one-time code to approve
          at <code className="font-mono">/device</code>.
        </p>
      </TabsContent>

      <TabsContent value="manual" className="space-y-5 pt-1">
        <ol className="space-y-5">
          <li className="space-y-2.5">
            <div className="flex items-start gap-2.5">
              <StepNumber step={1} />
              <div className="space-y-0.5">
                <p className="text-sm font-medium leading-5">
                  Install the GitFacet CLI (<code className="font-mono text-xs">gfct</code>)
                </p>
                <p className="text-xs text-muted-foreground">
                  Required once per machine so Git can sign in to your workspace.
                </p>
              </div>
            </div>
            <div className="space-y-2 pl-7">
              <div className="space-y-1">
                <p className="text-xs font-medium text-muted-foreground">Homebrew (macOS &amp; Linux)</p>
                <CopyCommand command={plan.installBrew} />
              </div>
              <div className="space-y-1">
                <p className="text-xs font-medium text-muted-foreground">Without Homebrew (Linux / CI)</p>
                <CopyCommand command={plan.installScript} />
              </div>
            </div>
          </li>

          <li className="space-y-2.5">
            <div className="flex items-start gap-2.5">
              <StepNumber step={2} />
              <div className="space-y-0.5">
                <p className="text-sm font-medium leading-5">Sign in to connect Git</p>
                <p className="text-xs text-muted-foreground">
                  Opens your browser once and configures Git&apos;s credential helper for{" "}
                  <code className="font-mono">{plan.gatewayOrigin}</code> only.
                </p>
              </div>
            </div>
            <div className="space-y-1.5 pl-7">
              <CopyCommand command={plan.loginCommand} />
              <p className="text-xs text-muted-foreground">
                On a remote machine or container without a browser, add{" "}
                <code className="font-mono">--device</code>.
              </p>
            </div>
          </li>

          <li className="space-y-2.5">
            <div className="flex items-start gap-2.5">
              <StepNumber step={3} />
              <div className="space-y-0.5">
                <p className="text-sm font-medium leading-5">Clone your repository</p>
                <p className="text-xs text-muted-foreground">
                  You receive only the folders your <code className="font-mono">.permissions</code> rules
                  allow. Commit and push with standard <code className="font-mono">git</code>.
                </p>
              </div>
            </div>
            <div className="pl-7">
              <CopyCommand command={plan.cloneCommand} />
            </div>
          </li>
        </ol>
      </TabsContent>
    </Tabs>
  );
}
