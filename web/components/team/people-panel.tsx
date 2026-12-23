import Link from "next/link";
import { Badge } from "@/components/ui/badge";
import type { PersonRow } from "@/lib/people";
import { CopyInviteLink } from "./copy-user-id";
import { MemberRole } from "./member-role";
import { Person } from "./person";
import { RoleHint } from "./role-hint";
import { RevokeInvitation } from "./revoke-invitation";

/** Members and pending invitations of the workspace. `repos`: those whose people the reader can see, linked to the page that manages them. */
export function PeoplePanel({ rows, me, workspaceAdmin, repos }: { rows: PersonRow[]; me: string; workspaceAdmin: boolean; repos: { id: string; name: string; href: string }[] }) {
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
            <th scope="col" className="px-3 py-2 font-medium">
              Repositories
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
                <Workspace row={row} admin={workspaceAdmin} me={me} />
              </td>
              <td className="px-3 py-2.5 text-xs">
                <ul className="space-y-1">
                  {repos.filter((r) => row.identities[r.id]).map((r) => (
                    <li key={r.id}>
                      <Link href={r.href} className="font-mono underline-offset-4 hover:underline">
                        {r.name}
                      </Link>{" "}
                      <span className="text-muted-foreground">as {row.identities[r.id].name}</span>
                    </li>
                  ))}
                </ul>
                {!repos.some((r) => row.identities[r.id]) && <span className="text-muted-foreground">–</span>}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Workspace({ row, admin, me }: { row: PersonRow; admin: boolean; me: string }) {
  const role = row.member?.role ?? row.invitation?.role;
  // The server refuses the same cases: your own role, and the owner's.
  const editable = admin && row.member && row.member.userId !== me && !row.member.owner;
  return (
    <div className="flex items-center gap-2">
      {row.member && editable ? (
        <MemberRole userId={row.member.userId} name={row.member.name} role={row.member.role} />
      ) : row.member ? (
        <RoleHint role={role} owner={row.member.owner} focusable>
          <Badge variant={role === "org:admin" ? "secondary" : "outline"}>
            {row.member.owner ? "Workspace owner" : role === "org:admin" ? "Workspace admin" : "Workspace member"}
          </Badge>
        </RoleHint>
      ) : (
        row.invitation && (
          <>
            <span className="text-muted-foreground" title={role === "org:admin" ? "Invited as workspace admin" : "Invited as workspace member"}>
              Invited
            </span>
            {admin && (
              <>
                <CopyInviteLink id={row.invitation.id} email={row.invitation.email} />
                <RevokeInvitation id={row.invitation.id} email={row.invitation.email} />
              </>
            )}
          </>
        )
      )}
    </div>
  );
}
