import type { Metadata } from "next";
import Link from "next/link";
import { ClosingCta, PageHero } from "../../site-chrome";

export const metadata: Metadata = {
  title: "GitFacet for AI agents — context cut to each agent's job",
  description:
    "Give Claude Code, Codex, Cursor and your own agents one Git repository of skills and docs. Each agent clones only the folders it may read.",
};

const reasons = [
  {
    label: "Plain files",
    title: "Agents already read files best.",
    text: "Coding agents work with grep, diff and blame. Skills are folders of markdown, and AGENTS.md is a file. GitFacet is just a Git server and a facet is a normal clone, so there is nothing new to integrate.",
  },
  {
    label: "Least privilege",
    title: "Each agent is a named principal.",
    text: "Grant support-bot the support folder and the shared skills, nothing else. Its clone holds exactly that, with the history of those folders.",
  },
  {
    label: "Not metered",
    title: "Read as often as it likes.",
    text: "The facet is cloned once and read locally, offline. No per-call credits for an agent that greps the same handbook a thousand times a day.",
  },
];

/** /product/agents: first use case, company context for AI agents. */
export default function AgentsPage() {
  return (
    <>
      <PageHero
        label="For AI agents"
        title={
          <>
            <span>Context for every agent,</span>
            <span className="gf-dim">cut to its job.</span>
          </>
        }
        lead="Keep skills, AGENTS.md files and company docs in one Git repository. Every coding, support or ops agent clones only the folders it may read, and works on them with the tools it already has."
      />

      <section className="gf-section">
        <div className="gf-container">
          <ul className="gf-cards">
            {reasons.map((r) => (
              <li key={r.label}>
                <p className="gf-label">{r.label}</p>
                <h3>{r.title}</h3>
                <p>{r.text}</p>
              </li>
            ))}
          </ul>
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="setup-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label">Setup</p>
            <h2 id="setup-title">One grant per agent, in the folder it needs.</h2>
            <p className="gf-lead">
              Agents are principals like people. Name them in the <code>.permissions</code> file of each folder they
              should read. Shared skills sit at the root; team knowledge stays in its folder.
            </p>
          </div>
          <figure className="gf-terminal" aria-label="Example .permissions granting a support agent read access">
            <figcaption>support/.permissions</figcaption>
            <pre>
              <code>
                {"version: 2\n"}
                {"grants:\n"}
                {'  "@support": write\n'}
                <span className="tok-comment">{"  # The support agent reads this folder, nothing in finance/ or hr/\n"}</span>
                {'  "support-bot": read'}
              </code>
            </pre>
          </figure>
        </div>
      </section>

      <section className="gf-section" aria-labelledby="run-title">
        <div className="gf-container gf-split">
          <figure className="gf-terminal" aria-label="An agent clones its facet">
            <figcaption>CI job · support-bot</figcaption>
            <pre>
              <code>
                <span className="tok-prompt">$ </span>git clone https://git.gitfacet.com/acme/gh/acme-inc/company.git
                {"\n"}
                <span className="tok-prompt">$ </span>ls company
                {"\n"}
                <span className="tok-out">AGENTS.md  skills  support</span>
                {"\n\n"}
                <span className="tok-comment"># Same clone, fresh every run: the agent starts from its facet</span>
                {"\n"}
                <span className="tok-prompt">$ </span>claude -p &quot;answer ticket 4812&quot; --add-dir company
              </code>
            </pre>
          </figure>
          <div>
            <p className="gf-label">Run</p>
            <h2 id="run-title">The agent starts from a clone, not from a token to everything.</h2>
            <p className="gf-lead">
              When an agent can reach everything its token allows, one poisoned document is enough to leak it all. With
              a facet, the worst case is bounded by what that agent may read in the first place.
            </p>
            <p className="gf-note">
              A facet does not stop prompt injection. It limits what an injected agent can reach.{" "}
              <Link href="/product/security">How we think about it →</Link>
            </p>
          </div>
        </div>
      </section>

      <ClosingCta
        title="Give each agent its facet."
        text="Connect a repository from your Git host, add a .permissions file, and point your agent at its clone."
      />
    </>
  );
}
