import { Mail } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import type { Team } from "@/lib/team";
import { CopyInviteLink } from "./copy-user-id";
import { RevokeInvitation } from "./revoke-invitation";

const roleLabel = (role: string) => (role === "org:admin" ? "Admin" : "Member");

function initials(name: string): string {
  return (
    name
      .split(/[\s@.]+/)
      .filter(Boolean)
      .slice(0, 2)
      .map((p) => p[0]!.toUpperCase())
      .join("") || "?"
  );
}

/** Members, then pending invitations. Admins can copy an invitation's link or revoke it. */
export function TeamList({ team, admin, me }: { team: Team; admin: boolean; me: string }) {
  return (
    <ul className="divide-y rounded-lg border">
      {team.members.map((m) => (
        <li key={m.userId} className="flex items-center gap-3 px-3 py-2.5">
          {m.imageUrl ? (
            // eslint-disable-next-line @next/next/no-img-element -- remote avatar, external host
            <img src={m.imageUrl} alt="" className="size-8 rounded-full object-cover" />
          ) : (
            <span className="flex size-8 items-center justify-center rounded-full bg-muted text-xs font-medium">{initials(m.name)}</span>
          )}
          <div className="min-w-0 flex-1">
            <p className="truncate text-sm font-medium">
              {m.name}
              {m.userId === me && <span className="font-normal text-muted-foreground"> (you)</span>}
            </p>
            {m.email && m.email !== m.name && <p className="truncate text-xs text-muted-foreground">{m.email}</p>}
          </div>
          <Badge variant={m.role === "org:admin" ? "secondary" : "outline"}>{roleLabel(m.role)}</Badge>
        </li>
      ))}
      {team.invitations.map((i) => (
        <li key={i.id} className="flex items-center gap-3 px-3 py-2.5">
          <span className="flex size-8 items-center justify-center rounded-full border border-dashed text-muted-foreground">
            <Mail className="size-3.5" />
          </span>
          <div className="min-w-0 flex-1">
            <p className="truncate text-sm">{i.email}</p>
            <p className="text-xs text-muted-foreground">Invitation pending · {roleLabel(i.role)}</p>
          </div>
          {admin && (
            <>
              <CopyInviteLink id={i.id} email={i.email} />
              <RevokeInvitation id={i.id} email={i.email} />
            </>
          )}
        </li>
      ))}
    </ul>
  );
}
