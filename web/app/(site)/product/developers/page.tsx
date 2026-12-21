import type { Metadata } from "next";
import { Caveat } from "next/font/google";
import Link from "next/link";
import { DittoLogo } from "../../_components/ditto-logo";
import { CloneTerminal } from "../../_components/clone-terminal";
import { McpChat } from "../../_components/mcp-connector";
import { PermissionsEditor } from "../../_components/permissions-editor";
import { ReaderPreview } from "../../_components/reader-preview";
import { StickyStory, type StoryChapter } from "../../_components/sticky-story";
import { TypedTerminal, type TerminalLine } from "../../_components/typed-terminal";
import { BLUEPRINT_URL, ClosingCta } from "../../site-chrome";

export const metadata: Metadata = {
  title: "GitFacet for developers — a Git server that enforces permissions per folder, not per repo",
  description:
    "GitFacet adds per-folder read permissions to a Git repository. Each person and each AI agent clones only what they may read, history included, with plain git.",
};


/** The "Trusted by" band under the hero: hidden for now, set to true to show it again. */
const SHOW_TRUSTED_BY = false;

/** Git clients that work with GitFacet unchanged: it is a Git remote like any other. */

/** "Supported by Git" terminal: an ordinary remote, the usual commands. */
const remoteSession: TerminalLine[] = [
  { kind: "cmd", text: "git remote -v" },
  { kind: "out", text: "origin  https://git.gitfacet.com/acme/company.git" },
  { kind: "cmd", text: "git pull && git push" },
  { kind: "comment", text: "# Same commands, same tools. Permissions apply on the server." },
];

/** The home page story, one chapter per promise: Git, permissions, agents, humans. */
const story: StoryChapter[] = [
  {
    name: "Git",
    tone: "git",
    title: "Supported by Git.",
    body: (
      <>
        <p className="gf-lead">
          GitFacet is a Git server. Clone, pull and push over HTTPS: your editor, your agents and your CI keep
          working as they are.
        </p>
        <p className="gf-story-aside">
          Your repo, your code. It stays a standard Git repository you can move to GitHub, GitLab or any other Git
          server whenever you want.
        </p>
        <p className="gf-story-more">
          <Link href="/docs">Read the docs →</Link>
        </p>
      </>
    ),
    visual: (
      <figure className="gf-terminal" aria-label="GitFacet is an ordinary git remote">
        <figcaption>Any existing clone</figcaption>
        <TypedTerminal lines={remoteSession} />
      </figure>
    ),
  },
  {
    name: "Permissions",
    joiner: "with",
    tone: "auth",
    title: "With permissions.",
    body: (
      <>
        <p className="gf-lead">
          One <code>.permissions</code> file <mark className="gf-story-mark">per folder</mark> says who may read,
          write or administer it, per person, group or agent.
        </p>
        <p className="gf-story-aside">
          The rules live in the repository and change through review, like code. What you may not read is not in
          your clone, not even in its history.
        </p>
        <p className="gf-story-more">
          <Link href="/product/permissions">How permissions work →</Link>
        </p>
      </>
    ),
    visual: <PermissionsEditor />,
  },
  {
    name: "Agents",
    joiner: "for",
    tone: "skills",
    title: "For agents.",
    body: (
      <>
        <p className="gf-lead">
          Add GitFacet to Claude, ChatGPT or Cursor as an MCP connector. The assistant reads the company&apos;s
          files as you, so it sees only the folders you may read.
        </p>
        <p className="gf-story-aside">
          You sign in once with OAuth, with no shared API key. Agents that need their own identity clone with
          plain Git.
        </p>
        <p className="gf-story-more">
          <Link href="/product/agents">GitFacet for agents →</Link>
        </p>
      </>
    ),
    visual: <McpChat />,
  },
  {
    name: "Humans",
    joiner: "and",
    tone: "success",
    title: "And humans.",
    body: (
      <>
        <p className="gf-lead">
          Not everyone opens a terminal. In the browser, the same folders read like a Notion page, with no Git to
          learn.
        </p>
        <p className="gf-story-aside">
          The reader applies the same permissions as the clone and the connector, and every page is pinned to a
          commit.
        </p>
        <p className="gf-story-more">
          <Link href="/product/knowledge-base">The knowledge base →</Link>
        </p>
      </>
    ),
    visual: <ReaderPreview />,
  },
];

/**
 * /product/developers: the technical pitch (Git server, .permissions files, MCP, filtered clones),
 * formerly the home page. The home page now leads with the product; this page is where GitHub, the
 * docs and the CLI send developers.
 */
/** The handwritten note back to the product home page, in the same hand as the home page's note. */
const hand = Caveat({ subsets: ["latin"], weight: ["500", "700"] });

export default function DevelopersPage() {
  return (
    <>
      <section className="gf-hero">
        <div className="gf-container gf-hero-grid gf-hero-grid-noted">
          <Link className={`gf-dev-note ${hand.className}`} href="/home">
            Allergic to terminals? <u>Read the version with zero git commands</u> →
          </Link>
          <div>
            <ul className="gf-terms" aria-label="The three requirements GitFacet brings together">
              <li className="gf-term-git">Git-based</li>
              <li className="gf-term-skills">Knowledge</li>
              <li className="gf-term-auth">With authorizations</li>
            </ul>
            <h1>
              <span>Put your knowledge</span>
              <span className="gf-dim">in a Git server with permissions per folder.</span>
            </h1>
            <p className="gf-lead">
              One repository. Your permissions decide what lands in your clone, for people and AI agents alike.{" "}
              <Link href="/manifesto">Read the manifesto →</Link>
            </p>
            <div className="gf-actions">
              <Link className="gf-button gf-button-primary" href="/request-access">
                Create a workspace
              </Link>
            </div>
          </div>
          <CloneTerminal />
        </div>
      </section>

      {SHOW_TRUSTED_BY && (
        <section className="gf-trusted" aria-label="Trusted by">
          <div className="gf-container">
            <p className="gf-trusted-label">Trusted by the teams at</p>
            <ul>
              <li>
                <span className="gf-trusted-wordmark">Ovrsea</span>
              </li>
              <li>
                <DittoLogo />
              </li>
            </ul>
          </div>
        </section>
      )}

      <StickyStory label="Supported by Git, with permissions, for agents and humans" chapters={story} />

      <ClosingCta
        title="Give everyone their facet."
        text="One repository for the whole company, readable by every team and every AI agent within the exact limits of their permissions."
      />
      <p className="gf-container gf-fineprint">
        How it works, and what building it takes: <a href={BLUEPRINT_URL}>the blueprint</a>
      </p>
    </>
  );
}
