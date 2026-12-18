import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import type { ReactNode } from "react";
import { briefPrompt, connection, guides, recallPrompt, troubleshooting, type Guide } from "@/lib/guides";
import { ClosingCta, PageHero } from "../../site-chrome";
import { PromptBox } from "../_components/prompt-box";
import { TutorialTabs } from "../_components/tutorial-tabs";
import "../guides.css";

type Props = { params: Promise<{ slug: string }> };

async function getGuide({ params }: Props) {
  const { slug } = await params;
  const guide = guides.find((item) => item.slug === slug);
  if (!guide) notFound();
  return guide;
}

export async function generateMetadata(props: Props): Promise<Metadata> {
  const guide = await getGuide(props);
  return { title: `${guide.title} — GitFacet guides`, description: guide.summary };
}

function Step({ number, title, children }: { number: number; title: string; children: ReactNode }) {
  return (
    <section className="guide-step">
      <h3><span className="gf-label">Step {number}</span>{title}</h3>
      <div>{children}</div>
    </section>
  );
}

function Prepare({ guide }: { guide: Guide }) {
  return (
    <>
      <ol className="guide-list">{guide.prepare.map((line) => <li key={line}>{line}</li>)}</ol>
      {guide.slug === "from-claude-chat" && (
        <>
          <PromptBox title="Write my agent brief · Claude or ChatGPT chat" text={briefPrompt} />
          <h4>What will happen</h4>
          <ol className="guide-list">
            <li>Answer up to five short questions if your chat needs context.</li>
            <li>You’ll get an “Agent brief” with decisions, sources, preferences and tasks. Check the dates and fix anything wrong.</li>
            <li>Copy the reviewed block. You’ll put it in the setup prompt in place of the brief placeholder.</li>
          </ol>
        </>
      )}
    </>
  );
}

function Setup({ guide, starter = false }: { guide: Guide; starter?: boolean }) {
  return (
    <>
      <p>
        Copy the prompt into your coding agent. Before sending, replace every highlighted part in brackets.
        Use the workspace name from your GitFacet URL for <code>[workspace]</code>. If your repository has a different
        name, replace the full example address with the clone URL from GitFacet.
      </p>
      <PromptBox title="Set up my workspace · coding agent" text={starter ? guide.starter.prompt : guide.agent.prompt} />
      <h4>{starter ? "What will happen" : "What your agent will do"}</h4>
      <ol className="guide-list">
        <li>Check Git, which records versions, and gfct, which signs you in. Approve an installation only if the explanation makes sense.</li>
        <li>Open GitFacet in your browser if needed. Check the account and approve there. Then the agent downloads your workspace into this folder.</li>
        <li>{guide.action}</li>
        <li>Show you the access plan and edits. After approval, push the rules and test them before sharing sensitive material. Review the final list of saved files.</li>
      </ol>
    </>
  );
}

function Verify({ guide }: { guide: Guide }) {
  return (
    <>
      <PromptBox title="Check recall · new session" text={recallPrompt} />
      <ul className="gf-checklist">
        <li>Look for AGENTS.md, a fact with its source and the path to a real SKILL.md under skills/. Compare the example with the written steps.</li>
        {guide.verification.map((check) => <li key={check}>{check}</li>)}
      </ul>
      {guide.slug === "from-claude-chat" && (
        <p>Optional — open <Link href="/integrations">Integrations</Link> to connect regular Claude or ChatGPT through read-only MCP. Ask it to find the same decision.</p>
      )}
    </>
  );
}

function AgentTrack({ guide }: { guide: Guide }) {
  return (
    <>
      <p className="guide-intro">For Claude Code, Codex, Cursor, OpenCode, or any local coding agent.</p>
      <Step number={1} title="Create a new working folder">
        <p>Create a fresh folder outside any existing repository and open it in your coding agent. Keep it empty for the clone.</p>
        <PromptBox command title="Terminal" text="mkdir my-workspace && cd my-workspace" />
        {guide.slug !== "from-scratch" && guide.slug !== "from-claude-chat" && (
          <p>Keep source folders and exports elsewhere as backups. Reference their paths from the new folder and allow read access only to the material you intend to move.</p>
        )}
        <Prepare guide={guide} />
      </Step>
      <Step number={2} title="Optional — install the GitFacet skill">
        <p>Run one of these outside the empty folder. Choose a user-wide install if prompted. You can skip this step. The setup prompt also asks the agent to read <a href={connection.skillUrl}>{connection.skillUrl}</a> directly.</p>
        <PromptBox command title="Skills CLI" text={connection.skillCommand} />
        <PromptBox command title="Alternative · curl" text={connection.skillCurlCommand} />
      </Step>
      <Step number={3} title="Paste this English prompt"><Setup guide={guide} /></Step>
      <Step number={4} title="Verify your workspace">
        <p>Open a fresh agent session in the same folder and run this check without pasting the previous conversation.</p>
        <Verify guide={guide} />
      </Step>
    </>
  );
}

function StarterTrack({ guide }: { guide: Guide }) {
  return (
    <>
      <p className="guide-intro">Step-by-step setup inspired by Agent Ground — no terminal or coding experience needed.</p>
      <div className="gf-ba guide-before">
        <div>
          <h3>What you need</h3>
          <p>A paid Claude plan and the <a href="https://claude.com/download" rel="noopener">Claude desktop app</a>, or ChatGPT Plus or Pro and Codex in the ChatGPT desktop app.</p>
          <p>A <Link href="/request-access">GitFacet workspace</Link> you administer. Check your organization’s data policy before giving an agent work documents.</p>
        </div>
        <div data-after>
          <h3>One safety rule</h3>
          <p><strong>Never paste a password, key, or token into a chat. Sign-ins always happen in your browser.</strong></p>
          <p>Read requests before you approve them. If something is unclear, stop and ask what the command will do.</p>
        </div>
      </div>
      <h3>Four words used in this guide</h3>
      <dl className="guide-words">
        <div><dt>Claude Code</dt><dd>The part of Claude that can read and edit a folder on your computer.</dd></div>
        <div><dt>Workspace folder</dt><dd>Your local copy of the notes, instructions and processes you keep in GitFacet.</dd></div>
        <div><dt>Skill</dt><dd>A written recipe for a task, including how to check the result.</dd></div>
        <div><dt>Facet (.permissions)</dt><dd>The part of a repository you can see. Each folder’s .permissions file sets access.</dd></div>
      </dl>
      <Step number={1} title="Download and open Claude">
        <p>Get the <a href="https://claude.com/download" rel="noopener">Claude desktop app</a>, open it and sign in. If you prefer ChatGPT, open its desktop app and choose Codex for the folder steps.</p>
      </Step>
      <Step number={2} title="Prepare your starting material"><Prepare guide={guide} /></Step>
      <Step number={3} title="Create an empty folder">
        <p>Use Finder or File Explorer to create <code>my-workspace</code> in a local folder such as Documents. Check it’s outside iCloud, OneDrive and Dropbox. GitFacet keeps a backup and version history for the changes you push.</p>
        {guide.slug !== "from-scratch" && guide.slug !== "from-claude-chat" && (
          <p>Leave originals in their own location. Give the agent the path to the material you want to move and keep the original as a backup.</p>
        )}
      </Step>
      <Step number={4} title="Open that folder in Claude Code">
        <p>Click <strong>Code</strong> at the top of the Claude desktop sidebar. Choose <strong>This computer</strong> or <strong>Local</strong>, then the folder button → <strong>Open folder</strong> → <strong>my-workspace</strong>. Trust the folder only after checking its location.</p>
        <p className="gf-note">Tip — choose <strong>Accept edits</strong> near the message box to allow file edits while keeping prompts for commands that need approval.</p>
      </Step>
      <Step number={5} title="Paste the setup prompt"><Setup guide={guide} starter /></Step>
      <Step number={6} title="Test it in a new session">
        <p>Click <strong>New session</strong> on the same <code>my-workspace</code> folder. Paste this short test without telling the agent the answer.</p>
        <Verify guide={guide} />
      </Step>
      <section className="guide-columns">
        <h3>If you’re stuck</h3>
        <div className="guide-questions">
          {troubleshooting.map(({ id, question, answer }) => (
            <details key={id}><summary>{question}</summary><p>{answer}</p></details>
          ))}
        </div>
      </section>
    </>
  );
}

export default async function TutorialPage(props: Props) {
  const guide = await getGuide(props);
  return (
    <>
      <nav className="gf-container guide-crumb" aria-label="Breadcrumb">
        <Link href="/guides">Guides</Link> / <span aria-current="page">{guide.title}</span>
      </nav>
      <PageHero compact label={`Setup guide · ${guide.time}`} title={guide.title} lead={guide.summary} />
      <section className="gf-section guide-overview">
        <div className="gf-container guide-overview-grid">
          <div>
            <h2>Who this is for</h2>
            <p>Best if you {guide.audience}</p>
            <h3>Prerequisites</h3>
            <p>{guide.prerequisite} <Link href="/request-access">Create a GitFacet workspace</Link> or use one where you can administer the repository and target folders. Copy its clone URL.</p>
          </div>
          <div>
            <h2>What you’ll have at the end</h2>
            <ul className="gf-checklist">{guide.outcomes.map((item) => <li key={item}>{item}</li>)}</ul>
          </div>
          <figure className="gf-terminal guide-tree">
            <figcaption>my-workspace/ · example</figcaption>
            <pre><code>{`AGENTS.md  CLAUDE.md\n.org/identities.yaml\n.permissions\n`}<span className="tok-ok">{guide.layout}</span></code></pre>
          </figure>
        </div>
      </section>
      <section className="gf-section guide-track" aria-label="Setup instructions">
        <div className="gf-container">
          <TutorialTabs agent={<AgentTrack guide={guide} />} starter={<StarterTrack guide={guide} />} />
        </div>
      </section>
      <nav className="gf-section gf-section-alt guide-other" aria-label="Other starting points">
        <div className="gf-container guide-columns">
          <div>
            <h2>Other starting points</h2>
            <Link href="/guides">← All guides</Link> · <Link href="/docs">Permissions docs</Link>
          </div>
          <ul>{guides.filter((other) => other.slug !== guide.slug).map(({ slug, title }) => (
            <li key={slug}><Link href={`/guides/${slug}`}>{title} →</Link></li>
          ))}</ul>
        </div>
      </nav>
      <ClosingCta title="Ready to try it?" text="Start with a small example and check each person’s view before inviting the rest of the team." />
    </>
  );
}
