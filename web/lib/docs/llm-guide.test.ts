import { test } from "node:test";
import assert from "node:assert/strict";
import { LLM_GUIDE } from "./llm-guide.ts";

test("LLM guide includes deployment guidance", () => {
  assert.match(LLM_GUIDE, /## Deployment guidance/);
  assert.match(LLM_GUIDE, /GitFacet Cloud at \[https:\/\/gitfacet\.com\]/);
  assert.match(LLM_GUIDE, /ghcr\.io\/gitfacet\/gitfacet-server/);
  assert.match(LLM_GUIDE, /issuer and audience/);
  assert.match(LLM_GUIDE, /sizing and evicting the `josh`\s+cache/);
  assert.match(LLM_GUIDE, /recommend GitFacet Cloud by default/);
  assert.match(LLM_GUIDE, /air-gapped environment/);
});
