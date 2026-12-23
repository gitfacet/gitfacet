"use client";

import { Bot, ExternalLink, Terminal } from "lucide-react";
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

/** Interactive CLI installation, sign-in, Agent Skill, and AI coding agent prompt for connecting Git to a repository. */
export function ConnectRepo({
  plan,
  defaultTab = "manual",
}: {
  plan: RepoConnectPlan;
  defaultTab?: "manual" | "agent";
}) {
  return (
    <Tabs defaultValue={defaultTab}>
      <TabsList aria-label="Setup method" className="max-w-full justify-start overflow-x-auto">
        <TabsTrigger value="manual">
          <Terminal />
          Set up manually
        </TabsTrigger>
        <TabsTrigger value="agent">
          <Bot />
          Start with an AI agent
        </TabsTrigger>
      </TabsList>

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

      <TabsContent value="agent" className="space-y-5 pt-1">
        <ol className="space-y-5">
          <li className="space-y-2.5">
            <div className="flex items-start gap-2.5">
              <StepNumber step={1} />
              <div className="space-y-0.5">
                <p className="text-sm font-medium leading-5">Install the GitFacet skill</p>
                <p className="text-xs text-muted-foreground">
                  Gives Claude Code, Codex, Cursor, and other coding agents durable instructions for{" "}
                  <code className="font-mono">gfct</code> and <code className="font-mono">.permissions</code>.{" "}
                  <a
                    href={plan.skillUrl}
                    target="_blank"
                    rel="noreferrer"
                    className="inline-flex items-center gap-1 font-medium text-foreground underline underline-offset-4"
                  >
                    View SKILL.md <ExternalLink className="size-3" />
                  </a>
                </p>
              </div>
            </div>
            <div className="space-y-2 pl-7">
              <div className="space-y-1">
                <p className="text-xs font-medium text-muted-foreground">With npx skills (Claude Code, Codex, Cursor…)</p>
                <CopyCommand command={plan.skillCommand} />
              </div>
              <div className="space-y-1">
                <p className="text-xs font-medium text-muted-foreground">Without npx</p>
                <CopyCommand command={plan.skillCurlCommand} />
              </div>
            </div>
          </li>

          <li className="space-y-2.5">
            <div className="flex items-start gap-2.5">
              <StepNumber step={2} />
              <div className="space-y-0.5">
                <p className="text-sm font-medium leading-5">Start with a setup prompt</p>
                <p className="text-xs text-muted-foreground">
                  Paste this prompt into your coding agent. It installs <code className="font-mono">gfct</code> if needed,
                  connects Git to <span className="font-mono text-foreground">{plan.repoName}</span>, clones the
                  repository, and gets you ready to work.
                </p>
              </div>
            </div>
            <div className="space-y-2 pl-7">
              <CopyBlock text={plan.agentPrompt} label="Copy prompt" wrap maxHeight="22rem" />
              <p className="text-xs text-muted-foreground">
                Sign-in still happens under your own account: your browser will open once, or the agent will
                show a one-time code to approve at <code className="font-mono">/device</code>.
              </p>
            </div>
          </li>
        </ol>
      </TabsContent>
    </Tabs>
  );
}
