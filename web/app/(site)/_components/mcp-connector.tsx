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
    text: "Day one: IT hands over a laptop from the approved list in the laptop policy. I couldn't find any salary bands you have access to.",
  },
];

/** An assistant using the GitFacet MCP connector, scoped to the signed-in person. */
export function McpChat() {
  return (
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
  );
}
