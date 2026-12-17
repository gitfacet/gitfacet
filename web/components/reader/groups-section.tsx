import { Users } from "lucide-react";
import { GroupsEditor } from "@/components/reader/groups-editor";
import type { RepoModel } from "@/lib/acl";
import { groupRows, identitiesOf, readsRules } from "@/lib/groups";

/**
 * The page at `.org/groups`, in either reader route. Grants are only listed where the reader may read
 * the folder's rules: a hidden folder answers like a missing one. The editor is offered to repository admins of this
 * head; the server checks it again on every change.
 */
export function GroupsSection({ repoId, model, me, admin, link, initial }: {
  repoId: string;
  model: RepoModel;
  /** The reader's name in the directory, "" if they aren't in it. */
  me: string;
  admin: boolean;
  link: (path: string) => string;
  initial: string | null;
}) {
  const rows = groupRows(model, readsRules(model, me)).map((r) => (admin ? r : { ...r, hiddenGrants: false }));
  const links = Object.fromEntries(rows.flatMap((r) => r.grants.map((g) => [g.dir, link(g.dir)])));
  const empty = rows.length === 1; // only the built-in @all
  return (
    <>
      <header className="mb-8">
        <div className="mb-4 flex size-[72px] items-center justify-center rounded-xl bg-muted/70">
          <Users className="size-9 text-foreground/70" />
        </div>
        <h1 className="text-[2.5rem] leading-[1.15] font-bold tracking-tight">Groups</h1>
        <p className="mt-3 max-w-2xl text-sm text-muted-foreground">
          A group gives the same access to everyone in it: share a folder with <span className="font-mono">@name</span> once, then change who&apos;s in it here.{" "}
          {admin ? "Each change is one commit, reviewed before it's written." : "Only repository admins can change them."}
        </p>
        {empty && (
          <p className="mt-2 max-w-2xl text-sm text-muted-foreground">
            {admin ? "This repository has no group yet: create the first one with New group." : "This repository has no group yet."}
          </p>
        )}
      </header>
      <GroupsEditor repoId={repoId} rows={rows} identities={identitiesOf(model)} links={links} editable={admin} initial={initial} />
    </>
  );
}
