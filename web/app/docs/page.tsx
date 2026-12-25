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
  { id: "git-workflow", label: "Git workflow & troubleshooting" },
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
  { id: "agent-skills", label: "Agent Skills" },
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
            Rules are read from the latest commit on <Code>main</Code>, which is the policy authority for every visible branch. Change
            them with a push, or from the repository&apos;s page in the app; the new rules apply on the next clone or fetch.
          </Note>
        </section>

        <section className="space-y-4">
          <H2 id="cli">Install the CLI (gfct)</H2>
          <p>
            Standard <Code>git</Code> clones, pulls and pushes authenticate through <Code>gfct</Code>, a lightweight CLI that signs in via
            OAuth in your browser (or <Code>--device --no-browser</Code> on remote hosts) — never passwords — and configures Git for your
            gateway origin only.
          </p>
          <div className="grid gap-3 md:grid-cols-2">
            <Pre title="Homebrew (macOS & Linux)">{`brew install gitfacet/tap/gfct`}</Pre>
            <Pre title="Without Homebrew (Linux / CI)">{`curl -fsSL https://gitfacet.com/install.sh | sh`}</Pre>
          </div>
          <Pre title="Connect and shallow-clone main">{`gfct auth login --url https://git.gitfacet.com
git clone --depth=1 https://git.gitfacet.com/<workspace>/workspace.git`}</Pre>
          <p>
            Unless <Code>--skip-git-config</Code> is passed, <Code>gfct auth login</Code> automatically configures Git&apos;s credential helper
            plus <Code>pull.rebase = true</Code> and <Code>rebase.autoStash = true</Code> scoped strictly to that gateway origin via{" "}
            <Code>includeIf &quot;hasconfig:remote.*.url:&lt;origin&gt;/**&quot;</Code>, leaving GitHub and other remotes untouched. On Git
            older than 2.36 or with <Code>--skip-git-config</Code>, set them per clone:
          </p>
          <Pre title="Manual per-repo fallback">{`git config pull.rebase true
git config rebase.autoStash true`}</Pre>
          <p>
            Use <Code>gfct auth whoami</Code> to inspect signed-in accounts, <Code>gfct auth switch --profile &lt;name&gt;</Code> (or{" "}
            <Code>GF_PROFILE=&lt;name&gt; git ...</Code>) to switch profiles, and <Code>--device --no-browser</Code> during{" "}
            <Code>gfct auth login</Code> inside a container or SSH session without a local browser callback.
          </p>
        </section>

        <section className="space-y-4">
          <H2 id="git-workflow">Git workflow, moves &amp; troubleshooting</H2>
          <div className="space-y-2">
            <h3 className="font-medium">Shallow clones on main</h3>
            <p>
              Prefer shallow clones (<Code>git clone --depth=1</Code>) by default for faster fetches and minimal local storage, especially
              on large repositories. The default branch (<Code>main</Code>) is the policy authority. Create non-default branches from
              visible tips, update them with fast-forward pushes, use a constrained <Code>--force-with-lease</Code> only for safe rewrites,
              and delete them with a fresh lease. Push one ref at a time. A tag is accepted on a commit you can see and whose changed files
              you can all write; only a repository administrator moves or deletes a tag. Changes to <Code>.permissions</Code> and
              <Code>.org/**</Code> are allowed on <Code>main</Code> only.
            </p>
          </div>

          <div className="space-y-2">
            <h3 className="font-medium">Sync after a permission revocation</h3>
            <p>
              Use <Code>gfct sync</Code> after a permission revocation or visible history rewrite. Use <Code>git sync</Code> when the Git
              integration provides it, or <Code>gfct sync --all</Code> for multiple local branches, including local-only branches. The
              command preserves evidence, replays only proven visible work, and places uncertain local commits in a quarantine ref for
              review. After alignment is complete and no quarantine remains, <Code>gfct sync --purge-local</Code> can remove verified
              unreachable recovery objects in an exclusive clone.
            </p>
          </div>

          <div className="space-y-2">
            <h3 className="font-medium">Moving and deleting files across permission boundaries</h3>
            <p>
              Every commit&apos;s modified paths must share the exact same set of readers so commit messages cannot leak across audiences
              (with two exceptions: an exact-rename-only narrowing move, or a repository-admin commit touching only <Code>.org/**</Code> and{" "}
              <Code>**/.permissions</Code>).
            </p>
            <ul className="list-disc space-y-2 pl-6">
              <li>
                <strong>Same permission scope (same readers):</strong> move or delete normally with <Code>git mv</Code> or{" "}
                <Code>git rm</Code>. Deleting all visible files in a folder leaves hidden subfolders untouched.
              </li>
              <li>
                <strong>Private / narrower → broader / shared folder (2 commits):</strong> a single-commit <Code>git mv</Code> is refused
                with <Code>different-readers</Code> because the destination&apos;s readers are not a subset of the source&apos;s readers.
                Commit 1: copy the file to the destination (note that this shares its content with the broader folder&apos;s readers).
                Commit 2: delete the source with <Code>git rm</Code>.
              </li>
              <li>
                <strong>Shared / broader → private / narrower folder (single-commit exact <Code>git mv</Code>):</strong> run{" "}
                <Code>git mv &lt;src&gt; &lt;dst&gt;</Code> and commit it <em>alone</em> — with no content edits and no other path changes
                in that commit (edit the file in a following commit if needed). An exact narrowing move intentionally triggers{" "}
                <strong>retroactive history rewriting</strong>: the moved file disappears from all past commits for readers who lose access,
                while destination readers keep its full history.
              </li>
            </ul>
          </div>

          <div className="space-y-2">
            <h3 className="font-medium">Recovering from history rewrites</h3>
            <p>
              Commit SHAs are computed from each person&apos;s filtered tree. When permissions are revoked, a folder is closed with{" "}
              <Code>inherit: false</Code>, or a file is moved via exact <Code>git mv</Code> into a narrower folder, affected views receive a
              forced update on <Code>origin/main</Code> with rewritten SHAs.
            </p>
            <ul className="list-disc space-y-2 pl-6">
              <li>
                <strong>Always sync with <Code>gfct sync</Code></strong> (or <Code>git pull --rebase --depth=1</Code> in shallow clones). With no local commits, <Code>git fetch &amp;&amp; git reset --hard origin/main</Code> also realigns cleanly.
              </li>
              <li>
                <strong>Never run <Code>git pull --no-rebase</Code>:</strong> it creates a merge commit (or fails with unrelated histories),
                which is always rejected on push with <Code>merge: redo your work with git pull --rebase</Code>.
              </li>
              <li>
                <strong>Never run bare <Code>git rebase origin/main</Code> without <Code>--fork-point</Code>:</strong> after a rewrite,
                bare rebase can replay pre-rewrite or masked commits and trigger conflicts or <Code>unauthorized</Code> errors.{" "}
                <Code>git pull --rebase</Code> uses <Code>--fork-point</Code> automatically.
              </li>
              <li>
                <strong>Resolving <Code>DU</Code> (modify/delete) conflicts:</strong> if a file you edited locally was hidden or moved
                upstream, run <Code>git rm &lt;path&gt;</Code> (copying your edits to an allowed path first if needed), then{" "}
                <Code>git rebase --continue</Code>.
              </li>
              <li>
                <strong>Optional local disk purge:</strong> to evict unreachable pre-rewrite objects from <Code>.git/objects</Code>{" "}
                immediately, run <Code>git reflog expire --expire=now --all &amp;&amp; git gc --prune=now</Code> (or make a fresh{" "}
                <Code>git clone --depth=1</Code>).
              </li>
            </ul>
          </div>

          <div className="space-y-2">
            <h3 className="font-medium">Troubleshooting git-acl push refusals &amp; HTTP errors</h3>
            <p>
              Push refusals report <Code>remote: git-acl: denied: &lt;path&gt;: &lt;code&gt;: &lt;explanation&gt;</Code>. Pushes are
              all-or-nothing: if any commit fails a check, nothing is written upstream.
            </p>
            <div className="overflow-x-auto rounded-lg border">
              <table className="w-full text-sm">
                <thead className="bg-muted/60 text-left">
                  <tr>
                    <th className="px-3 py-2 font-medium">Error / Code</th>
                    <th className="px-3 py-2 font-medium">Cause</th>
                    <th className="px-3 py-2 font-medium">Recovery</th>
                  </tr>
                </thead>
                <tbody className="divide-y">
                  <tr>
                    <td className="px-3 py-2"><Code>unauthorized</Code></td>
                    <td className="px-3 py-2">
                      Missing <Code>write</Code> (<Code>admin</Code> for <Code>.permissions</Code>, root <Code>admin</Code> for{" "}
                      <Code>.org/</Code>), hidden-path collision, or case/Unicode variant of an upstream path.
                    </td>
                    <td className="px-3 py-2">
                      Check <Code>gfct auth whoami</Code> / <Code>GF_PROFILE</Code>, drop or move unauthorized changes, and avoid
                      case/Unicode collisions.
                    </td>
                  </tr>
                  <tr>
                    <td className="px-3 py-2"><Code>different-readers</Code></td>
                    <td className="px-3 py-2">
                      Commit modifies paths with different reader sets, edits during a cross-boundary move, or moves private → broader in
                      one commit.
                    </td>
                    <td className="px-3 py-2">
                      Split commits by folder/reader set; for broader → private use exact <Code>git mv</Code> alone then edit; for private →
                      broader copy then delete in 2 commits.
                    </td>
                  </tr>
                  <tr>
                    <td className="px-3 py-2"><Code>fast-forward</Code></td>
                    <td className="px-3 py-2">
                      Local <Code>main</Code> is behind <Code>origin/main</Code> (concurrent push or rewrite) or force-push attempted.
                    </td>
                    <td className="px-3 py-2">
                      Run <Code>gfct sync</Code> (or <Code>git pull --rebase --depth=1</Code> in a shallow clone) and push again; never force-push.
                    </td>
                  </tr>
                  <tr>
                    <td className="px-3 py-2"><Code>merge</Code></td>
                    <td className="px-3 py-2">Push includes a merge commit (e.g. from <Code>git pull --no-rebase</Code>).</td>
                    <td className="px-3 py-2">
                      Linearize onto <Code>origin/main</Code> with <Code>git pull --rebase</Code> and push again.
                    </td>
                  </tr>
                  <tr>
                    <td className="px-3 py-2"><Code>branch</Code></td>
                    <td className="px-3 py-2">A tag or multi-ref push, or a branch operation outside the main-governed workflow.</td>
                    <td className="px-3 py-2">
                      Push one visible branch from an allowed tip. Keep <Code>.permissions</Code> and <Code>.org/**</Code> changes on <Code>main</Code>.
                    </td>
                  </tr>
                  <tr>
                    <td className="px-3 py-2"><Code>format</Code></td>
                    <td className="px-3 py-2">
                      Invalid <Code>.permissions</Code> / <Code>.org/*.yaml</Code>, reserved/ambiguous filename, disallowed file in{" "}
                      <Code>.org/</Code>, submodule, or symlink. Relative symlinks are accepted once the root{" "}
                      <Code>.permissions</Code> says <Code>symlinks: intra-facet</Code>, when everyone who reads the link can read its target. A linked folder needs exactly the same readers as the link.
                    </td>
                    <td className="px-3 py-2">Fix the reported file, rewrite the offending local commit, and push again.</td>
                  </tr>
                  <tr>
                    <td className="px-3 py-2"><Code>file-too-large</Code> / <Code>push-too-large</Code></td>
                    <td className="px-3 py-2">
                      File over 100 MiB in any pushed commit (Git LFS is not supported) or pack over 256 MiB.
                    </td>
                    <td className="px-3 py-2">Remove the oversized file from every unpushed commit, or push in smaller batches.</td>
                  </tr>
                  <tr>
                    <td className="px-3 py-2"><Code>rate-limit</Code></td>
                    <td className="px-3 py-2">Too many pushes from the same identity within one minute (HTTP <Code>429</Code>).</td>
                    <td className="px-3 py-2">Wait ~60 seconds, batch commits into fewer pushes, and retry.</td>
                  </tr>
                  <tr>
                    <td className="px-3 py-2"><Code>empty-commit</Code></td>
                    <td className="px-3 py-2">An unpushed commit changes no paths.</td>
                    <td className="px-3 py-2">Drop empty commits (<Code>git rebase origin/main</Code>) and push again.</td>
                  </tr>
                  <tr>
                    <td className="px-3 py-2"><Code>VIEW_DIFFERS</Code> warning</td>
                    <td className="px-3 py-2">
                      Push <strong>succeeded</strong>, but your view SHA changed (for example after editing <Code>.permissions</Code>).
                    </td>
                    <td className="px-3 py-2">
                      Do not re-push; run <Code>gfct sync</Code> before your next push.
                    </td>
                  </tr>
                  <tr>
                    <td className="px-3 py-2">HTTP <Code>401</Code> / <Code>403</Code> / <Code>503</Code></td>
                    <td className="px-3 py-2">
                      <Code>401</Code>: missing/expired/revoked token; <Code>403</Code>: identity absent from{" "}
                      <Code>.org/identities.yaml</Code> or wrong profile; <Code>503</Code>: transient outage, view changed, or invalid rules
                      on <Code>main</Code>.
                    </td>
                    <td className="px-3 py-2">
                      On <Code>401</Code> re-run <Code>gfct auth login</Code>; on <Code>403</Code> check <Code>gfct auth whoami</Code> /{" "}
                      <Code>GF_PROFILE</Code>; on <Code>503</Code> wait briefly and retry (Git keeps your token on <Code>503</Code>).
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>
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
            Workspace admins who also administer the repository have a <strong>View as</strong> selector in the web reader, above
            the file tree. It shows the repository as another person sees it, limited to what the admin can open too.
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
            the repository&apos;s People &amp; service accounts page, is never a repository admin, gets at most <Code>write</Code> (even through <Code>@all</Code> or a group),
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
              The default branch, normally <Code>main</Code>, governs policies and permissions. Other branches are served only when their
              tips are visible to the caller.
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
            the repository&apos;s <strong>People &amp; service accounts</strong> page (<Code>.org/identities</Code>), find <strong>Client secrets</strong> on the service account: it shows the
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
      - run: git clone --depth=1 https://git.gitfacet.com/acme/brain.git`}</Pre>
            <Pre title=".gitlab-ci.yml">{`sync:
  variables:
    GITFACET_CLIENT_ID: gfc_…
  # GITFACET_CLIENT_SECRET: masked CI/CD variable
  script:
    - curl -fsSL https://gitfacet.com/install.sh | sh
    - export PATH="$HOME/.local/bin:$PATH"
    - gfct auth login --url https://git.gitfacet.com
    - git clone --depth=1 https://git.gitfacet.com/acme/brain.git`}</Pre>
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
          <H2 id="agent-skills">Agent Skills</H2>
          <p>
            Coding agents (Claude Code, Codex, Cursor and other Agent Skills-compatible tools) can install the public GitFacet skill
            directly from <Code>gitfacet.com</Code> so they follow the right CLI, Git and permissions playbook automatically:
          </p>
          <Pre title="Install the GitFacet Agent Skill">{`npx skills add https://gitfacet.com`}</Pre>
          <p>Agents and tooling can also discover or fetch the documentation endpoints directly:</p>
          <ul className="list-disc space-y-1 pl-6">
            <li>
              <Link href="/skill.md" className="inline-flex items-center gap-1 font-medium underline-offset-4 hover:underline">
                /skill.md <ExternalLink className="size-3" />
              </Link>{" "}
              — direct Markdown skill file.
            </li>
            <li>
              <Link
                href="/.well-known/skills/gitfacet/SKILL.md"
                className="inline-flex items-center gap-1 font-medium underline-offset-4 hover:underline"
              >
                /.well-known/skills/gitfacet/SKILL.md <ExternalLink className="size-3" />
              </Link>{" "}
              — well-known skill path (indexed by <Code>/.well-known/skills/index.json</Code> and{" "}
              <Code>/.well-known/agent-skills/index.json</Code>).
            </li>
            <li>
              <Link href="/llms.txt" className="inline-flex items-center gap-1 font-medium underline-offset-4 hover:underline">
                /llms.txt <ExternalLink className="size-3" />
              </Link>{" "}
              — concise plain-text reference for any LLM or chat assistant.
            </li>
          </ul>
          <p>What the Agent Skill teaches coding agents:</p>
          <ul className="list-disc space-y-1 pl-6">
            <li>
              <strong>Setup &amp; auth:</strong> installing <Code>gfct</Code>, OAuth / device / service-account login, profile switching, and
              domain-scoped Git config (<Code>pull.rebase</Code>, <Code>rebase.autoStash</Code>).
            </li>
            <li>
              <strong>Clone &amp; sync workflow:</strong> shallow clones (<Code>--depth=1</Code>) on <Code>main</Code> and linear rebasing.
            </li>
            <li>
              <strong>Moves &amp; rewrites:</strong> moving files across permission boundaries, retroactive history rewrites, avoiding{" "}
              <Code>--no-rebase</Code> / bare rebase pitfalls, and resolving <Code>DU</Code> conflicts.
            </li>
            <li>
              <strong>Troubleshooting &amp; rules:</strong> recovering from <Code>git-acl</Code> push refusals and HTTP errors, and writing
              strict <Code>.permissions</Code> and <Code>.org/*.yaml</Code> files.
            </li>
          </ul>
        </section>

        <section className="space-y-4">
          <H2 id="llm">
            <span className="inline-flex items-center gap-2">
              <Bot className="size-5" /> For AI assistants
            </span>
          </H2>
          <p>
            Want an assistant (Claude Code, Codex, Cursor, ChatGPT…) to install <Code>gfct</Code>, clone your workspace, or write and check
            rules? Install the Agent Skill above, paste the instructions below, or point a tool at{" "}
            <Link href="/skill.md" className="inline-flex items-center gap-1 font-medium underline-offset-4 hover:underline">
              /skill.md <ExternalLink className="size-3" />
            </Link>{" "}
            or{" "}
            <Link href="/llms.txt" className="inline-flex items-center gap-1 font-medium underline-offset-4 hover:underline">
              /llms.txt <ExternalLink className="size-3" />
            </Link>
            . They describe the format and Git workflow exactly, so the assistant won&apos;t invent keys GitFacet would reject.
          </p>
          <p className="text-sm text-muted-foreground">
            Good requests name people and folders: &quot;Give the design group read access to <Code>product/</Code>, and make{" "}
            <Code>product/pricing/</Code> visible only to dana and the finance group.&quot;
          </p>
          <CopyBlock text={LLM_GUIDE} label="Copy instructions" maxHeight="28rem" />
        </section>

        <section className="space-y-4">
          <H2 id="connect-claude">Connect your AI assistant</H2>
          <p>
            Claude, ChatGPT and other AI assistants can read the same filtered view as a GitFacet clone through the MCP connector.
            Open <Link href="/integrations" className="underline underline-offset-4">Integrations</Link> in the top bar, then AI assistant: it shows your
            workspace&apos;s connector address and the steps for each assistant. Access is checked again on every call, so removing a person
            from the workspace takes effect immediately.
          </p>
          <Note>Repository tools are read-only. You can separately grant <Code>pulls:write</Code> to let an assistant open, comment on, review, close and merge pull requests with your permissions.</Note>
          <p>
            The connector offers <Code>pr_list</Code>, <Code>pr_view</Code>, <Code>pr_diff</Code> and other review tools alongside <Code>list_skills</Code>, <Code>search</Code>, <Code>fetch</Code>, <Code>list_repositories</Code> and <Code>list_files</Code>. Search
            ranks pages by relevance across every repository you can read. Results come from the latest <Code>main</Code> commit and follow
            the repository&apos;s <Code>.permissions</Code> rules.
          </p>
          <p>
            Assistants may follow a <Code>SKILL.md</Code> file from the default branch when it fits your request, so limit who can write to the
            folders that hold skills.
          </p>
        </section>
      </article>
    </div>
  );
}
