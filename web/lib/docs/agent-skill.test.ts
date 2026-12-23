import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  AGENT_SKILL,
  AGENT_SKILL_DESCRIPTION,
  AGENT_SKILL_NAME,
  agentSkillDiscoveryIndex,
  agentSkillWellKnownIndex,
} from "./agent-skill.ts";
import { LLM_GUIDE } from "./llm-guide.ts";

test("AGENT_SKILL has valid frontmatter and covers CLI install, auth, and permissions", () => {
  assert.ok(AGENT_SKILL.startsWith(`---\nname: ${AGENT_SKILL_NAME}\n`));
  assert.ok(AGENT_SKILL.includes(`description: ${AGENT_SKILL_DESCRIPTION}\n---`));
  assert.match(AGENT_SKILL, /brew install gitfacet\/tap\/gfct/);
  assert.match(AGENT_SKILL, /https:\/\/gitfacet\.com\/install\.sh/);
  assert.match(AGENT_SKILL, /gfct auth login/);
  assert.match(AGENT_SKILL, /--device/);
  assert.match(AGENT_SKILL, /\.permissions/);
  assert.match(AGENT_SKILL, /\.org\/identities\.yaml/);
  assert.match(AGENT_SKILL, /\.org\/groups\//);
});

test("AGENT_SKILL does not advise self-hosting or name internal components", () => {
  assert.doesNotMatch(AGENT_SKILL, /ghcr\.io/i);
  assert.doesNotMatch(AGENT_SKILL, /open[- ]source/i);
  assert.doesNotMatch(AGENT_SKILL, /self[- ]?host/i);
  assert.doesNotMatch(AGENT_SKILL, /docker/i);
  assert.doesNotMatch(AGENT_SKILL, /josh/i);
});

test("AGENT_SKILL covers domain-scoped git config, shallow workflow, moves, rewrites, and troubleshooting", () => {
  assert.match(AGENT_SKILL, /npx skills add https:\/\/gitfacet\.com/);
  assert.match(AGENT_SKILL, /GITFACET_CLIENT_ID/);
  assert.match(AGENT_SKILL, /GITFACET_CLIENT_SECRET/);
  assert.match(AGENT_SKILL, /gfct auth switch/);
  assert.match(AGENT_SKILL, /GF_PROFILE=/);
  assert.match(AGENT_SKILL, /pull\.rebase/);
  assert.match(AGENT_SKILL, /rebase\.autoStash/);
  assert.match(AGENT_SKILL, /hasconfig:remote\.\*\.url/);
  assert.match(AGENT_SKILL, /--skip-git-config/);
  assert.match(AGENT_SKILL, /--depth=1/);
  assert.match(AGENT_SKILL, /policy authority/);
  assert.match(AGENT_SKILL, /--force-with-lease/);
  assert.match(AGENT_SKILL, /gfct sync --all/);
  assert.match(AGENT_SKILL, /gfct sync --current --json/);
  assert.match(AGENT_SKILL, /--no-autostash/);
  assert.match(AGENT_SKILL, /quarantine/);
  assert.match(AGENT_SKILL, /--purge-local/);
  assert.doesNotMatch(AGENT_SKILL, /Non-default branches, tags, branch creation\/deletion, and force pushes are refused/);
  assert.doesNotMatch(AGENT_SKILL, /push only `main`|Pushing a non-default branch/);
  assert.match(AGENT_SKILL, /git pull --rebase/);
  assert.match(AGENT_SKILL, /--no-rebase/);
  assert.match(AGENT_SKILL, /--fork-point/);
  assert.doesNotMatch(AGENT_SKILL, /git reflog expire --expire=now --all/);
  assert.match(AGENT_SKILL, /git gc --prune=now/);
  assert.match(AGENT_SKILL, /\bDU\b/);
  for (const code of [
    "unauthorized",
    "different-readers",
    "fast-forward",
    "merge",
    "format",
    "file-too-large",
    "rate-limit",
    "empty-commit",
    "VIEW_DIFFERS",
  ]) {
    assert.ok(AGENT_SKILL.includes(code), `expected AGENT_SKILL to mention ${code}`);
  }
  assert.match(AGENT_SKILL, /HTTP `401`/);
  assert.match(AGENT_SKILL, /HTTP `403`/);
  assert.match(AGENT_SKILL, /HTTP `503`/);
});

test("agentSkillWellKnownIndex matches npx skills discovery format", () => {
  const index = agentSkillWellKnownIndex();
  assert.equal(index.skills.length, 1);
  assert.deepEqual(index.skills[0], {
    name: "gitfacet",
    description: AGENT_SKILL_DESCRIPTION,
    files: ["SKILL.md"],
  });
});

test("agentSkillDiscoveryIndex includes a matching sha256 digest", () => {
  const index = agentSkillDiscoveryIndex();
  const expectedDigest = createHash("sha256").update(AGENT_SKILL, "utf8").digest("hex");
  assert.equal(index.$schema, "https://schemas.agentskills.io/discovery/0.2.0/schema.json");
  assert.equal(index.skills.length, 1);
  assert.deepEqual(index.skills[0], {
    name: "gitfacet",
    type: "skill-md",
    description: AGENT_SKILL_DESCRIPTION,
    url: "/.well-known/skills/gitfacet/SKILL.md",
    digest: `sha256:${expectedDigest}`,
  });
});

test("documented file and push size limits stay in sync with gateway defaults", () => {
  const configRs = readFileSync(
    join(import.meta.dirname, "../../../server/crates/gateway/src/config.rs"),
    "utf8",
  );
  const parseConst = (name: string): number => {
    const match = configRs.match(new RegExp(`pub const ${name}:\\s*u64\\s*=\\s*([0-9_]+);`));
    assert.ok(match, `expected ${name} constant in server/crates/gateway/src/config.rs`);
    return Number(match[1].replaceAll("_", ""));
  };

  const maxFileBytes = parseConst("DEFAULT_MAX_FILE_BYTES");
  const maxPushBytes = parseConst("DEFAULT_MAX_PUSH_BYTES");
  assert.equal(maxFileBytes % (1024 * 1024), 0);
  assert.equal(maxPushBytes % (1024 * 1024), 0);

  const fileLimit = `${maxFileBytes / (1024 * 1024)} MiB`;
  const pushLimit = `${maxPushBytes / (1024 * 1024)} MiB`;
  const docsPage = readFileSync(join(import.meta.dirname, "../../app/docs/page.tsx"), "utf8");

  for (const [label, content] of [
    ["AGENT_SKILL", AGENT_SKILL],
    ["LLM_GUIDE", LLM_GUIDE],
    ["web/app/docs/page.tsx", docsPage],
  ] as const) {
    assert.ok(
      content.includes(fileLimit),
      `expected ${label} to document DEFAULT_MAX_FILE_BYTES (${fileLimit})`,
    );
    assert.ok(
      content.includes(pushLimit),
      `expected ${label} to document DEFAULT_MAX_PUSH_BYTES (${pushLimit})`,
    );
  }
});
