// Local test data: one workspace, its people, and the GitHub repositories the fake GitHub serves.
// Everything here is fake and local-only. Edit it, then run setup.sh again.

/** Shared password of every seeded person (local only). */
export const PASSWORD = "local-dev-password";

export const WORKSPACE = { orgId: "org_acmelocal", slug: "acme", name: "Acme" };

/** People: `role` is their Better Auth member role in the workspace. */
export const PEOPLE = [
  { id: "user_ada", name: "Ada Admin", email: "ada@acme.test", role: "owner" },
  { id: "user_alice", name: "Alice Member", email: "alice@acme.test", role: "member" },
  { id: "user_bob", name: "Bob Member", email: "bob@acme.test", role: "member" },
  { id: "user_carol", name: "Carol Member", email: "carol@acme.test", role: "member" },
];

export const INSTALLATION = { id: 4242, accountId: 4242, login: "acme" };

const identities = (names) =>
  `version: 3\nidentities:\n${names
    .map((n) => `  ${n}:\n${n === "ada" ? "    admin: true\n" : ""}    email: ${n}@acme.test\n`)
    .join("")}`;

/**
 * Repositories, by `owner/name`: `enabled` is whether the workspace serves it, `files` its
 * contents on `main`.
 *
 *   alice  reads handbook and engineering   -> lands in the reader, with the repo switcher
 *   bob    reads handbook only              -> lands in the reader, no switcher
 *   carol  is in no repository's directory  -> "Nothing to read yet"
 *   ada    owner: the dashboard; reads everything, finance included
 */
export const REPOS = {
  "acme/handbook": {
    id: 900001,
    enabled: true,
    files: {
      // Flora has no account: try "Invite to GitFacet" at /read/.org/identities.
      ".org/identities.yaml": identities(["ada", "alice", "bob", "flora"]),
      ".permissions": 'version: 2\ngrants:\n  "@all": read\n  ada: admin\n',
      "README.md": "# Acme handbook\n\nEverything a new hire needs.\n\n## Contents\n\n- [Onboarding](onboarding.md)\n- [Holidays](policies/holidays.md)\n",
      "onboarding.md": "# Onboarding\n\nWelcome to Acme. Your first week, day by day.\n",
      "policies/holidays.md": "# Holidays\n\n25 days a year, plus public holidays.\n",
      // Groups, to try the group editor at /read/.org/groups. `leads` keeps the legacy `owners:`
      // key, which a save from the editor removes.
      ".org/groups/editors.yaml": "version: 1\nmembers:\n  - ada\n  - alice\n",
      ".org/groups/new-hires.yaml": "version: 1\nmembers:\n  - bob\n",
      ".org/groups/leads.yaml": "version: 1\nowners:\n  - ada\nmembers:\n  - ada\n",
      ".org/groups/reviewers.yaml": "version: 1\nmembers: []\n",
      "policies/.permissions": 'version: 2\ninherit: true\ngrants:\n  "@editors": write\n',
      "onboarding/.permissions": 'version: 2\ninherit: true\ngrants:\n  "@new-hires": read\n  "@editors": write\n',
      "onboarding/first-week.md": "# First week\n\nWho to meet and what to read.\n",
      // Only leads (and ada) can open it: members don't see it, nor that @leads is used there.
      "people/.permissions": 'version: 2\ninherit: false\ngrants:\n  "@leads": admin\n  ada: admin\n',
      "people/reviews.md": "# Reviews\n\nTwice a year.\n",
    },
  },
  "acme/engineering": {
    id: 900002,
    enabled: true,
    files: {
      ".org/identities.yaml": identities(["ada", "alice", "bob"]),
      ".permissions": 'version: 2\ngrants:\n  alice: read\n  ada: admin\n  "@backend": write\n',
      ".org/groups/backend.yaml": "version: 1\nmembers:\n  - alice\n",
      ".org/groups/platform.yaml": "version: 1\nmembers:\n  - ada\n  - bob\n",
      "README.md": "# Engineering\n\nHow we build and ship.\n",
      "architecture.md": "# Architecture\n\nA gateway, a control plane and a reader.\n",
    },
  },
  "acme/finance": {
    id: 900003,
    enabled: true,
    files: {
      ".org/identities.yaml": identities(["ada", "alice", "bob"]),
      ".permissions": "version: 2\ngrants:\n  ada: admin\n",
      "README.md": "# Finance\n\nBudgets and forecasts. Admins only.\n",
    },
  },
  "acme/archive": {
    id: 900004,
    enabled: false,
    files: {
      ".org/identities.yaml": identities(["ada", "alice", "bob"]),
      ".permissions": 'version: 2\ngrants:\n  "@all": read\n',
      "README.md": "# Archive\n\nNot served by GitFacet: never offered in the switcher.\n",
    },
  },
};
