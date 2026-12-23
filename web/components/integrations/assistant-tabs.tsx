"use client";

import { ExternalLink } from "lucide-react";
import { CopyCommand } from "@/components/dashboard/copy-command";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";

/** Vendor menus move often: the date the steps below were last checked against each vendor's help. */
export const STEPS_CHECKED = "December 2026";

function Steps({ children }: { children: React.ReactNode }) {
  return <ol className="list-decimal space-y-2 pl-5 text-sm leading-6 marker:text-muted-foreground">{children}</ol>;
}

function Note({ children }: { children: React.ReactNode }) {
  return <p className="rounded-md bg-muted/70 px-3 py-2 text-sm text-muted-foreground">{children}</p>;
}

function VendorLink({ href, children }: { href: string; children: React.ReactNode }) {
  return (
    <a href={href} target="_blank" rel="noreferrer noopener" className="inline-flex items-center gap-1 text-sm underline underline-offset-4">
      {children}
      <ExternalLink className="size-3.5" />
    </a>
  );
}

const B = ({ children }: { children: React.ReactNode }) => <span className="font-medium text-foreground">{children}</span>;

/** Step-by-step instructions to add the connector in Claude, ChatGPT or another MCP client. */
export function AssistantTabs({ url, metadataUrl }: { url: string; metadataUrl: string }) {
  const json = JSON.stringify({ mcpServers: { gitfacet: { url } } }, null, 2);
  return (
    <Tabs defaultValue="claude">
      <TabsList aria-label="Assistant">
        <TabsTrigger value="claude">Claude</TabsTrigger>
        <TabsTrigger value="chatgpt">ChatGPT</TabsTrigger>
        <TabsTrigger value="other">Other MCP clients</TabsTrigger>
      </TabsList>

      <TabsContent value="claude" className="space-y-4">
        <Steps>
          <li>
            In Claude (web or desktop app), open <B>Customize</B>, then <B>Connectors</B>.
          </li>
          <li>
            Choose <B>Add custom connector</B>, name it <B>GitFacet</B>, and paste the address above. Leave the advanced OAuth fields empty.
          </li>
          <li>
            Select <B>Connect</B>. A GitFacet window opens: sign in, then approve the connection.
          </li>
          <li>In a new conversation, turn the GitFacet connector on and ask your question, for example &ldquo;What is our holiday policy?&rdquo;.</li>
        </Steps>
        <Note>
          On Claude Team and Enterprise plans, an owner adds the custom connector once for the organization (in the organization&apos;s connector settings).
          Each person then opens <B>Connectors</B>, finds GitFacet and selects <B>Connect</B> to sign in with their own account. The free plan allows one custom connector.
        </Note>
        <VendorLink href="https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp">Claude help: custom connectors</VendorLink>
      </TabsContent>

      <TabsContent value="chatgpt" className="space-y-4">
        <Steps>
          <li>
            In ChatGPT on the web, open <B>Settings</B>, then the <B>Apps</B> section (called Connectors or Plugins in some versions), then <B>Advanced settings</B>, and turn on <B>Developer mode</B>.
          </li>
          <li>
            Choose <B>Create</B>, name it <B>GitFacet</B>, paste the address above as the MCP server URL, and choose <B>OAuth</B> as the authentication.
          </li>
          <li>Save. A GitFacet window opens: sign in, then approve the connection.</li>
          <li>In a conversation, open the tools menu, turn GitFacet on, and ask your question. Deep research can use GitFacet too.</li>
        </Steps>
        <Note>
          Developer mode is offered on paid ChatGPT plans, not the free one. In a Business or Enterprise workspace, an admin may first have to allow custom connectors in the workspace&apos;s permission settings.
        </Note>
        <VendorLink href="https://developers.openai.com/api/docs/mcp">OpenAI: MCP servers in ChatGPT</VendorLink>
      </TabsContent>

      <TabsContent value="other" className="space-y-4">
        <dl className="grid gap-x-4 gap-y-2 text-sm sm:grid-cols-[10rem_1fr]">
          <dt className="text-muted-foreground">Transport</dt>
          <dd>Streamable HTTP, at the address above</dd>
          <dt className="text-muted-foreground">Authentication</dt>
          <dd>OAuth 2.1 with PKCE; clients register themselves (dynamic client registration)</dd>
          <dt className="text-muted-foreground">Discovery</dt>
          <dd className="break-all font-mono text-xs leading-6">{metadataUrl}</dd>
          <dt className="text-muted-foreground">Tools</dt>
          <dd>
            <code className="font-mono text-xs">list_skills</code>, <code className="font-mono text-xs">search</code>, <code className="font-mono text-xs">fetch</code>, <code className="font-mono text-xs">list_repositories</code>,{" "}
            <code className="font-mono text-xs">list_files</code>, branch and pull request reads.
            Grant <code className="font-mono text-xs">pulls:write</code> separately to allow PR creation, comments, reviews, closing and merging as you.
          </dd>
        </dl>
        <div className="space-y-2">
          <p className="text-sm font-medium">Claude Code</p>
          <CopyCommand command={`claude mcp add --transport http gitfacet ${url}`} />
        </div>
        <div className="space-y-2">
          <p className="text-sm font-medium">Cursor, and other clients configured with an mcpServers file</p>
          <CopyCommand command={json} />
        </div>
        <Note>The first call opens a browser window to sign in to GitFacet and approve the client.</Note>
      </TabsContent>
      <p className="text-xs text-muted-foreground">Steps last checked in {STEPS_CHECKED}. Menus in each assistant can change; its own help page has the latest wording.</p>
    </Tabs>
  );
}
