"use client";

import { ReviewCommit, type Commit } from "@/components/commit-dialog";
import type { RemovalPreview } from "@/lib/identity-removal";
import { identitiesUrl } from "./identity-changes";

type Props = {
  repoId: string;
  repoName: string;
  name: string;
  onClose: () => void;
  onCommitted: (commit: Commit) => void;
};

/** Removes someone from a repository, after showing what it takes away. */
export function RemovalDialog({ repoId, repoName, name, onClose, onCommitted }: Props) {
  return (
    <ReviewCommit<RemovalPreview>
      title={
        <>
          Remove <span className="font-mono">{name}</span> from <span className="font-mono">{repoName}</span>?
        </>
      }
      url={identitiesUrl(repoId)}
      body={{ action: "remove", name }}
      destructive
      explain={(preview) => <Summary {...preview.summary} />}
      onClose={onClose}
      onCommitted={(commit) => {
        onCommitted(commit);
        onClose();
      }}
    />
  );
}

const folder = (path: string) => `${path}/`; // the root shows as "/"

function Names({ items }: { items: string[] }) {
  return items.map((item, i) => (
    <span key={item}>
      {i > 0 && ", "}
      <span className="font-mono">{item}</span>
    </span>
  ));
}

/** The diff in words: what they lose, and what it leaves behind. */
function Summary({ name, service, groups, emptied, folders, services, closed }: RemovalPreview["summary"]) {
  return (
    <ul className="list-disc space-y-1 pl-5">
      <li>
        {service ? "Deletes the service account and revokes its client secrets. Its jobs can no longer clone or push." : "They can no longer clone, push or read this repository through GitFacet."}
      </li>
      {groups.length > 0 && (
        <li>
          Leaves {groups.length === 1 ? "the group" : "the groups"} <Names items={groups.map((g) => `@${g}`)} />.
        </li>
      )}
      {folders.length > 0 && (
        <li>
          Loses the access given by name on <Names items={folders.map(folder)} />.
        </li>
      )}
      {emptied.length > 0 && (
        <li className="text-amber-700 dark:text-amber-400">
          Nobody is left in <Names items={emptied.map((g) => `@${g}`)} />: folders only open to {emptied.length === 1 ? "that group" : "those groups"} close for everyone but repository admins.
        </li>
      )}
      {closed.length > 0 && (
        <li className="text-amber-700 dark:text-amber-400">
          Nobody else has access to <Names items={closed.map(folder)} />: only repository admins will. The files stay there.
        </li>
      )}
      {services.length > 0 && (
        <li className="text-amber-700 dark:text-amber-400">
          <Names items={services} /> {services.length === 1 ? "keeps" : "keep"} working without an owner: only repository admins can manage {services.length === 1 ? "it" : "them"}.
        </li>
      )}
      {!service && (
        <li className="text-muted-foreground">
          Not changed: copies {name} already cloned, their place in the workspace, and other repositories.
        </li>
      )}
    </ul>
  );
}
