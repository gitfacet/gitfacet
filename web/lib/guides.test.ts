import assert from "node:assert/strict";
import { test } from "node:test";
import { briefPrompt, connection, faq, guides, recallPrompt, troubleshooting } from "./guides.ts";

const topics = {
  "from-scratch": ["decision", "recurring task", "private/"],
  "from-notion": ["CSV", "exported IDs", "teamspaces", "links"],
  "from-claude-chat": ["reviewed Agent brief", "knowledge/open-questions.md"],
  "from-claude-code": ["original agent folder path", "duplicate skills", "private/"],
  "from-single-repo": ["snapshot", "old remote", "handbook"],
  "from-multi-repo": ["ONE GitFacet repository", "agent-*", "separate clones", "jobs"],
};

test("six distinct starting points have usable previews, preparation and checks", () => {
  assert.deepEqual(guides.map((guide) => guide.slug).sort(), Object.keys(topics).sort());
  for (const key of ["title", "summary", "layout", "audience"] as const) {
    assert.equal(new Set(guides.map((guide) => guide[key])).size, guides.length);
  }
  for (const guide of guides) {
    assert.match(guide.time, /\d+ min$/);
    assert.ok(guide.prepare.length >= 2 && guide.outcomes.length >= 2 && guide.verification.length >= 4);
    for (const text of [guide.title, guide.summary, guide.audience, guide.layout, guide.prerequisite,
      ...guide.prepare, ...guide.outcomes, ...guide.verification]) assert.ok(text.trim(), guide.slug);
    for (const check of [".permissions", "fresh clone", "web reader"]) {
      assert.ok(guide.verification.some((item) => item.includes(check)), check);
    }
  }
});

test("both setup tracks have unique English prompts tailored to their sources", () => {
  const prompts = new Set<string>();
  for (const guide of guides) {
    assert.match(guide.starter.prompt, /one step at a time in plain English/);
    assert.match(guide.starter.prompt, /Check whether Git and gfct are installed/);
    assert.match(guide.starter.prompt, /one plain sentence, then ask before installing/);
    assert.match(guide.starter.prompt, /Explain every created file/);
    assert.ok(guide.agent.prompt.includes(connection.installBrew));
    assert.ok(guide.agent.prompt.includes(connection.installScript));
    assert.match(guide.agent.prompt, /--device --no-browser/);
    for (const { prompt } of [guide.agent, guide.starter]) {
      assert.match(prompt, /^(Help me set up|Set up portable agent memory)/);
      for (const phrase of topics[guide.slug as keyof typeof topics]) assert.ok(prompt.includes(phrase), phrase);
      assert.ok(prompt.includes(guide.task));
      assert.ok(!prompts.has(prompt));
      prompts.add(prompt);
    }
  }
  assert.equal(prompts.size, 12);
});

test("setup prompts use the published skill, browser authentication and folder-only access model", () => {
  for (const { agent, starter } of guides) {
    for (const { prompt } of [agent, starter]) {
      for (const phrase of [
        "https://gitfacet.com/skill.md", "gfct auth login --url https://git.gitfacet.com/[workspace]/workspace.git",
        "browser sign-in",
        "Never ask for a password", "default branch", ".org/identities.yaml", "version: 3",
        ".org/groups/<name>.yaml", "version: 1", "version: 2", ".permissions", "inherit: false",
        "human admin", "type: service", "no email", "at most write", "filtered clones", "push the rules first",
      ]) assert.ok(prompt.includes(phrase), phrase);
    }
  }
});

test("the shared memory is portable and skill links stay local", () => {
  for (const { agent, starter } of guides) {
    for (const { prompt } of [agent, starter]) {
      for (const phrase of [
        "AGENTS.md", "CLAUDE.md", "@AGENTS.md", "knowledge/", "skills/<skill-name>/SKILL.md",
        "YAML frontmatter", "name matching the folder", "description", ".gitignore", ".env",
        ".claude/skills -> ../skills", ".agents/skills -> ../skills", "never commit them", "Windows",
      ]) assert.ok(prompt.includes(phrase), phrase);
    }
  }
});

test("the chat brief and recall test work without installing tools or signing in", () => {
  assert.match(briefPrompt, /up to 5 short questions/);
  assert.match(briefPrompt, /Markdown block titled "Agent brief"/);
  assert.match(briefPrompt, /No passwords, no confidential figures/);
  assert.match(recallPrompt, /AGENTS\.md/);
  assert.match(recallPrompt, /source and date/);
  assert.match(recallPrompt, /SKILL\.md/);
  assert.doesNotMatch(briefPrompt + recallPrompt, /gfct auth|git push|curl /);
});

test("public examples exclude unsupported rules, private names and unsupported claims", () => {
  const content = JSON.stringify([guides, briefPrompt, recallPrompt, faq, troubleshooting, connection.skillCommand, connection.skillCurlCommand]);
  assert.doesNotMatch(content, /\bfiles\s*:/i);
  assert.doesNotMatch(content, /\b(?:ovrsea|versi)\b/i);
  assert.doesNotMatch(content, /SOC 2 compliant|prevents prompt injection/i);
});

test("FAQ and troubleshooting have unique anchors and complete answers", () => {
  const items = [...faq, ...troubleshooting];
  assert.ok(faq.length >= 9 && troubleshooting.length >= 6);
  assert.equal(new Set(items.map(({ id }) => id)).size, items.length);
  for (const { id, question, answer } of items) {
    assert.match(id, /^[a-z]+(-[a-z]+)*$/);
    assert.ok(question.trim() && answer.trim());
  }
  assert.ok(faq.some((item) => item.link?.href === "/integrations" && item.answer.includes("read-only")));
});
