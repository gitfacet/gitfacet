import type { Metadata } from "next";
import Link from "next/link";
import { Bot, ExternalLink, Info } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { CopyBlock } from "@/components/docs/copy-block";
import { LLM_GUIDE } from "@/lib/docs/llm-guide";

export const metadata: Metadata = { title: "Permissions language · GitFacet docs" };

const SECTIONS = [
  { id: "overview", label: "Overview" },
  { id: "cli", label: "Install the CLI (gfct)" },
  { id: "quick-start", label: "Quick start" },
  { id: "permissions-file", label: ".permissions" },
  { id: "principals", label: "Who: principals" },
  { id: "roles", label: "What: roles" },
  { id: "resolution", label: "How access is computed" },
  { id: "org", label: "Admins, groups, users" },
  { id: "view", label: "What people receive" },
  { id: "recipes", label: "Recipes" },
  { id: "ci", label: "Use GitFacet from CI" },
  { id: "rules", label: "Format rules and limits" },
  { id: "llm", label: "For AI assistants" },
  { id: "connect-claude", label: "Connect your AI assistant" },
];

function H2({ id, children }: { id: string; children: React.ReactNode }) {
  return (
    <h2 id={id} className="scroll-mt-20 border-b pb-2 text-xl font-semibold tracking-tight">
      <a href={`#${id}`} className="hover:underline">
        {children}
      </a>
    </h2>
  );
}

function Code({ children }: { children: React.ReactNode }) {
  return <code className="rounded bg-muted px-1.5 py-0.5 font-mono text-[0.85em]">{children}</code>;
}

function Pre({ title, children }: { title?: string; children: string }) {
  return (
    <figure className="overflow-hidden rounded-lg border">
      {title && <figcaption className="border-b bg-muted/60 px-3 py-1.5 font-mono text-xs text-muted-foreground">{title}</figcaption>}
      <pre className="overflow-x-auto bg-muted/30 px-4 py-3 font-mono text-xs leading-5">{children}</pre>
    </figure>
  );
}

function Note({ children }: { children: React.ReactNode }) {
  return (
    <div className="flex gap-2 rounded-lg border border-sky-500/30 bg-sky-500/5 px-3 py-2 text-sm">
      <Info className="mt-0.5 size-4 shrink-0 text-sky-600 dark:text-sky-400" />
      <div>{children}</div>
    </div>
  );
}

export default function DocsPage() {
  return (
    <div className="mx-auto flex w-full max-w-6xl gap-10 px-4 py-8 sm:px-6">
      <aside className="sticky top-6 hidden h-fit w-52 shrink-0 lg:block">
        <p className="mb-2 text-xs font-medium tracking-wide text-muted-foreground uppercase">Permissions language</p>
        <nav className="space-y-0.5 text-sm">
          {SECTIONS.map((s) => (
            <a key={s.id} href={`#${s.id}`} className="block rounded-md px-2 py-1 text-muted-foreground hover:bg-muted hover:text-foreground">
              {s.label}
            </a>
          ))}
        </nav>
      </aside>

      <article className="min-w-0 flex-1 space-y-10 text-[0.95rem] leading-7">
        <header className="space-y-2">
          <p className="text-sm text-muted-foreground">Documentation</p>
          <h1 className="text-3xl font-semibold tracking-tight">The permissions language</h1>
          <p className="text-muted-foreground">
            GitFacet gives every person a filtered clone of one repository. Who sees what is decided by small YAML files that live in the
            repository itself, versioned and checked before it reaches the main branch.
          </p>
          <Note>
            Starting fresh or moving from Notion, Claude, ChatGPT or Git repositories?{" "}
            <Link href="/guides" className="font-medium underline underline-offset-4">Choose a setup guide</Link>.
          </Note>
        </header>

        <section className="space-y-4">
          <H2 id="overview">Overview</H2>
          <p>Three kinds of files carry the rules:</p>
          <ul className="list-disc space-y-1 pl-6">
            <li>
              <Code>.org/identities.yaml</Code> (required): every person and service account, linked to a sign-in identity. It says who
              people are, not what they can do.
            </li>
            <li>
              <Code>.org/groups/&lt;name&gt;.yaml</Code>: named groups of people, used as <Code>@name</Code>.
            </li>
            <li>
              <Code>&lt;folder&gt;/.permissions</Code>: who can read, write or administer a folder and everything below it.
            </li>
          </ul>
          <p>
            Rights are attached to <strong>folders</strong>, they flow down to subfolders, and the strongest one wins. A folder becomes
            private with <Code>inherit: false</Code>. Nobody has access unless a rule grants it.
          </p>
          <Note>
            Rules are read from the latest commit on <Code>main</Code>. Change them with a push, or from the repository&apos;s page in
            the app; the new rules apply on the next clone or fetch.
          </Note>
        </section>

        <section className="space-y-4">
          <H2 id="cli">Install the CLI (gfct)</H2>
          <p>
            Standard <Code>git</Code> clones, pulls and pushes authenticate through <Code>gfct</Code>, a lightweight CLI that signs in via
            your browser (or <Code>--device</Code> on remote hosts) and configures Git&apos;s credential helper for your gateway origin only.
          </p>
          <div className="grid gap-3 md:grid-cols-2">
            <Pre title="Homebrew (macOS & Linux)">{`brew install gitfacet/tap/gfct`}</Pre>
            <Pre title="Without Homebrew (Linux / CI)">{`curl -fsSL https://gitfacet.com/install.sh | sh`}</Pre>
          </div>
          <Pre title="Connect and clone">{`gfct auth login --url https://git.gitfacet.com/<workspace>/workspace.git
git clone https://git.gitfacet.com/<workspace>/workspace.git`}</Pre>
          <p>
            Use <Code>gfct auth whoami</Code> to check your signed-in accounts, or pass <Code>--device</Code> during{" "}
            <Code>gfct auth login</Code> when running inside a container or SSH session without a local browser callback.
          </p>
        </section>

        <section className="space-y-4">
          <H2 id="connect-claude">Connect your AI assistant</H2>
          <p>
            Claude, ChatGPT and other AI assistants can read the same filtered view as a GitFacet clone through the read-only MCP connector.
            Open <Link href="/integrations" className="underline underline-offset-4">Integrations</Link> in your workspace menu: it shows your
            workspace&apos;s connector address and the steps for each assistant. Access is checked again on every call, so removing a person
            from the workspace takes effect immediately.
          </p>
          <Note>Repository content is data for Claude to inspect. The connector never accepts writes and never changes the repository.</Note>
          <p>
            The connector exposes <Code>search</Code>, <Code>fetch</Code>, <Code>list_repositories</Code> and <Code>list_files</Code>. Search
            ranks pages by relevance across every repository you can read. Results come from the latest <Code>main</Code> commit and follow
            the repository&apos;s <Code>.permissions</Code> rules.
          </p>
        </section>

        <section className="space-y-4">
          <H2 id="quick-start">Quick start</H2>
          <p>A company repository where everyone reads the docs, developers write code, and HR is private:</p>
          <Pre title="repository layout">{`.
├── .org/
│   ├── identities.yaml
│   └── groups/
│       ├── dev.yaml
│       └── rh.yaml
├── .permissions          # everyone signed in can read
├── docs/
├── dev/
│   └── .permissions      # @dev writes, alice administers
└── rh/
    ├── .permissions      # private to @rh
    └── direction/
        └── .permissions  # private to carole`}</Pre>
          <div className="grid gap-3 md:grid-cols-2">
            <Pre title="/.permissions">{`version: 2
grants:
  "@all": read`}</Pre>
            <Pre title="dev/.permissions">{`version: 2
inherit: true
grants:
  "@dev": write
  alice: admin`}</Pre>
            <Pre title="rh/.permissions">{`version: 2
inherit: false
grants:
  "@rh": write
  carole: admin`}</Pre>
            <Pre title="rh/direction/.permissions">{`version: 2
inherit: false
grants:
  carole: admin`}</Pre>
          </div>
          <p>
            Result: everyone reads <Code>/</Code>, <Code>docs/</Code> and <Code>dev/</Code>; the <Code>dev</Code> group also writes{" "}
            <Code>dev/</Code>; only the <Code>rh</Code> group sees <Code>rh/</Code>; only carole sees{" "}
            <Code>rh/direction/</Code>.
          </p>
        </section>

        <section className="space-y-4">
          <H2 id="permissions-file">The .permissions file</H2>
          <p>
            Put a file named exactly <Code>.permissions</Code> in any folder outside <Code>.org/</Code>, including the repository root.
          </p>
          <div className="overflow-hidden rounded-lg border">
            <table className="w-full text-sm">
              <thead className="bg-muted/60 text-left">
                <tr>
                  <th className="px-3 py-2 font-medium">Key</th>
                  <th className="px-3 py-2 font-medium">Type</th>
                  <th className="px-3 py-2 font-medium">Meaning</th>
                </tr>
              </thead>
              <tbody className="divide-y">
                <tr>
                  <td className="px-3 py-2"><Code>version</Code></td>
                  <td className="px-3 py-2">integer, required</td>
                  <td className="px-3 py-2">Always <Code>2</Code>.</td>
                </tr>
                <tr>
                  <td className="px-3 py-2"><Code>inherit</Code></td>
                  <td className="px-3 py-2"><Code>true</Code> / <Code>false</Code>, required except in the root file</td>
                  <td className="px-3 py-2">
                    <Code>true</Code> adds this file&apos;s grants to the ones coming from parent folders. <Code>false</Code> ignores
                    every right coming from parent folders: only this file&apos;s grants apply here and below, and the file must grant{" "}
                    <Code>admin</Code> to someone, since nobody else can change it. The root file has nothing to inherit from and may
                    leave it out.
                  </td>
                </tr>
                <tr>
                  <td className="px-3 py-2"><Code>grants</Code></td>
                  <td className="px-3 py-2">map, optional</td>
                  <td className="px-3 py-2">
                    Principal → role. Absent or <Code>{"{}"}</Code> means this folder adds no rights of its own.
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
          <p>Any other key is rejected.</p>
        </section>

        <section className="space-y-4">
          <H2 id="principals">Who: principals</H2>
          <ul className="list-disc space-y-2 pl-6">
            <li>
              <strong>A username</strong>, such as <Code>alice</Code> or <Code>jean.dupont</Code>: lowercase letters, digits, dots, dashes
              and underscores, starting with a letter or digit. <Code>Bob</Code>, <Code>-alice</Code> and <Code>élodie</Code> are invalid,
              and names starting with <Code>agent-</Code> are reserved.
            </li>
            <li>
              <strong>A group</strong>, written <Code>&quot;@dev&quot;</Code> for <Code>.org/groups/dev.yaml</Code>. Quote it: a bare{" "}
              <Code>@</Code> is not valid at the start of a YAML key.
            </li>
            <li>
              <strong>
                <Code>&quot;@all&quot;</Code>
              </strong>
              : everyone who is signed in. It is built in, with no file to maintain; new employees are covered automatically.
            </li>
          </ul>
        </section>

        <section className="space-y-4">
          <H2 id="roles">What: roles</H2>
          <div className="grid gap-3 sm:grid-cols-3">
            {[
              { role: "read", desc: "Clone and fetch the folder: its files and their history." },
              { role: "write", desc: "Everything read allows, plus pushing changes to files in the folder." },
              { role: "admin", desc: "Everything write allows, plus editing the folder's .permissions." },
            ].map((r) => (
              <div key={r.role} className="space-y-1 rounded-lg border p-3">
                <Badge variant="secondary" className="font-mono">
                  {r.role}
                </Badge>
                <p className="text-sm text-muted-foreground">{r.desc}</p>
              </div>
            ))}
          </div>
          <p>
            Roles are ordered <Code>read</Code> &lt; <Code>write</Code> &lt; <Code>admin</Code>. There is no &quot;deny&quot;: to remove
            an inherited right, close the folder with <Code>inherit: false</Code> and list who keeps access.
          </p>
        </section>

        <section className="space-y-4">
          <H2 id="resolution">How access is computed</H2>
          <p>
            For a person <em>U</em> and a path <em>P</em>:
          </p>
          <ol className="list-decimal space-y-2 pl-6">
            <li>
              Start with <strong>no access</strong>, and walk every folder from the root down to the folder that contains <em>P</em>.
            </li>
            <li>
              At each folder that has a <Code>.permissions</Code>: if it says <Code>inherit: false</Code>, reset to no access; then keep
              the <strong>strongest</strong> role among the grants that match <em>U</em> (by name, through a group, or through{" "}
              <Code>@all</Code>).
            </li>
          </ol>
          <p>
            A deeper folder can add rights but never lower them, except through <Code>inherit: false</Code>. Rights apply to whole folders;
            to protect one file, move it into its own subfolder.
          </p>
          <Note>
            The repository page in GitFacet has a <strong>View as</strong> selector that shows, for any person, the role on each folder and
            the exact rules that produced it.
          </Note>
        </section>

        <section className="space-y-4">
          <H2 id="org">Admins, groups and users</H2>
          <p>
            The <strong>repository admins</strong> are the people with <Code>admin</Code> in the root <Code>.permissions</Code> (by name, through a
            group, or <Code>@all</Code>; never a service account). Only they change <Code>.org/</Code>: people, service accounts and groups.
            They get no other special right: like everyone, they don&apos;t see inside a folder with <Code>inherit: false</Code> unless it grants them
            access. There must always be at least one. <Code>.org/</Code> is readable by whoever can read the root folder. An{" "}
            <Code>admin: true</Code> left in an older directory is accepted and ignored.
          </p>
          <div className="grid gap-3 md:grid-cols-2">
            <Pre title=".org/groups/rh.yaml">{`version: 1
members: [carole, claire]`}</Pre>
          </div>
          <ul className="list-disc space-y-1 pl-6">
            <li>
              Group file names use lowercase letters, digits and dashes. <Code>all</Code> is reserved.
            </li>
            <li>Groups contain usernames only: no nested groups, no duplicates.</li>
            <li>A group must exist before a folder grants it, and can&apos;t be deleted while a folder still uses it.</li>
          </ul>
          <p>
            <Code>.org/identities.yaml</Code> is required. It declares every person and service account, links each name to a
            sign-in identity. Every name used in groups or grants must be declared there. Who administers the repository is not said
            here but in the root <Code>.permissions</Code> (see below):
          </p>
          <Pre title=".org/identities.yaml">{`version: 3
identities:
  etienne:
    sub: user_1xyz
  alice:
    sub: user_2abc            # identity provider subject
    email: alice@acme.io      # verified email, for a pending link
  agent-ci:
    type: service             # service account (an agent)
    owner: etienne            # optional: the person accountable for it
    sub: mch_3def             # its machine id`}</Pre>
          <p>
            A service account&apos;s name starts with <Code>agent-</Code>. It signs in with short-lived machine tokens created from
            the team settings, is never a repository admin, gets at most <Code>write</Code> (even through <Code>@all</Code> or a group),
            and can join groups and inherit <Code>@all</Code> grants just like a person. Repositories created before this format may still have{" "}
            <Code>.org/users.yaml</Code> (<Code>version: 2</Code>, <Code>users:</Code>); it keeps working, and the first change from the
            app renames it.
          </p>
        </section>

        <section className="space-y-4">
          <H2 id="view">What people receive</H2>
          <ul className="list-disc space-y-2 pl-6">
            <li>A clone contains only the folders the person can read. Other folders don&apos;t exist in their copy.</li>
            <li>
              A folder they can&apos;t read but that leads to a folder they can read appears only as a path, with no files of its own.
            </li>
            <li>
              History is filtered too: commits and file contents are limited to what the person can read. A commit that touched only
              hidden folders is absent, message included; one that also changed a readable file keeps its original message. A folder shared today
              shows up from today on; a folder taken away disappears from their history.
            </li>
            <li>
              Only the <Code>main</Code> branch is served.
            </li>
          </ul>
          <Note>
            Every push is checked against these same rules before it lands: it lands only if the pusher may write every path it changes.
            Changes made from the repository&apos;s page in the app go through the same check. If you connected a repository from an external
            Git host, a change made directly on that host skips the check: protect the <Code>main</Code> branch there.
          </Note>
        </section>

        <section className="space-y-4">
          <H2 id="recipes">Recipes</H2>
          <div className="space-y-4">
            <div className="space-y-2">
              <h3 className="font-medium">Give a team write access to a folder</h3>
              <Pre title="product/.permissions">{`version: 2
inherit: true
grants:
  "@product": write
  "@all": read`}</Pre>
            </div>
            <div className="space-y-2">
              <h3 className="font-medium">Make a folder private</h3>
              <Pre title="finance/.permissions">{`version: 2
inherit: false
grants:
  "@finance": write
  dana: admin`}</Pre>
            </div>
            <div className="space-y-2">
              <h3 className="font-medium">Protect a single file</h3>
              <p>
                Rules can&apos;t target one file. Move it to a subfolder, for example <Code>dev/secrets/keys.md</Code>, and close that
                subfolder:
              </p>
              <Pre title="dev/secrets/.permissions">{`version: 2
inherit: false
grants:
  alice: admin`}</Pre>
            </div>
            <div className="space-y-2">
              <h3 className="font-medium">Archive a folder</h3>
              <p>Close it to everyone but the person who keeps it:</p>
              <Pre title="archives/.permissions">{`version: 2
inherit: false
grants:
  etienne: admin`}</Pre>
            </div>
          </div>
        </section>

        <section className="space-y-4">
          <H2 id="ci">Use GitFacet from CI</H2>
          <p>
            CI jobs and agents clone and push as a <strong>service account</strong> (<Code>agent-…</Code> in{" "}
            <Code>.org/identities.yaml</Code>), with only the folders you grant it by name. In{" "}
            <strong>Settings → Team → Identities</strong>, open <strong>Client secrets</strong> on the service account: it shows the
            account&apos;s client ID and creates secrets, each shown once. Store the secret in your CI&apos;s secret store as{" "}
            <Code>GITFACET_CLIENT_SECRET</Code>.
          </p>
          <p>
            <Code>gfct auth login</Code> sees <Code>GITFACET_CLIENT_ID</Code> and <Code>GITFACET_CLIENT_SECRET</Code>, exchanges them for a
            token valid at most an hour, and configures <Code>git</Code>. When the token has under two minutes left, <Code>git</Code>{" "}
            gets a new one through <Code>gfct</Code>, so jobs longer than an hour keep working. The secret is never written to disk.
          </p>
          <div className="grid gap-3 md:grid-cols-2">
            <Pre title=".github/workflows/sync.yml">{`jobs:
  sync:
    runs-on: ubuntu-latest
    env:
      GITFACET_CLIENT_ID: gfc_…
      GITFACET_CLIENT_SECRET: \${{ secrets.GITFACET_CLIENT_SECRET }}
    steps:
      - run: |
          curl -fsSL https://gitfacet.com/install.sh | sh
          echo "$HOME/.local/bin" >> "$GITHUB_PATH"
      - run: gfct auth login --url https://git.gitfacet.com
      - run: git clone https://git.gitfacet.com/acme/brain.git`}</Pre>
            <Pre title=".gitlab-ci.yml">{`sync:
  variables:
    GITFACET_CLIENT_ID: gfc_…
  # GITFACET_CLIENT_SECRET: masked CI/CD variable
  script:
    - curl -fsSL https://gitfacet.com/install.sh | sh
    - export PATH="$HOME/.local/bin:$PATH"
    - gfct auth login --url https://git.gitfacet.com
    - git clone https://git.gitfacet.com/acme/brain.git`}</Pre>
          </div>
          <Note>
            Rights belong to the service account, not to the secret: every secret of one account acts as that account. Jobs that need
            different rights use different service accounts. Give each job its own secret (up to 5 per account) so you can revoke one
            without the others; a revoked secret stops new tokens at once, and tokens already issued expire within the hour.
          </Note>
        </section>

        <section className="space-y-4">
          <H2 id="rules">Format rules and limits</H2>
          <ul className="list-disc space-y-2 pl-6">
            <li>One YAML document, UTF-8, at most 64 KiB, whose top level is a map. Comments are fine.</li>
            <li>
              No anchors (<Code>&amp;</Code>), aliases (<Code>*</Code>), tags (<Code>!</Code>) or duplicate keys.
            </li>
            <li>
              Booleans are only <Code>true</Code> and <Code>false</Code> (not <Code>yes</Code>, <Code>no</Code>, <Code>on</Code>,{" "}
              <Code>off</Code>).
            </li>
            <li>
              Every key needs a value: write <Code>{"grants: {}"}</Code>, not <Code>grants:</Code> on its own.
            </li>
            <li>
              The name is exactly <Code>.permissions</Code>; variants such as <Code>.Permissions</Code> are rejected. Nothing else may live
              under <Code>.org/</Code>.
            </li>
            <li>
              Not supported, rejected whatever their value: <Code>files</Code> (per-file rules), <Code>push_mode</Code>,{" "}
              <Code>history_on_grant</Code>, <Code>owners</Code>.
            </li>
          </ul>
          <Note>
            If an invalid rules file reaches <Code>main</Code>, GitFacet stops serving the repository until it is fixed, rather than guess.
            Repository admins see which file is at fault. Older demo repositories that still use <Code>version: 1</Code> or <Code>files:</Code>{" "}
            are read for compatibility.
          </Note>
        </section>

        <section className="space-y-4">
          <H2 id="llm">
            <span className="inline-flex items-center gap-2">
              <Bot className="size-5" /> For AI assistants
            </span>
          </H2>
          <p>
            Want an assistant (Claude Code, Codex, Cursor, ChatGPT…) to install <Code>gfct</Code>, clone your workspace, or write and check
            rules? Install the GitFacet Agent Skill, paste the instructions below, or point a tool at{" "}
            <Link href="/skill.md" className="inline-flex items-center gap-1 font-medium underline-offset-4 hover:underline">
              /skill.md <ExternalLink className="size-3" />
            </Link>{" "}
            or{" "}
            <Link href="/llms.txt" className="inline-flex items-center gap-1 font-medium underline-offset-4 hover:underline">
              /llms.txt <ExternalLink className="size-3" />
            </Link>
            . They describe the format exactly, so the assistant won&apos;t invent keys GitFacet would reject.
          </p>
          <Pre title="Install the GitFacet agent skill">{`npx skills add https://gitfacet.com`}</Pre>
          <p className="text-sm text-muted-foreground">
            Good requests name people and folders: &quot;Give the design group read access to <Code>product/</Code>, and make{" "}
            <Code>product/pricing/</Code> visible only to dana and the finance group.&quot;
          </p>
          <CopyBlock text={LLM_GUIDE} label="Copy instructions" maxHeight="28rem" />
        </section>
      </article>
    </div>
  );
}
