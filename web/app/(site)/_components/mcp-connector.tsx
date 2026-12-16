import Link from "next/link";

/** Assistants that take a remote MCP connector. */
const CLIENTS = ["Claude", "ChatGPT", "Cursor", "Any MCP client"];

/** Why the connector is safe to hand to an assistant. */
const PROOFS = [
  "Reads as you: your permissions, nothing more",
  "Sign in once with OAuth, no shared API key",
  "Read-only: it never changes the repository",
];

type Step =
  | { kind: "user"; text: string }
  | { kind: "tool"; name: string; arg: string; result: string; denied?: boolean }
  | { kind: "assistant"; text: string };

/** One conversation: a search, two reads, and a folder the person cannot see. */
const CONVERSATION: Step[] = [
  { kind: "user", text: "What does the onboarding checklist say about laptops, and what are the salary bands for the new hire?" },
  { kind: "tool", name: "search", arg: "laptop policy", result: "hr/policies/laptops.md" },
  { kind: "tool", name: "fetch", arg: "hr/onboarding/checklist.md", result: "42 lines" },
  { kind: "tool", name: "fetch", arg: "hr/policies/laptops.md", result: "18 lines" },
  { kind: "tool", name: "fetch", arg: "finance/salary-bands.md", result: "not found", denied: true },
  {
    kind: "assistant",
    text: "Day one: IT hands over a laptop from the approved list in the laptop policy. I can't see any salary bands: that folder isn't shared with you.",
  },
];

/** Home page block: the MCP connector, scoped to the signed-in person in both directions. */
export function McpConnector() {
  return (
    <section className="gf-section gf-section-alt" aria-labelledby="mcp-title">
      <div className="gf-container gf-split">
        <div>
          <p className="gf-label">MCP connector</p>
          <h2 id="mcp-title">Your repository, inside Claude and ChatGPT.</h2>
          <p className="gf-lead">
            Add GitFacet as a connector and your assistant can search and read the company&apos;s files. It signs
            in as you, so it sees only the folders you may read.
          </p>
          <ul className="gf-proofs">
            {PROOFS.map((p) => (
              <li key={p}>{p}</li>
            ))}
          </ul>
          <ul className="gf-clients gf-mcp-clients" aria-label="Assistants that work with the connector">
            {CLIENTS.map((c) => (
              <li key={c}>{c}</li>
            ))}
          </ul>
          <p className="gf-mcp-more">
            <Link href="/docs">Set it up in two minutes →</Link>
          </p>
        </div>
        <figure className="gf-mcp-chat" aria-label="Example: an assistant using the GitFacet connector as alice">
          <figcaption>
            <span className="gf-mcp-dot" aria-hidden />
            Connected to GitFacet as <b>alice</b>
          </figcaption>
          <ol>
            {CONVERSATION.map((s, i) =>
              s.kind === "tool" ? (
                <li key={i} className="gf-mcp-tool" data-denied={s.denied || undefined}>
                  <code>
                    {s.name}(<span>{s.arg}</span>)
                  </code>
                  <span className="gf-mcp-result">{s.result}</span>
                </li>
              ) : (
                <li key={i} className={s.kind === "user" ? "gf-mcp-user" : "gf-mcp-assistant"}>
                  <span className="sr-only">{s.kind === "user" ? "Alice: " : "Assistant: "}</span>
                  {s.text}
                </li>
              ),
            )}
          </ol>
        </figure>
      </div>
    </section>
  );
}
