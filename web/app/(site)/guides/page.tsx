import type { Metadata } from "next";
import Link from "next/link";
import { ArrowUpRight, Clock3 } from "lucide-react";
import { faq, guides } from "@/lib/guides";
import { ClosingCta, PageHero } from "../site-chrome";
import "./guides.css";

export const metadata: Metadata = {
  title: "Setup and migration guides — GitFacet",
  description: "Start a GitFacet workspace or move from Notion, chat, a local agent or Git repositories. Follow a guided setup or copy a prompt for your coding agent.",
};

const engines = [
  ["Claude Code", "CLAUDE.md → AGENTS.md", ".claude/skills"],
  ["Codex", "AGENTS.md", ".agents/skills"],
  ["OpenCode", "AGENTS.md", ".agents/skills or .claude/skills"],
];

export default function GuidesPage() {
  return (
    <>
      <PageHero
        compact
        label="Setup and migration guides"
        title="Where are you coming from?"
        lead={
          <>
            Start fresh or bring what you already have from Notion, Claude, ChatGPT or a local Claude Code folder.
            Add folder permissions to one Git repository or bring several agent repositories together.
            Each guide has a tailored prompt and a full walkthrough if you don’t have a coding agent yet.{" "}
            <a href="#faq">Read the FAQ</a>
          </>
        }
      />
      <section className="gf-section guide-overview" aria-label="Choose a starting point">
        <div className="gf-container">
          <ul className="gf-cards gf-cards-links guide-grid">
            {guides.map((guide) => (
              <li key={guide.slug}>
                <Link href={`/guides/${guide.slug}`}>
                  <span className="gf-label guide-time"><Clock3 size={15} aria-hidden /> {guide.time}<ArrowUpRight size={15} aria-hidden /></span>
                  <h2>{guide.title}</h2>
                  <p>Best if you {guide.audience}</p>
                  <span className="gf-more">{guide.summary}</span>
                </Link>
              </li>
            ))}
          </ul>
          <p className="gf-note">Times are estimates for a first trial with workspace access. Large exports and access reviews take longer.</p>
        </div>
      </section>
      <section className="gf-section gf-section-alt" aria-labelledby="memory-title">
        <div className="gf-container">
          <div className="gf-split">
            <div>
              <p className="gf-label">One folder, several tools</p>
              <h2 id="memory-title">How portable agent memory + GitFacet fit together</h2>
              <p>
                A new session can look up a decision because you saved it in a file. <code>AGENTS.md</code> tells the
                agent where to look. A skill describes how to repeat a task and check the result.
              </p>
              <p>
                GitFacet uses <code>.org/</code> for people, service accounts and groups. Each folder’s{" "}
                <code>.permissions</code> determines who gets its contents and history in their copy, called a clone.
                Only the default branch is served.
              </p>
            </div>
            <figure className="gf-terminal guide-tree">
              <figcaption>my-workspace/</figcaption>
              <pre><code>{`AGENTS.md                   Rules and index
CLAUDE.md                   @AGENTS.md
knowledge/                  Facts and decisions
skills/<name>/SKILL.md      A repeatable task
.org/identities.yaml        People and agents
.org/groups/                Teams
<folder>/.permissions       Folder access
.gitignore                  Local exclusions

`}<span className="tok-ok">{`.claude/skills -> ../skills
.agents/skills -> ../skills`}</span></code></pre>
            </figure>
          </div>
          <dl className="guide-engines">
            {engines.map(([name, instructions, skills]) => (
              <div key={name}>
                <dt>{name}</dt>
                <dd>Reads {instructions}</dd>
                <dd>Finds skills in {skills}</dd>
              </div>
            ))}
          </dl>
          <p className="gf-note">
            Open the same cloned folder in any of these tools. Create the two skill links locally in each clone and
            ignore them in Git. GitFacet rejects symlinks on push by default. If Windows blocks links, list the skill paths in AGENTS.md.
          </p>
        </div>
      </section>
      <section id="faq" className="gf-section guide-faq" aria-labelledby="faq-title">
        <div className="gf-container guide-columns">
          <h2 id="faq-title">Onboarding &amp; migration FAQ</h2>
          <div className="guide-questions">
            {faq.map(({ id, question, answer, link }) => (
              <details key={id} id={id}>
                <summary>{question}</summary>
                <p>
                  {answer}{" "}
                  {link &&
                    (link.href.startsWith("http") ? (
                      <a href={link.href} rel="noopener">{link.label} →</a>
                    ) : (
                      <Link href={link.href}>{link.label} →</Link>
                    ))}
                </p>
              </details>
            ))}
          </div>
        </div>
      </section>
      <ClosingCta title="Start with one decision." text="Create a workspace, save a note and ask a new session to find it." />
    </>
  );
}
