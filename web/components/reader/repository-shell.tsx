import { ReaderSidebar } from "@/components/reader/reader-sidebar";
import { ViewAsBar } from "@/components/reader/view-as";
import { directoryFile } from "@/lib/reader";
import { myReadableRepos, readerView, type FacetSource } from "@/lib/server/reader";
import { currentSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { folderRoles, type OkContext } from "@/lib/view-as";
import { isManagedRepo, managedRepoSettingsPath, repoPublicId, repoReaderPath, repoShortName, repoWebPath, workspacePath } from "@/lib/workspace-paths";

/**
 * The repository's sidebar beside any of its pages: files, pull requests and settings. `ctx` is the
 * caller's own context on the default branch. Each page still checks the caller's rights itself.
 */
export async function RepositoryShell({ ctx, children }: { ctx: OkContext<FacetSource>; children: React.ReactNode }) {
  const { workspace, record } = ctx;
  // The repositories to switch between: only those the person can read, and only when there are several.
  const [row, session] = await Promise.all([store.getWorkspaceBySlug(workspace.slug), currentSession()]);
  const readable = row ? await myReadableRepos(row) : [];
  const repos = readable.map((r) => ({ name: repoPublicId(workspace.slug, r), href: repoReaderPath(workspace.slug, r) }));
  const { ctx: shown, viewAs } = await readerView(ctx, async () => ctx);
  const admin = session?.orgRole === "org:admin";
  const managed = isManagedRepo(record);
  const directory = directoryFile(shown.tree);
  const base = repoReaderPath(workspace.slug, record);
  const root = repoWebPath(workspace.slug, record);

  return (
    // App shell under the 49px app header, pinned to the bottom of the window (not a 100dvh
    // calculation, which can stop short of it): the sidebar and the page scroll on their own.
    <div className="fixed inset-x-0 top-[75px] bottom-0 sm:top-[49px] flex flex-col overflow-hidden">
      {viewAs?.current && <ViewAsBar repoId={viewAs.repoId} name={viewAs.current} base={base} />}
      <div className="flex min-h-0 flex-1">
        <ReaderSidebar
          tree={shown.tree}
          roles={folderRoles(shown)}
          base={base}
          title={repoShortName(record)}
          workspace={workspace.name}
          workspaceHref={admin ? workspacePath(workspace.slug) : null}
          repos={repos.length > 1 ? repos : []}
          current={repoPublicId(workspace.slug, record)}
          peopleHref={directory && repoReaderPath(workspace.slug, record, directory)}
          secretsHref={managed ? `${root}/secrets` : undefined}
          backupHref={managed && admin && record.repoSlug ? managedRepoSettingsPath(workspace.slug, record.repoSlug) : undefined}
          pullsHref={`${root}/pulls`}
          connectHref={root}
          assistantHref={`${root}/assistant`}
          viewAs={viewAs}
          defaultBranch={record.defaultBranch}
        />
        <div className="h-full min-w-0 flex-1 overflow-y-auto">{children}</div>
      </div>
    </div>
  );
}
