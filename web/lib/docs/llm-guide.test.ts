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
