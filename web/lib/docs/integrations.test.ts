import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { AGENT_BOUNDARIES, docsMarkdown, INTEGRATIONS, integrationCatalogMarkdown } from "./integrations.ts";
import { AGENT_SKILL, agentSkillDiscoveryIndex } from "./agent-skill.ts";

const web = join(import.meta.dirname, "../..");

for (const integration of INTEGRATIONS) {
  test("integration catalog entry is complete: " + integration.name, () => {
    assert.ok(integration.status);
    assert.ok(integration.summary);
    assert.ok(integration.works.length > 0);
    assert.ok(integration.caveats.length > 0);
    assert.ok(integration.prompt.length > 80);
    assert.ok(integration.prompt.includes("["));
  });
}

test("catalog exposes every required integration and status", () => {
  assert.deepEqual(INTEGRATIONS.map((item) => item.slug), [
    "coding-agents",
    "cloudflare-artifacts",
    "artifactfs",
    "mcp-connector",
    "headless-ci",
    "github-backup",
  ]);
  assert.equal(INTEGRATIONS[0].status, "Supported today");
  assert.equal(INTEGRATIONS[1].status, "In progress / Manual today");
  assert.equal(INTEGRATIONS[2].status, "Supported today");
  assert.equal(INTEGRATIONS[3].status, "Read-only");
  assert.equal(INTEGRATIONS[4].status, "Supported today");
  assert.equal(INTEGRATIONS[5].status, "Human setup");
});

test("agent capability boundary matrix is explicit", () => {
  assert.match(AGENT_BOUNDARIES.autonomous.join("\\n"), /GITFACET_CLIENT_ID/);
  assert.ok(AGENT_BOUNDARIES.autonomous.join("\\n").includes("/api/oauth/token"));
  assert.match(AGENT_BOUNDARIES.human.join("\\n"), /workspace/);
  assert.match(AGENT_BOUNDARIES.human.join("\\n"), /GitHub/);
  assert.ok(AGENT_BOUNDARIES.unsupported.join("\\n").includes("mch_*"));
  assert.match(AGENT_BOUNDARIES.unsupported.join("\\n"), /main/);
});

test("raw docs include boundaries, permissions, and all integration prompts", () => {
  const docs = docsMarkdown();
  assert.match(docs, /## Agent capability and boundaries/);
  assert.match(docs, /# GitFacet permission files: instructions for AI assistants/);
  assert.match(docs, /## Integrations/);
  for (const integration of INTEGRATIONS) assert.ok(docs.includes(integration.prompt), integration.name);
  assert.equal(docs.includes(integrationCatalogMarkdown()), true);
});

test("public raw routes use the required content types and shared sources", () => {
  const routeAssertions: [string, string, string][] = [
    ["app/docs.md/route.ts", "text/markdown; charset=utf-8", "docsMarkdown"],
    ["app/llms-full.txt/route.ts", "text/plain; charset=utf-8", "LLM_GUIDE"],
    ["app/llms.txt/route.ts", "text/plain; charset=utf-8", "LLM_GUIDE"],
    ["app/skill.md/route.ts", "text/markdown; charset=utf-8", "AGENT_SKILL"],
  ];
  for (const [file, contentType, source] of routeAssertions) {
    const route = readFileSync(join(web, file), "utf8");
    assert.ok(route.includes(contentType), file);
    assert.ok(route.includes(source), file);
  }
  const full = readFileSync(join(web, "app/llms-full.txt/route.ts"), "utf8");
  assert.match(full, /docsMarkdown/);
  assert.match(full, /copyable integration prompts/);
});

test("proxy allowlists the public integration and raw docs endpoints", () => {
  const proxy = readFileSync(join(web, "proxy.ts"), "utf8");
  for (const [path, source] of [["/integrations", "integrations"], ["/docs.md", "docs\\.md"], ["/llms-full.txt", "llms-full\\.txt"], ["/llms.txt", "llms\\.txt"], ["/skill.md", "skill\\.md"]] as const) {
    assert.ok(proxy.includes(source), path);
  }
});

test("well-known Agent Skill digest stays derived from SKILL.md source", () => {
  const expected = createHash("sha256").update(AGENT_SKILL, "utf8").digest("hex");
  assert.equal(agentSkillDiscoveryIndex().skills[0].digest, "sha256:" + expected);
});
