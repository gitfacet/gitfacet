import { PullError } from "./pull-store.ts";

const posts: Record<string, string> = {
  comments: "comment",
  reviews: "review",
  close: "close",
  merge: "merge",
  ready: "ready",
  "convert-to-draft": "convert_to_draft",
  reviewers: "request_reviewer",
};
const reads = ["diff", "comments", "reviews", "checks"];

export type PullRoute = { number?: number; action: string; fields: Record<string, string>; body: boolean };

/** Maps a method and the path under `/pulls` to a pull command. Anything unknown is a 404. */
export function pullRoute(method: string, parts: string[]): PullRoute {
  const [id, child, target, verb] = parts;
  const route = (action: string, fields: Record<string, string> = {}, body = method !== "GET"): PullRoute => ({
    ...(id === undefined ? {} : { number: Number(id) }),
    action,
    fields,
    body,
  });
  if (parts.length > 4 || (id !== undefined && !/^[1-9]\d{0,9}$/.test(id))) throw new PullError();
  if (parts.length === 0) {
    if (method === "GET") return route("list");
    if (method === "POST") return route("create");
  } else if (parts.length === 1) {
    if (method === "GET") return route("view");
    if (method === "PATCH") return route("edit");
  } else if (parts.length === 2) {
    if (method === "GET" && reads.includes(child)) return route(child);
    if (method === "POST" && Object.hasOwn(posts, child)) return route(posts[child]);
    if (method === "DELETE" && child === "reviewers") return route("remove_reviewer");
  } else if (parts.length === 3) {
    if (method === "DELETE" && child === "reviewers" && target)
      return route("remove_reviewer", { reviewer: target }, false);
  } else if (method === "POST" && child === "comments" && (verb === "resolve" || verb === "unresolve")) {
    return route(verb, { comment_id: target });
  }
  throw new PullError();
}
