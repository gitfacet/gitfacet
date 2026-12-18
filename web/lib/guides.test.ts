import assert from "node:assert/strict";
import { test } from "node:test";
import { briefPrompt, connection, faq, guides, recallPrompt, troubleshooting } from "./guides.ts";

const topics = {
  "from-scratch": ["personal or for a team", "first decision", "recurring task"],
  "from-notion": ["Notion Markdown and CSV export", "teamspace", "page exceptions"],
  "from-claude-chat": ["reviewed Agent brief", "share versus keep private", "read-only MCP"],
  "from-claude-code": ["existing agent folder", "private versus shared", "duplicate skills"],
  "from-single-repo": ["source repository URL", "folder-by-folder access plan", "old remote"],
  "from-multi-repo": ["source repository URLs", "target folders", "agent-* service accounts"],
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

test("both setup tracks are self-driving, unique and tailored to their sources", () => {
  const prompts = new Set<string>();
  for (const guide of guides) {
    assert.match(guide.starter.prompt, /one step at a time in plain English/);
    assert.match(guide.starter.prompt, /ask my permission/);
    assert.match(guide.agent.prompt, /already use a coding agent/);
    for (const { prompt } of [guide.agent, guide.starter]) {
      assert.match(prompt, /^Help me set up this GitFacet workspace/);
      assert.match(prompt, /ask me concise questions one at a time/);
      assert.match(prompt, /where on my computer/);
      assert.match(prompt, /GitFacet workspace or repository clone URL/);
      assert.match(prompt, /install it with brew install gitfacet\/tap\/gfct/);
      assert.match(prompt, /npx skills add https:\/\/gitfacet\.com/);
      assert.match(prompt, /gfct auth whoami/);
      assert.match(prompt, /gfct auth login --url <repo-url> --yes/);
      assert.match(prompt, /--device --no-browser/);
      assert.doesNotMatch(prompt, /\[[^\]]+\]/);
      for (const phrase of topics[guide.slug as keyof typeof topics]) assert.ok(prompt.includes(phrase), phrase);
      assert.ok(!prompts.has(prompt));
      prompts.add(prompt);
    }
  }
  assert.equal(prompts.size, 12);
});

test("setup prompts enforce the published skill, browser authentication and folder-only access model", () => {
  for (const { agent, starter } of guides) {
    for (const { prompt } of [agent, starter]) {
      for (const phrase of [
        "https://gitfacet.com/skill.md", "Never ask me for a password, key, token, or secret",
        "default branch", ".org/identities.yaml", "version: 3",
        ".org/groups/<name>.yaml", "version: 1", "version: 2", ".permissions", "inherit: false",
        "human admin", "type: service", "no email", "no more than write",
        '\"@group\"', "filtered clones", "Push the rules first",
      ]) assert.ok(prompt.includes(phrase), phrase);
    }
  }
});

test("the shared memory is portable and skill links stay local", () => {
  for (const { agent, starter } of guides) {
    for (const { prompt } of [agent, starter]) {
      for (const phrase of [
        "AGENTS.md", "CLAUDE.md", "@AGENTS.md", "knowledge/", "skills/<skill-name>/SKILL.md",
        "YAML frontmatter", "name and description", ".gitignore", ".env",
        ".claude/skills -> ../skills", ".agents/skills -> ../skills", "never commit those links", "Windows",
      ]) assert.ok(prompt.includes(phrase), phrase);
    }
  }
});

test("the chat export brief covers knowledge and reusable skills without tools", () => {
  assert.match(briefPrompt, /up to 5 short questions/);
  assert.match(briefPrompt, /dated decisions with sources/);
  assert.match(briefPrompt, /custom instructions, Project rules/);
  assert.match(briefPrompt, /reusable SKILL\.md files/);
  assert.match(briefPrompt, /No passwords, keys, tokens, or confidential figures/);
  assert.match(recallPrompt, /AGENTS\.md/);
  assert.match(recallPrompt, /source and date/);
  assert.match(recallPrompt, /SKILL\.md/);
  assert.doesNotMatch(briefPrompt + recallPrompt, /gfct auth|git push|curl /);
});

test("public examples exclude unsupported rules, private names and unsupported claims", () => {
  const content = JSON.stringify([guides, briefPrompt, recallPrompt, faq, troubleshooting, connection.skillCommand, connection.skillCurlCommand]);
  assert.doesNotMatch(content, /\bfiles\s*:/i);
  assert.doesNotMatch(content, /\b(?:ovrsea|versi)\b/i);
  assert.doesNotMatch(content, /agent[ -]*ground/i);
  assert.doesNotMatch(content, /built-in editor|web editor/i);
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
