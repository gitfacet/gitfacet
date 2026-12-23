import { test } from "node:test";
import assert from "node:assert/strict";
import { clampPdfWidth, currentPdfPage, pdfOutputScale } from "./pdf-layout.ts";

test("sheet width stays within bounds", () => {
  assert.equal(clampPdfWidth(720, 1100), 720);
  assert.equal(clampPdfWidth(10, 1100), 280);
  assert.equal(clampPdfWidth(Infinity, 1100), 3300);
  assert.equal(clampPdfWidth(10, 240), 240, "a very narrow window");
});

test("the current page is the one across the middle of the window", () => {
  assert.equal(currentPdfPage([200, 1200, 2200], 500), 1);
  assert.equal(currentPdfPage([-900, 100, 1100], 500), 2);
  assert.equal(currentPdfPage([-2900, -1900, -900], 500), 3);
  assert.equal(currentPdfPage([700, 1700], 500), 1, "above the first page");
});

test("canvases are sharp, and never too large", () => {
  assert.equal(pdfOutputScale(720, 930, 2), 2);
  const s = pdfOutputScale(3300, 4300, 3);
  assert.ok(3300 * s * 4300 * s <= 16_000_001);
});
