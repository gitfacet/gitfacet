import { Badge } from "@/components/ui/badge";
import type { PersonRow } from "@/lib/people";
import { Person } from "./person";
import { RevokeInvitation } from "./revoke-invitation";

/** Members and pending invitations of the workspace. Who they are in repositories is in IdentitiesPanel. */
export function PeoplePanel({ rows, me, workspaceAdmin }: { rows: PersonRow[]; me: string; workspaceAdmin: boolean }) {
  return (
    <div className="overflow-x-auto rounded-lg border">
      <table className="w-full text-left text-sm">
        <thead>
          <tr className="border-b text-xs text-muted-foreground">
            <th scope="col" className="px-3 py-2 font-medium">
              Person
            </th>
            <th scope="col" className="px-3 py-2 font-medium">
              Workspace
            </th>
          </tr>
        </thead>
        <tbody className="divide-y">
          {rows.map((row) => (
            <tr key={row.key}>
              <th scope="row" className="px-3 py-2.5 font-normal">
                <Person row={row} me={me} />
              </th>
              <td className="px-3 py-2.5">
                <Workspace row={row} admin={workspaceAdmin} />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Workspace({ row, admin }: { row: PersonRow; admin: boolean }) {
  const role = row.member?.role ?? row.invitation?.role;
  return (
    <div className="flex items-center gap-2">
      {row.member ? (
        <Badge variant={role === "org:admin" ? "secondary" : "outline"}>{role === "org:admin" ? "Workspace admin" : "Member"}</Badge>
      ) : (
        row.invitation && (
          <>
            <span className="text-muted-foreground" title={role === "org:admin" ? "Invited as workspace admin" : "Invited as member"}>
              Invited
            </span>
            {admin && <RevokeInvitation id={row.invitation.id} email={row.invitation.email} />}
          </>
        )
      )}
    </div>
  );
}
