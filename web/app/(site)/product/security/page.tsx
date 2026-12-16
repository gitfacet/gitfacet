import type { Metadata } from "next";
import { BLUEPRINT_URL, CLOUD_ANSWERS_URL, ClosingCta, PageHero } from "../../site-chrome";

export const metadata: Metadata = {
  title: "GitFacet security — SOC 2-ready knowledge management",
  description:
    "How GitFacet enforces read permissions at clone time, how it helps you meet and evidence SOC 2 access controls, and what it does not do.",
};

const enforced: { title: string; text: React.ReactNode }[] = [
  {
    title: "Forbidden content is never sent",
    text: "A clone contains only the folders its principal may read. Other folders are absent from the tree and the history, with commit ids rewritten per facet. A commit that touched only hidden folders is absent, message included; one that also changed a readable file keeps its original message.",
  },
  {
    title: "Every push is checked",
    text: "Writes are checked per folder on every push. Changing a .permissions file requires the admin role on its folder.",
  },
  {
    title: "Identities from your SSO",
    text: "People and agents sign in through OpenID Connect. Each agent is a named principal with its own grants.",
  },
  {
    title: "A public blueprint",
    text: (
      <>
        How the design works, and every problem a correct implementation has to solve,{" "}
        <a href={BLUEPRINT_URL} rel="noopener">
          are published
        </a>
        .
      </>
    ),
  },
];

type Fit = "strong" | "partial" | "gap";

const controls: { id: string; need: string; gitfacet: string; fit: Fit }[] = [
  {
    id: "CC6.1",
    need: "Restrict logical access to protected information",
    gitfacet: "A principal cannot clone what it may not read, history included",
    fit: "strong",
  },
  {
    id: "CC6.2 · CC6.3",
    need: "Role-based access, least privilege, granted and removed by authorized people",
    gitfacet: "Group and agent grants per folder; the .permissions tree is the access matrix",
    fit: "strong",
  },
  {
    id: "CC8.1",
    need: "Changes are authorized, reviewed and traceable",
    gitfacet: "Each permission change is a commit by a folder admin, checked on main",
    fit: "partial",
  },
  {
    id: "C1.1",
    need: "Identify and protect confidential information",
    gitfacet: "Folders act as confidentiality classes",
    fit: "strong",
  },
  {
    id: "CC6.7 · CC7.2",
    need: "Monitor access to sensitive information",
    gitfacet: "Coming: a log of who cloned or fetched which facet, exportable to your SIEM",
    fit: "gap",
  },
  {
    id: "ISO 27001 5.15 · 5.18 · 8.3",
    need: "Access control policy, access rights, information access restriction",
    gitfacet: "Same mechanisms as CC6",
    fit: "strong",
  },
];

const fitLabel: Record<Fit, string> = { strong: "Supported", partial: "Supported with review enforced", gap: "Coming" };

const roadmap = [
  { title: "Read access log", text: "Who cloned or fetched which facet, when, at which commit. Exportable to your SIEM." },
  { title: "Access review export", text: "Effective readers, writers and admins per folder at a date, with the diff since the last review." },
  { title: "Required review of permission changes", text: "Require approval by someone other than the author before a .permissions change lands." },
  { title: "An owner for every agent", text: "Each agent principal names a responsible person, and is reviewed and offboarded like an employee." },
];

const limits = [
  "Revoking access does not erase what a principal has already cloned. Rotate secrets as you would after any offboarding.",
  "A facet does not stop prompt injection. It bounds what an injected agent can reach to what it may read.",
  "Git keeps history. Removing data for an erasure request means rewriting history, which we will document.",
  "Group membership is managed and reviewed in your identity provider, not in GitFacet.",
];

/** /security: the page for the security and compliance approver. */
export default function SecurityPage() {
  return (
    <>
      <PageHero
        label="Security"
        title={
          <>
            <span>SOC 2-ready</span>
            <span className="gf-dim">knowledge management.</span>
          </>
        }
        lead="Who may read each folder is written in the repository, every change to it is a commit, and no person or agent receives what it may not read. Your access review becomes a diff you can hand to the auditor."
      />

      <section className="gf-section" aria-labelledby="model-title">
        <div className="gf-container">
          <div className="gf-section-head">
            <div>
              <p className="gf-label">The model</p>
              <h2 id="model-title">Filter at clone time, not at query time.</h2>
            </div>
            <p className="gf-lead">
              AI search tools copy permissions from each source and filter every answer. When the copy drifts, or the
              source is too open, private content reaches the model. A facet is cut once, from permissions that live in
              the repository itself.
            </p>
          </div>
          <ul className="gf-cards gf-cards-4">
            {enforced.map((e) => (
              <li key={e.title}>
                <h3>{e.title}</h3>
                <p>{e.text}</p>
              </li>
            ))}
          </ul>
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="soc2-title">
        <div className="gf-container">
          <div className="gf-section-head">
            <div>
              <p className="gf-label">SOC 2 and ISO 27001</p>
              <h2 id="soc2-title">Your access review becomes a diff.</h2>
            </div>
            <p className="gf-lead">
              Auditors ask for a complete list of who can access what, and proof that it was reviewed. For a wiki that
              means page-by-page screenshots. With GitFacet, it is the <code>.permissions</code> files and their{" "}
              <code>git log</code>. GitFacet helps you meet and evidence these controls for your company knowledge; your
              audit still covers your whole organization.
            </p>
          </div>
          <div className="gf-table-scroll">
            <table className="gf-table">
              <thead>
                <tr>
                  <th scope="col">Criterion</th>
                  <th scope="col">What the auditor looks for</th>
                  <th scope="col">How GitFacet helps</th>
                  <th scope="col">Status</th>
                </tr>
              </thead>
              <tbody>
                {controls.map((c) => (
                  <tr key={c.id}>
                    <th scope="row">
                      <code>{c.id}</code>
                    </th>
                    <td>{c.need}</td>
                    <td>{c.gitfacet}</td>
                    <td>
                      <span className={`gf-fit gf-fit-${c.fit}`}>{fitLabel[c.fit]}</span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      </section>

      <section className="gf-section" aria-labelledby="roadmap-title">
        <div className="gf-container">
          <p className="gf-label">Coming next</p>
          <h2 id="roadmap-title">Built for the audit, step by step.</h2>
          <ul className="gf-cards gf-cards-4">
            {roadmap.map((r) => (
              <li key={r.title}>
                <p className="gf-label">Planned</p>
                <h3>{r.title}</h3>
                <p>{r.text}</p>
              </li>
            ))}
          </ul>
        </div>
      </section>

      <section className="gf-section gf-section-ink" aria-labelledby="limits-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label gf-on-ink">Limits</p>
            <h2 id="limits-title">What a facet does not do.</h2>
            <p>
              We would rather you hear these from us. The <a href={BLUEPRINT_URL}>design is public</a>, and so
              is <a href={CLOUD_ANSWERS_URL}>how GitFacet Cloud answers each of its hard problems</a>, including what it
              refuses and what it does not offer yet.
            </p>
          </div>
          <ul className="gf-limits">
            {limits.map((l) => (
              <li key={l}>{l}</li>
            ))}
          </ul>
        </div>
      </section>

      <ClosingCta
        title="Start with one confidential folder."
        text="Add a .permissions file to finance or HR, clone as someone outside it, and check that nothing came through."
      />
    </>
  );
}
