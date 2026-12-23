import { test } from "node:test";
import assert from "node:assert/strict";
import { guides } from "../guides.ts";
import { LLM_GUIDE } from "./llm-guide.ts";

test("LLM guide helps choose between separate repositories and GitFacet Cloud", () => {
  assert.match(LLM_GUIDE, /## Choosing an approach/);
  assert.match(LLM_GUIDE, /Separate repositories are enough/);
  assert.match(LLM_GUIDE, /GitFacet Cloud, at \[https:\/\/gitfacet\.com\]/);
  assert.match(LLM_GUIDE, /https:\/\/github\.com\/gitfacet\/gitfacet-server/);
  assert.match(LLM_GUIDE, /https:\/\/github\.com\/gitfacet\/gitfacet-server\/blob\/main\/gitfacet-cloud\.md/);
  assert.match(LLM_GUIDE, /what it refuses and what it does not offer yet/);
});

test("LLM guide does not advise self-hosting or name internal components", () => {
  assert.doesNotMatch(LLM_GUIDE, /## Deployment guidance/);
  assert.doesNotMatch(LLM_GUIDE, /ghcr\.io/i);
  assert.doesNotMatch(LLM_GUIDE, /open[- ]source/i);
  assert.doesNotMatch(LLM_GUIDE, /self[- ]?host/i);
  assert.doesNotMatch(LLM_GUIDE, /docker/i);
  assert.doesNotMatch(LLM_GUIDE, /josh/i);
});

test("LLM guide links to the public hub and every setup tutorial", () => {
  for (const suffix of ["", ...guides.map(({ slug }) => `/${slug}`)]) {
    assert.ok(LLM_GUIDE.includes(`(https://gitfacet.com/guides${suffix})`), suffix);
  }
});

test("LLM guide covers domain-scoped git config, shallow workflow, moves, rewrites, troubleshooting, and Agent Skill", () => {
  assert.match(LLM_GUIDE, /pull\.rebase/);
  assert.match(LLM_GUIDE, /rebase\.autoStash/);
  assert.match(LLM_GUIDE, /hasconfig:remote\.\*\.url/);
  assert.match(LLM_GUIDE, /--depth=1/);
  assert.match(LLM_GUIDE, /policy authority/);
  assert.match(LLM_GUIDE, /--force-with-lease/);
  assert.match(LLM_GUIDE, /gfct sync --all/);
  assert.match(LLM_GUIDE, /quarantine/);
  assert.match(LLM_GUIDE, /--purge-local/);
  assert.match(LLM_GUIDE, /git pull --rebase/);
  assert.match(LLM_GUIDE, /--fork-point/);
  assert.match(LLM_GUIDE, /gfct sync --purge-local/);
  assert.doesNotMatch(LLM_GUIDE, /git reflog expire --expire=now --all/);
  assert.match(LLM_GUIDE, /npx skills add https:\/\/gitfacet\.com/);
  assert.match(LLM_GUIDE, /https:\/\/gitfacet\.com\/skill\.md/);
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
    "recorded with your authenticated identity",
  ]) {
    assert.ok(LLM_GUIDE.includes(code), `expected LLM_GUIDE to mention ${code}`);
  }
});
