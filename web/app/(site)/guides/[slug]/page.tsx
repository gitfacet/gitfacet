import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import type { ReactNode } from "react";
import { briefPrompt, guides, recallPrompt, troubleshooting, type Guide } from "@/lib/guides";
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

function Setup({ guide, starter = false }: { guide: Guide; starter?: boolean }) {
  return (
    <>
      <p>Paste this prompt as-is. Your agent will ask the questions it needs before it creates or changes anything.</p>
      <PromptBox title="Set up my workspace · coding agent" text={starter ? guide.starter.prompt : guide.agent.prompt} />
      {starter && (
        <>
          <h4>What will happen</h4>
          <ul className="guide-list">
            <li>The agent will explain Git and gfct, ask permission, install missing tools and read the GitFacet skill.</li>
            <li>It will ask for your local folder, workspace URL and scenario details one question at a time, then sign in through your browser and clone the workspace.</li>
            <li>It will build the portable memory files, review the access table with you and push rules before any sensitive material.</li>
            <li>It will verify filtered clones, summarize every file and leave you a recall test for a new session.</li>
          </ul>
        </>
      )}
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
      <p className="guide-intro">Open Claude Code, Codex, Cursor, OpenCode, or any coding agent and paste this prompt. Your agent will ask what it needs, create the folder, install <code>gfct</code> and the GitFacet skill, sign you in, and set everything up.</p>
      <Step number={1} title="Paste this prompt">
        <Setup guide={guide} />
        {guide.slug === "from-claude-chat" && (
          <details className="guide-stuck">
            <summary><h3>Optional: export prompt for regular Claude or ChatGPT</h3></summary>
            <p>Paste this in a regular Claude or ChatGPT chat first if you want it to bundle your existing skills, instructions and memory into one Markdown block before handing it to your coding agent.</p>
            <PromptBox title="Export my skills and memory · regular chat" text={briefPrompt} />
          </details>
        )}
        <h4>What your agent will handle</h4>
        <ul className="guide-list">
          <li>Ask for your folder location, workspace URL and scenario details one question at a time before making changes.</li>
          <li>Explain and install Git, <code>gfct</code>, and the GitFacet skill after asking permission, then sign in through your browser and clone the workspace.</li>
          <li>Build the portable workspace layout, strict folder permissions and scenario-specific Markdown and skills.</li>
          <li>Review the access table, push rules first, test filtered clones, summarize every file and keep originals safe.</li>
        </ul>
      </Step>
      <Step number={2} title="Verify in a new session">
        <p>Open a fresh session in the same workspace folder and paste the recall test without sharing the answer.</p>
        <Verify guide={guide} />
      </Step>
    </>
  );
}

function StarterTrack({ guide }: { guide: Guide }) {
  const fromClaudeChat = guide.slug === "from-claude-chat";
  return (
    <>
      <p className="guide-intro">Step-by-step setup with no terminal or coding experience needed.</p>
      <div className="gf-ba guide-before">
        <div>
          <h3>What you need</h3>
          <p>A paid Claude plan and the <a href="https://claude.com/download" rel="noopener">Claude desktop app</a>, or ChatGPT Plus or Pro and Codex in the <a href="https://chatgpt.com/download" rel="noopener">ChatGPT desktop app</a>.</p>
          <p>A <Link href="/sign-up">GitFacet workspace</Link> you administer (we approve new accounts before their first workspace). Check your organization’s data policy before giving an agent work documents.</p>
        </div>
        <div data-after>
          <h3>One safety rule</h3>
          <p><strong>Never paste a password, key, or token into a chat. Sign-ins always happen in your browser.</strong></p>
          <p>Read requests before you approve them. If something is unclear, stop and ask what the command will do.</p>
        </div>
      </div>
      <h3>Four words used in this guide</h3>
      <dl className="guide-words">
        <div><dt>Claude Code / Codex</dt><dd>A coding agent that can read and edit a folder on your computer.</dd></div>
        <div><dt>Workspace folder</dt><dd>Your local copy of the notes, instructions and processes you keep in GitFacet.</dd></div>
        <div><dt>Skill</dt><dd>A written recipe for a task, including how to check the result.</dd></div>
        <div><dt>Facet (.permissions)</dt><dd>The part of a repository you can see. Each folder’s .permissions file sets access.</dd></div>
      </dl>
      <Step number={1} title="Install a coding agent (pick one)">
        <p><strong>Claude Code:</strong> install the <a href="https://claude.com/download" rel="noopener">Claude desktop app</a> (paid Claude plan), sign in, click <strong>Code</strong> in the sidebar, and choose <strong>This computer</strong> or <strong>Local</strong>.</p>
        <p><strong>Codex:</strong> or install the <a href="https://chatgpt.com/download" rel="noopener">ChatGPT desktop app</a> (Plus or Pro), sign in, and choose <strong>Codex</strong>.</p>
        <p className="gf-note">Tip — set the mode next to the message box to <strong>Accept edits</strong> so it edits files smoothly while still asking before running commands.</p>
      </Step>
      {fromClaudeChat && (
        <Step number={2} title="Export your existing skills and memory from regular Claude or ChatGPT">
          <p>Paste this one-click export prompt in a regular Claude or ChatGPT chat, review the output, and copy it for the next step.</p>
          <PromptBox title="Export my skills and memory · regular chat" text={briefPrompt} />
          <ol className="guide-list">
            <li>Review the Agent brief and remove anything private or incorrect.</li>
            <li>Keep the sources, dates and uncertainties so your coding agent can preserve them accurately.</li>
          </ol>
        </Step>
      )}
      <Step number={fromClaudeChat ? 3 : 2} title="Paste this prompt in Claude Code or Codex">
        <Setup guide={guide} starter />
      </Step>
      <Step number={fromClaudeChat ? 4 : 3} title="Test it in a new session">
        <p>Open a New session in Claude Code or Codex on the workspace folder and paste this recall test without telling the agent the answer.</p>
        <Verify guide={guide} />
      </Step>
      <details className="guide-stuck">
        <summary><h3>If you’re stuck</h3></summary>
        <div className="guide-questions">
          {troubleshooting.map(({ id, question, answer }) => (
            <details key={id}><summary>{question}</summary><p>{answer}</p></details>
          ))}
        </div>
      </details>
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
            <p>{guide.prerequisite} <Link href="/sign-up">Create a GitFacet account</Link> and, once we approve it, a workspace, or use one where you can administer the repository and target folders. Copy its clone URL.</p>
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
