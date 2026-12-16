import { Mail } from "lucide-react";
import type { PersonRow } from "@/lib/people";
import { CopyUserId } from "./copy-user-id";

function initials(name: string): string {
  const parts = name.split(/[\s@.]+/).filter(Boolean);
  return parts.slice(0, 2).map((p) => p[0]!.toUpperCase()).join("") || "?";
}

/** Avatar, name and email of a member or an invited person; `showSub` adds their account ID (the `sub` in identities). */
export function Person({ row, me, showSub = false }: { row: PersonRow; me: string; showSub?: boolean }) {
  const { member, invitation } = row;
  const title = member?.name ?? invitation?.email ?? "";
  const detail = member && member.email !== member.name ? member.email : null;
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
      <div className="min-w-0">
        <div className="flex items-center gap-1">
          <p className="truncate text-sm font-medium">
            {title}
            {member?.userId === me && <span className="font-normal text-muted-foreground"> (you)</span>}
          </p>
          {member && <CopyUserId id={member.userId} name={member.name} />}
        </div>
        {detail && <p className="truncate text-xs text-muted-foreground">{detail}</p>}
        {showSub && member && (
          <p className="truncate font-mono text-[11px] text-muted-foreground" title="Account ID: the sub written in .org/identities.yaml">
            {member.userId}
          </p>
        )}
      </div>
    </div>
  );
}
