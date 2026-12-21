import type { Metadata } from "next";
import { Caveat } from "next/font/google";
import Link from "next/link";
import { currentSession } from "@/lib/server/session";
import { redirect } from "next/navigation";
import { CloneTerminal } from "../_components/clone-terminal";
import { LibraryLens } from "../_components/library-lens";
import { PermissionsEditor } from "../_components/permissions-editor";
import { ReaderPreview } from "../_components/reader-preview";
import { StickyStory, type StoryChapter } from "../_components/sticky-story";
import { ClosingCta } from "../site-chrome";

export const metadata: Metadata = {
  title: "GitFacet — The company knowledge base for people and AI",
  description:
    "Share your team's knowledge, skills and artifacts in one place. Everyone, and every AI they use, sees only the folders they are allowed to. Every change is saved.",
};

/** Handwriting for the note that sends developers to their page. */
const hand = Caveat({ subsets: ["latin"], weight: ["500", "700"] });

/** Plain-language history of a page: what a non-developer sees of the Git log behind it. */
const history = [
  { when: "Today", who: "Alice", what: "Updated the laptop policy" },
  { when: "Yesterday", who: "Support team", what: "Added the refund reply skill" },
  { when: "Dec 12", who: "Bob", what: "Shared the sales playbook with @all" },
  { when: "Dec 3", who: "Alice", what: "Restored last month's onboarding checklist" },
];

/** Assistants and agents reading the same library, each as someone with their own permissions. */
const connected = [
  { name: "Claude", as: "as alice (HR)" },
  { name: "ChatGPT", as: "as bob (sales)" },
  { name: "Cursor", as: "as carol (engineering)" },
  { name: "Claude Code", as: "as carol (engineering)" },
  { name: "support-bot", as: "its own access: support/" },
];

/** The home page story, one chapter per promise: share, permissions, any AI, history. */
const story: StoryChapter[] = [
  {
    name: "Share",
    tone: "skills",
    title: "All in one place.",
    body: (
      <>
        <p className="gf-lead">
          Docs, playbooks, AI skills and finished work live together, a folder per team and a personal space per
          person. In the browser, every page reads like a wiki, with nothing technical to learn.
        </p>
        <p className="gf-story-more">
          <Link href="/product/knowledge-base">The knowledge base →</Link>
        </p>
      </>
    ),
    visual: <ReaderPreview page="sick-leave" />,
  },
  {
    name: "Permissions",
    joiner: "with",
    tone: "auth",
    title: "With permissions.",
    body: (
      <>
        <p className="gf-lead">
          Choose who can read, edit or manage each folder, per person or per team. A folder you can&apos;t read
          doesn&apos;t exist for you, or for your AI.
        </p>
        <p className="gf-story-more">
          <Link href="/product/permissions">How permissions work →</Link>
        </p>
      </>
    ),
    visual: <PermissionsEditor />,
  },
  {
    name: "Any AI",
    joiner: "in",
    tone: "git",
    title: "In any AI.",
    body: (
      <>
        <p className="gf-lead">
          Connect Claude, ChatGPT or Cursor once. Your assistant reads the company&apos;s knowledge as you, so its
          answers stay within your permissions. Coding agents and your own agents get their own access.
        </p>
        <p className="gf-story-more">
          <Link href="/product/agents">GitFacet for AI agents →</Link>
        </p>
      </>
    ),
    visual: (
      <figure className="gf-terminal" aria-label="Example: the assistants and agents connected to one library">
        <figcaption>Connected</figcaption>
        <pre>
          <code>
            {connected.map((c) => (
              <span key={c.name}>
                {c.name.padEnd(14)}
                <span className="tok-comment">{`${c.as}\n`}</span>
              </span>
            ))}
          </code>
        </pre>
      </figure>
    ),
  },
  {
    name: "History",
    joiner: "with",
    tone: "success",
    title: "With history.",
    body: (
      <>
        <p className="gf-lead">
          See who changed what and when, compare versions, and bring back an earlier one. Changes to who can see a
          folder are kept and reviewed too.
        </p>
        <p className="gf-story-more">
          <Link href="/product/security">Security and review →</Link>
        </p>
      </>
    ),
    visual: (
      <figure className="gf-terminal" aria-label="Example: the history of a team's pages">
        <figcaption>History</figcaption>
        <pre>
          <code>
            {history.map((h) => (
              <span key={h.when + h.what}>
                <span className="tok-comment">{h.when.padEnd(10)}</span>
                {`${h.who}: ${h.what}\n`}
              </span>
            ))}
          </code>
        </pre>
      </figure>
    ),
  },
];

/** How teams use GitFacet: share, organize, review. */
const useCases = [
  {
    label: "Share",
    title: "Share the work your AI makes.",
    text: "Skills, prompts, reports and analyses land in one shared place. Use it with any AI.",
    href: "/product/agents",
    link: "Skills and artifacts for every AI",
  },
  {
    label: "Organise",
    title: "Keep it organised.",
    text: "A folder per team and a space per person. Choose who can read, edit or manage each folder: everyone, and their AI, sees only their part.",
    href: "/product/permissions",
    link: "How permissions work",
  },
  {
    label: "Review",
    title: "Review changes before they land.",
    text: "Every edit is saved with who made it and when. Propose a change as a pull request, review the diff, then merge: pages, skills and permissions alike.",
    href: "/product/security",
    link: "Review every change",
  },
];

/** /home: public home page. Signed-in users go straight to their workspace. */
export default async function HomePage({ searchParams }: { searchParams: Promise<{ preview?: string }> }) {
  // In development, /home?preview shows the page to a signed-in user, to iterate on it.
  const preview = process.env.NODE_ENV !== "production" && (await searchParams).preview !== undefined;
  if (!preview && (await currentSession())) redirect("/");

  // .gf-soft: the home page's light, rounded theme (home.css); other pages keep the default one.
  return (
    <div className="gf-soft">
      <section className="gf-hero">
        <div className="gf-container gf-hero-grid">
            <Link className={`gf-dev-note ${hand.className}`} href="/product/developers">
              Tech person? <u>Read for developers</u> →
            </Link>
          <div>
            <p className="gf-label">The company knowledge base for people and AI</p>
            <h1>
              <span>Share your team&apos;s knowledge, skills and artifacts.</span>
              <span className="gf-dim">Control who uses what.</span>
            </h1>
            <p className="gf-lead">
              Docs, playbooks, AI skills and finished work in one place. Each teammate reads them in the browser or
              uses them in Claude, ChatGPT or Cursor, and only sees the folders they&apos;re allowed to. Every change
              is saved.
            </p>
            <div className="gf-actions">
              <Link className="gf-button gf-button-primary" href="/request-access">
                Create your workspace
              </Link>
              <Link className="gf-button" href="/product/permissions">
                See how permissions work
              </Link>
            </div>
          </div>
          <LibraryLens />
        </div>
      </section>

      <section className="gf-section" aria-labelledby="use-cases-title">
        <div className="gf-container">
          <h2 id="use-cases-title">How teams use GitFacet</h2>
          <ul className="gf-cards">
            {useCases.map((u) => (
              <li key={u.label}>
                <p className="gf-label">{u.label}</p>
                <h3>{u.title}</h3>
                <p>{u.text}</p>
                <p className="gf-story-more">
                  <Link href={u.href}>{u.link} →</Link>
                </p>
              </li>
            ))}
          </ul>
        </div>
      </section>

      <StickyStory label="Share, with permissions, in any AI, with history" chapters={story} />

      <section className="gf-section gf-section-alt" aria-labelledby="under-the-hood-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label">Under the hood</p>
            <h2 id="under-the-hood-title">
              It&apos;s just Git <span className="gf-dim">(…but you don&apos;t need to know)</span>
            </h2>
            <p className="gf-lead">
              Your knowledge is a standard Git repository on your own GitHub. Developers clone it with plain{" "}
              <code>git</code>, and each clone holds only the folders that person may read, history included.
            </p>
            <p className="gf-story-more">
              <Link href="/product/developers">GitFacet for developers →</Link>
            </p>
          </div>
          <CloneTerminal />
        </div>
      </section>

      <ClosingCta
        title="Give everyone their facet."
        text="One place for your company's knowledge, readable by every team and every AI within the exact limits of their permissions."
      />
    </div>
  );
}
