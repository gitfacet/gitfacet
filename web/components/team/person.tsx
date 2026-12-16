import { Mail } from "lucide-react";
import type { PersonRow } from "@/lib/people";
import { CopyButton } from "./copy-user-id";

function initials(name: string): string {
  const parts = name.split(/[\s@.]+/).filter(Boolean);
  return parts.slice(0, 2).map((p) => p[0]!.toUpperCase()).join("") || "?";
}

/** Avatar, name and email of a member or an invited person; `showSub` adds their account ID (the `sub` in identities). */
export function Person({ row, me, showSub = false }: { row: PersonRow; me: string; showSub?: boolean }) {
  const { member, invitation } = row;
  const title = member?.name ?? invitation?.email ?? "";
  const detail = member && member.email !== member.name ? member.email : null;
  // A member's account, or the one made for an invitation (lib/team.ts).
  const id = member?.userId ?? invitation?.userId;
  return (
    <div className="flex min-w-0 items-center gap-3">
      {member?.imageUrl ? (
        // eslint-disable-next-line @next/next/no-img-element -- remote avatar, external host
        <img src={member.imageUrl} alt="" className="size-8 shrink-0 rounded-full object-cover" />
      ) : (
        <span className={`flex size-8 shrink-0 items-center justify-center rounded-full text-xs font-medium ${member ? "bg-muted" : "border border-dashed text-muted-foreground"}`}>
          {member ? initials(member.name) : <Mail className="size-3.5" />}
        </span>
      )}
      <div className="min-w-0 space-y-0.5">
        <Line value={title} label={`Copy ${member ? "the name" : "the email"} of ${title}`}>
          <span className="text-sm font-medium">
            {title}
            {member?.userId === me && <span className="font-normal text-muted-foreground"> (you)</span>}
          </span>
        </Line>
        {detail && (
          <Line value={detail} label={`Copy the email of ${title}`}>
            <span className="text-xs text-muted-foreground">{detail}</span>
          </Line>
        )}
        {showSub && id && (
          <Line value={id} label={`Copy the user ID of ${title}`}>
            <span className="text-xs text-muted-foreground/80" title="Account ID: the sub written in .org/identities.yaml">
              {id}
            </span>
          </Line>
        )}
      </div>
    </div>
  );
}

/** One line of text, with a copy button that shows while the line is hovered. */
function Line({ value, label, children }: { value: string; label: string; children: React.ReactNode }) {
  return (
    <div className="group/line flex min-w-0 items-center gap-1 leading-5">
      <span className="truncate">{children}</span>
      <CopyButton value={value} label={label} onHover />
    </div>
  );
}
