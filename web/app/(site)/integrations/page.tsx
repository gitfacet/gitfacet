import type { Metadata } from "next";
import Link from "next/link";
import { ClosingCta, PageHero } from "../site-chrome";
import { AgentPromptBox } from "./_components/agent-prompt-box";
import { AGENT_BOUNDARIES, INTEGRATIONS } from "@/lib/docs/integrations";

export const metadata: Metadata = {
  title: "Integrations — GitFacet",
  description:
    "Connect coding agents, sandboxes, MCP clients, CI jobs, Cloudflare Artifacts, and GitHub backups to ACL-filtered Git facets.",
};

const boundaryGroups = [
  { label: "Autonomous today", className: "gf-boundary-good", items: AGENT_BOUNDARIES.autonomous },
  { label: "Requires human approval / browser session today", className: "gf-boundary-human", items: AGENT_BOUNDARIES.human },
  { label: "Not supported yet", className: "gf-boundary-no", items: AGENT_BOUNDARIES.unsupported },
] as const;

export default function IntegrationsPage() {
  return (
    <>
      <PageHero
        label="Integrations"
        title={
          <>
            <span>Every facet is standard Git — connect your agents,</span>
            <span className="gf-dim">sandboxes, and UIs without breaking folder ACLs.</span>
          </>
        }
        lead={
          <>
            Start with the <Link href="/docs">visual docs</Link>, fetch <Link href="/skill.md">/skill.md</Link>, or give an agent the
            concise <Link href="/llms.txt">/llms.txt</Link> reference. Members can <Link href="/sign-in">sign in</Link> to configure their workspace MCP under <code>/&lt;workspace&gt;/integrations</code>.
          </>
        }
      />

      <section className="gf-section" aria-labelledby="boundaries-title">
        <div className="gf-container">
          <div className="gf-section-head">
            <div>
              <p className="gf-label">Capability and boundaries</p>
              <h2 id="boundaries-title">What an agent can and cannot do autonomously.</h2>
            </div>
            <p className="gf-lead">
              Existing credentials unlock the Git data plane. Workspace administration and identity lifecycle actions remain deliberately human-controlled.
            </p>
          </div>
          <div className="gf-boundaries">
            {boundaryGroups.map((group) => (
              <article key={group.label} className={`gf-boundary ${group.className}`}>
                <h3>{group.label}</h3>
                <ul>
                  {group.items.map((item) => (
                    <li key={item}>{item}</li>
                  ))}
                </ul>
              </article>
            ))}
          </div>
        </div>
      </section>

      <section className="gf-section gf-section-alt" aria-labelledby="catalog-title">
        <div className="gf-container">
          <div className="gf-section-head">
            <div>
              <p className="gf-label">Integration catalog</p>
              <h2 id="catalog-title">Use the protocol each tool already understands.</h2>
            </div>
            <p className="gf-lead">
              Every card states what works today, where security boundaries apply, and gives you a prompt that can be pasted into an agent.
            </p>
          </div>
          <div className="gf-integration-list">
            {INTEGRATIONS.map((integration) => (
              <article key={integration.slug} className="gf-integration-card" id={integration.slug}>
                <div className="gf-integration-card-head">
                  <div>
                    <p className="gf-label">{integration.status}</p>
                    <h3>{integration.name}</h3>
                  </div>
                  <span className="gf-status-badge">{integration.status}</span>
                </div>
                <p className="gf-integration-summary">{integration.summary}</p>
                <div className="gf-integration-details">
                  <div>
                    <h4>What works today</h4>
                    <ul>
                      {integration.works.map((item) => <li key={item}>{item}</li>)}
                    </ul>
                  </div>
                  <div>
                    <h4>Not supported / security caveats</h4>
                    <ul>
                      {integration.caveats.map((item) => <li key={item}>{item}</li>)}
                    </ul>
                  </div>
                </div>
                <AgentPromptBox prompt={integration.prompt} />
              </article>
            ))}
          </div>
        </div>
      </section>

      <section className="gf-section" aria-labelledby="machine-docs-title">
        <div className="gf-container gf-split">
          <div>
            <p className="gf-label">Machine-readable docs</p>
            <h2 id="machine-docs-title">Give an agent the whole reference in one fetch.</h2>
            <p className="gf-lead">
              <Link href="/docs.md">/docs.md</Link> combines permissions, boundaries, and integration details.{" "}
              <Link href="/llms-full.txt">/llms-full.txt</Link> adds the concise guide and every copyable prompt.
            </p>
          </div>
          <figure className="gf-terminal" aria-label="Fetch GitFacet documentation from a terminal">
            <figcaption>agent reference</figcaption>
            <pre><code><span className="tok-prompt">$ </span>curl -fsSL https://gitfacet.com/llms-full.txt</code></pre>
          </figure>
        </div>
      </section>

      <ClosingCta
        title="Connect the facet your agent is allowed to see."
        text="Create a workspace, define folder permissions, and use the integration that fits your agent's runtime."
      />
    </>
  );
}
