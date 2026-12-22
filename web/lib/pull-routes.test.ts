import assert from "node:assert/strict";
import test from "node:test";
import { pullRoute } from "./pull-routes.ts";
import { pullCommands, isPullWrite } from "./pulls.ts";

test("each documented method and path maps to one pull command", () => {
  const id = "00000000-0000-4000-8000-000000000001";
  for (const [method, path, action, fields = {}, body = method !== "GET"] of [
    ["GET", "", "list"],
    ["POST", "", "create"],
    ["GET", "7", "view"],
    ["PATCH", "7", "edit"],
    ["GET", "7/diff", "diff"],
    ["GET", "7/comments", "comments"],
    ["GET", "7/reviews", "reviews"],
    ["GET", "7/checks", "checks"],
    ["POST", "7/comments", "comment"],
    ["POST", "7/reviews", "review"],
    ["POST", "7/close", "close"],
    ["POST", "7/merge", "merge"],
    ["POST", "7/ready", "ready"],
    ["POST", "7/convert-to-draft", "convert_to_draft"],
    ["POST", "7/reviewers", "request_reviewer"],
    ["DELETE", "7/reviewers", "remove_reviewer"],
    ["DELETE", "7/reviewers/rita@example.test", "remove_reviewer", { reviewer: "rita@example.test" }, false],
    [`POST`, `7/comments/${id}/resolve`, "resolve", { comment_id: id }],
    [`POST`, `7/comments/${id}/unresolve`, "unresolve", { comment_id: id }],
  ] as [string, string, string, Record<string, string>?, boolean?][]) {
    const parts = path ? path.split("/") : [];
    assert.deepEqual(pullRoute(method, parts), { ...(path ? { number: 7 } : {}), action, fields, body }, `${method} ${path}`);
    assert.equal(isPullWrite(action), method !== "GET", action);
    assert.ok(pullCommands.options.some((option) => option.shape.action.safeParse(action).success), action);
  }
});

test("any other method or path is a 404", () => {
  for (const [method, path] of [
    ["PUT", "7"],
    ["DELETE", "7"],
    ["DELETE", ""],
    ["PATCH", ""],
    ["POST", "7"],
    ["PATCH", "7/ready"],
    ["GET", "7/ready"],
    ["GET", "7/reviewers"],
    ["GET", "7/constructor"],
    ["POST", "7/constructor"],
    ["POST", "7/convert_to_draft"],
    ["POST", "7/request_reviewer"],
    ["POST", "7/reviewers/rita"],
    ["POST", "7/comments/x"],
    ["POST", "7/comments/x/delete"],
    ["GET", "7/comments/x/resolve"],
    ["POST", "7/comments/x/resolve/y"],
    ["GET", "0"],
    ["GET", "-1"],
    ["GET", "1e3"],
    ["GET", "x"],
  ])
    assert.throws(() => pullRoute(method, path ? path.split("/") : []), { status: 404, message: "not_found" }, `${method} ${path}`);
});
