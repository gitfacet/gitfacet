import type { Metadata } from "next";
import Link from "next/link";
import { ClosingCta, PageHero } from "../../site-chrome";

export const metadata: Metadata = {
  title: "GitFacet memory — what your agents learn, scoped and reviewable in Git",
  description:
    "AI agents write what they learn back to the same Git repository as your knowledge base. Each agent writes only where it may, every memory is a commit, and the useful ones are promoted through review.",
};

const properties = [
  {
    label: "Scoped",
    title: "Each agent writes where it may.",
    text: "Write access is checked on every push, folder by folder. An agent's memory folder is readable only by the identities you name, so nothing it writes leaks into another facet.",
  },
  {
    label: "Reviewable",
    title: "Every memory is a commit.",
    text: "See what an agent learned with git log, check it with diff and blame, and revert a wrong lesson like any other change.",
  },
  {
    label: "Shared",
    title: "People and agents read the same files.",
    text: "Memory is plain Markdown next to your docs. A person greps it, another agent clones it, with the permissions of each reader.",
  },
];

const loop = [
  {
    n: "01",
    title: "The agent reads its facet",
    text: "It clones the knowledge base folders it may read, plus its own memory folder.",
  },
  {
    n: "02",
    title: "It writes what it learned",
    text: "It commits notes, fixes and lessons to its memory folder and pushes. The push is checked against .permissions.",
  },
  {
    n: "03",
    title: "A person promotes the best of it",
    text: "A useful lesson moves into the knowledge base through a commit on main, checked by GitFacet before it is accepted.",
  },
];

/** /product/memory: GitFacet as the write side of company context, memory for agents. */
export default function MemoryPage() {
  return (
    <>
      <PageHero
        label="Memory"
        title={
          <>
            <span>What your agents learn,</span>
            <span className="gf-dim">kept where you can review it.</span>
          </>
        }
        lead="The knowledge base is what your company knows. Memory is what your agents learn while they work. GitFacet keeps both in one Git repository, under the same per-folder permissions, so memory is never an opaque store."
      />

      <section className="gf-section">
        <div className="gf-container">
          <ul className="gf-cards">
            {properties.map((p) => (
              <li key={p.label}>
                <p className="gf-label">{p.label}</p>
                <h3>{p.title}</h3>
                <p>{p.text}</p>
              </li>
            ))}
          </ul>
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="write-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label">Write</p>
            <h2 id="write-title">Memory is a folder the agent may write to.</h2>
            <p className="gf-lead">
              Give each agent write access to its own memory folder, and read access to the knowledge it needs. Who may
              read that memory is written next to it, in a <code>.permissions</code> file under review.
            </p>
          </div>
          <figure className="gf-terminal" aria-label="An agent commits what it learned to its memory folder">
            <figcaption>CI job · support-bot</figcaption>
            <pre>
              <code>
                <span className="tok-prompt">$ </span>cat memory/support-bot/.permissions
                {"\n"}
                {"version: 2\n"}
                {"grants:\n"}
                {'  "support-bot": write\n'}
                {'  "@support": read\n\n'}
                <span className="tok-prompt">$ </span>git commit -am &quot;memory: refunds over 90 days need a manager&quot;
                {"\n"}
                <span className="tok-prompt">$ </span>git push
                {"\n"}
                <span className="tok-comment"># Checked on push: support-bot may write here, nowhere else</span>
              </code>
            </pre>
          </figure>
        </div>
      </section>

      <section className="gf-section" aria-labelledby="loop-title">
        <div className="gf-container">
          <p className="gf-label">The loop</p>
          <h2 id="loop-title">From memory to knowledge, through review.</h2>
          <ol className="gf-steps">
            {loop.map((s) => (
              <li key={s.n}>
                <p className="gf-label">{s.n}</p>
                <h3>{s.title}</h3>
                <p>{s.text}</p>
              </li>
            ))}
          </ol>
          <p className="gf-note">
            Memory here means files, not recall: GitFacet does not summarize or embed what agents write. Your agent
            decides what to remember; GitFacet decides who may read it. <Link href="/product/agents">GitFacet for agents →</Link>
          </p>
        </div>
      </section>

      <ClosingCta
        title="Give your agents a memory you can audit."
        text="Connect a repository from your Git host, give each agent a memory folder, and review what they learn as commits."
      />
    </>
  );
}
