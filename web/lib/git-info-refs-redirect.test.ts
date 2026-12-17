import { test } from "node:test";
import assert from "node:assert/strict";
import { gitInfoRefsRedirect, isGitInfoRefsPath, managedGitInfoRefsRedirect, methodNotAllowed } from "./git-info-refs-redirect.ts";

const request = (url = "https://gitfacet.com/acme/gh/octo/widgets.git/info/refs?service=git-upload-pack&x=a%2Fb") =>
  new Request(url, { headers: { Authorization: "Basic should-not-be-reflected" } });

function withGateway(value: string | undefined, fn: () => void) {
  const previous = process.env.GITACL_PUBLIC_URL;
  if (value === undefined) delete process.env.GITACL_PUBLIC_URL;
  else process.env.GITACL_PUBLIC_URL = value;
  try {
    fn();
  } finally {
    if (previous === undefined) delete process.env.GITACL_PUBLIC_URL;
    else process.env.GITACL_PUBLIC_URL = previous;
  }
}

test("redirects .git and non-.git paths to the gateway and preserves every query parameter", () => {
  withGateway("https://git.gitfacet.com///", () => {
    for (const repo of ["widgets", "widgets.git"]) {
      const response = gitInfoRefsRedirect(
        request(`https://gitfacet.com/acme/gh/Octo/${repo}/info/refs?service=git-upload-pack&service=second&x=a%2Fb`),
        { workspace: "acme", owner: "Octo", repo },
      );
      assert.equal(response.status, 308);
      assert.equal(response.headers.get("cache-control"), "no-store");
      assert.equal(
        response.headers.get("location"),
        "https://git.gitfacet.com/acme/gh/octo/widgets.git/info/refs?service=git-upload-pack&service=second&x=a%2Fb",
      );
    }
  });
});

test("uses only the configured gateway origin, never the request origin", () => {
  withGateway("https://git.gitfacet.com", () => {
    const response = gitInfoRefsRedirect(request("https://attacker.example/acme/gh/o/r.git/info/refs"), {
      workspace: "acme",
      owner: "o",
      repo: "r.git",
    });
    assert.equal(response.headers.get("location"), "https://git.gitfacet.com/acme/gh/o/r.git/info/refs");
    assert.equal(response.headers.get("location")?.includes("attacker"), false);
  });
});

test("accepts the gateway's lowercase workspace slug grammar", () => {
  withGateway("https://git.gitfacet.com", () => {
    const response = gitInfoRefsRedirect(request(), { workspace: "ac--me", owner: "o", repo: "r" });
    assert.equal(response.status, 308);
    assert.equal(response.headers.get("location"), "https://git.gitfacet.com/ac--me/gh/o/r.git/info/refs?service=git-upload-pack&x=a%2Fb");
  });
});

test("rejects invalid workspace, owner, and repository shapes without constructing a location", () => {
  for (const params of [
    { workspace: "settings", owner: "o", repo: "r" },
    { workspace: "Acme", owner: "o", repo: "r" },
    { workspace: "acme", owner: "-o", repo: "r" },
    { workspace: "acme", owner: "o", repo: "r.git.git" },
    { workspace: "acme", owner: "o", repo: "../r" },
    { workspace: "acme", owner: "o", repo: "r/extra" },
    { workspace: "acme", owner: "o", repo: ".git" },
  ]) {
    withGateway("https://git.gitfacet.com", () => {
      const response = gitInfoRefsRedirect(request(), params);
      assert.equal(response.status, 404, JSON.stringify(params));
      assert.equal(response.headers.get("location"), null);
      assert.equal(response.headers.get("cache-control"), "no-store");
    });
  }
});

test("fails closed when the configured gateway is not a clean origin", () => {
  for (const value of ["not a url", "http://git.gitfacet.com", "https://user:pass@git.gitfacet.com", "https://git.gitfacet.com/base", "https://git.gitfacet.com/?x=1"]) {
    withGateway(value, () => {
      const response = gitInfoRefsRedirect(request(), { workspace: "acme", owner: "o", repo: "r" });
      assert.equal(response.status, 503, value);
      assert.equal(response.headers.get("location"), null);
      assert.equal(response.headers.get("cache-control"), "no-store");
    });
  }
  withGateway("http://127.0.0.1:8080", () => {
    const response = gitInfoRefsRedirect(request(), { workspace: "acme", owner: "o", repo: "r" });
    assert.equal(response.status, 308);
    assert.equal(response.headers.get("location"), "http://127.0.0.1:8080/acme/gh/o/r.git/info/refs?service=git-upload-pack&x=a%2Fb");
  });
});

test("rejects methods other than GET", () => {
  const response = methodNotAllowed();
  assert.equal(response.status, 405);
  assert.equal(response.headers.get("allow"), "GET");
  assert.equal(response.headers.get("cache-control"), "no-store");
});

test("only the exact info/refs route shape bypasses web authentication", () => {
  for (const path of ["/acme/gh/o/r/info/refs", "/acme/gh/o/r.git/info/refs"]) {
    assert.equal(isGitInfoRefsPath(path), true, path);
  }
  for (const path of ["/acme/gh/o/r", "/acme/gh/o/r/read", "/settings/gh/o/r/info/refs", "/api/gh/o/r/info/refs", "/acme/gh/o/r/info/refs/extra", "/acme/o/r/info/refs", "/acme/gh///info/refs", "/acme/gh/o//info/refs"]) {
    assert.equal(isGitInfoRefsPath(path), false, path);
  }
});

test("managed info/refs paths redirect to the public managed repository", () => {
  withGateway("https://git.gitfacet.com", () => {
    for (const repo of ["workspace", "workspace.git"]) {
      const response = managedGitInfoRefsRedirect(
        request(`https://gitfacet.com/acme/${repo}/info/refs?service=git-upload-pack&x=a%2Fb`),
        { workspace: "acme", repo },
      );
      assert.equal(response.status, 308);
      assert.equal(response.headers.get("location"), "https://git.gitfacet.com/acme/workspace.git/info/refs?service=git-upload-pack&x=a%2Fb");
      assert.equal(response.headers.get("cache-control"), "no-store");
    }
  });
});

test("managed info/refs routes reject reserved and malformed names", () => {
  withGateway("https://git.gitfacet.com", () => {
    for (const path of [
      "/acme/settings/info/refs",
      "/acme/integrations/info/refs",
      "/acme/gh/info/refs",
      "/acme/mcp/info/refs",
      "/acme/../info/refs",
      "/acme/-bad/info/refs",
      "/acme/workspace.git.git/info/refs",
    ]) {
      assert.equal(isGitInfoRefsPath(path), false, path);
      const [, workspace, repo] = path.split("/");
      const response = managedGitInfoRefsRedirect(request(`https://gitfacet.com${path}`), { workspace, repo });
      assert.equal(response.status, 404, path);
      assert.equal(response.headers.get("location"), null);
      assert.equal(response.headers.get("cache-control"), "no-store");
    }
  });
});
