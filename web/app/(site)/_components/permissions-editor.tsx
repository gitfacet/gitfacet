"use client";

import { useState } from "react";
import { Bot, ChevronDown, Plus } from "lucide-react";
import type { Role } from "@/lib/acl";
import { displayName, PrincipalAvatar, RoleSelect } from "@/components/access";
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from "@/components/ui/popover";
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger } from "@/components/ui/select";

/** Everyone the folder can be shared with, in the order the file lists them. */
const DIRECTORY = [
  { label: "Groups", principals: ["@all", "@hr", "@hr-directors"] },
  { label: "People", principals: ["alice", "marc"] },
  { label: "Agents", principals: ["agent-onboarding", "agent-payroll"] },
];
/** Same prefix as in lib/identities.ts, which would bring its YAML parser to this public page. */
const SERVICE_PREFIX = "agent-";
const PRINCIPALS = DIRECTORY.flatMap((d) => d.principals);

interface FolderRules {
  inherit: boolean;
  /** No entry: nothing is granted here. */
  grants: Partial<Record<string, Role>>;
}

/** Lines of the file when everyone has a role: reserved, so that the box never resizes. */
const MAX_LINES = 2 + PRINCIPALS.length;

/** Groups are quoted: YAML does not let a plain key start with "@". */
const yamlKey = (principal: string) => (principal.startsWith("@") ? `"${principal}"` : principal);

/**
 * The `.permissions` file of a folder, by line. `grants: {}` is how the format writes "no one".
 * The `version: 2` line of a real file is left out: it says nothing about access.
 */
function fileLines({ inherit, grants }: FolderRules): { id: string; text: string }[] {
  const granted = PRINCIPALS.filter((p) => grants[p]);
  return [
    ...(inherit ? [] : [{ id: "inherit", text: "inherit: false" }]),
    { id: "grants", text: granted.length === 0 ? "grants: {}" : "grants:" },
    ...granted.map((p) => ({ id: p, text: `  ${yamlKey(p)}: ${grants[p]}` })),
  ];
}

function PrincipalIcon({ principal }: { principal: string }) {
  if (principal.startsWith(SERVICE_PREFIX))
    return (
      <span className="inline-flex size-6 shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground">
        <Bot className="size-3.5" />
      </span>
    );
  return <PrincipalAvatar principal={principal} className="size-6 text-[11px] [&_svg]:size-3.5" />;
}

/** The app's sharing panel, cut down to a menu. */
function ShareMenu({
  dir,
  rules,
  onChange,
}: {
  dir: string;
  rules: FolderRules;
  onChange: (changed: string, next: FolderRules) => void;
}) {
  /** Keeps the file in view: the menu fits beside the code on a wide screen, above the box on a phone. */
  const [side, setSide] = useState<"top" | "bottom">("bottom");
  const granted = PRINCIPALS.filter((p) => rules.grants[p]);
  const missing = DIRECTORY.map((d) => ({ ...d, principals: d.principals.filter((p) => !rules.grants[p]) })).filter(
    (d) => d.principals.length > 0,
  );
  const setRole = (p: string, role: Role | null) =>
    onChange(p, { ...rules, grants: { ...rules.grants, [p]: role ?? undefined } });

  return (
    <Popover onOpenChange={(open) => open && setSide(window.innerWidth < 640 ? "top" : "bottom")}>
      <PopoverTrigger className="gf-pe-share" aria-label={`Share ${dir}/`}>
        Share
        <ChevronDown />
      </PopoverTrigger>
      <PopoverContent side={side} align="end" className="w-76 font-sans">
        <PopoverTitle className="px-2 py-1.5 text-xs text-muted-foreground">Who can access {dir}/</PopoverTitle>
        <ul className="max-h-48 overflow-y-auto">
          {granted.map((p) => (
            <li key={p} className="flex items-center gap-2 rounded-md py-1 pl-2 hover:bg-muted/40">
              <PrincipalIcon principal={p} />
              <span className="min-w-0 flex-1 truncate font-medium">{displayName(p)}</span>
              <RoleSelect role={rules.grants[p]!} onChange={(role) => setRole(p, role)} label={`Access of ${displayName(p)}`} />
            </li>
          ))}
          {granted.length === 0 && <li className="px-2 py-1.5 text-muted-foreground">No one is added on this folder.</li>}
        </ul>
        {missing.length > 0 && (
          <Select
            items={missing.flatMap((d) => d.principals.map((p) => ({ value: p, label: displayName(p) })))}
            value={null}
            onValueChange={(v) => v && setRole(String(v), "read")}
          >
            <SelectTrigger size="sm" className="w-full border-transparent text-muted-foreground shadow-none hover:bg-muted">
              <span className="flex items-center gap-2">
                <Plus className="size-3.5" /> Add people, groups or agents
              </span>
            </SelectTrigger>
            <SelectContent alignItemWithTrigger={false}>
              {missing.map(({ label, principals }) => (
                <SelectGroup key={label}>
                  <SelectLabel>{label}</SelectLabel>
                  {principals.map((p) => (
                    <SelectItem key={p} value={p}>
                      <span className="flex items-center gap-2">
                        <PrincipalIcon principal={p} />
                        {displayName(p)}
                      </span>
                    </SelectItem>
                  ))}
                </SelectGroup>
              ))}
            </SelectContent>
          </Select>
        )}
        <div className="my-1 h-px bg-border" />
        <label className="flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-muted-foreground hover:bg-muted/40">
          <input
            type="checkbox"
            className="size-4 accent-foreground"
            checked={rules.inherit}
            onChange={(e) => onChange("inherit", { ...rules, inherit: e.target.checked })}
          />
          Inherit access from parent folders
        </label>
      </PopoverContent>
    </Popover>
  );
}

const DIR = "hr";
const INITIAL: FolderRules = { inherit: true, grants: { "@all": "read", "@hr": "write", alice: "admin", "agent-onboarding": "read" } };

/** Share a folder as in the app, and see the `.permissions` file it writes. */
export function PermissionsEditor() {
  const [rules, setRules] = useState(INITIAL);
  /** Id of the line the last choice wrote: the one to highlight. */
  const [changed, setChanged] = useState<string | null>(null);
  const lines = fileLines(rules);

  return (
    <figure className="gf-terminal" aria-label={`Example .permissions file for the ${DIR} folder`}>
      <div className="gf-pe-head">
        <span>{DIR}/.permissions</span>
        <ShareMenu
          dir={DIR}
          rules={rules}
          onChange={(id, next) => {
            setChanged(id);
            setRules(next);
          }}
        />
      </div>
      <pre>
        <code>
          {lines.map(({ id, text }) => (
            // The text is part of the key: a changed line is a new element, which replays its highlight.
            <span key={`${id}=${text}`} className={id === changed ? "gf-pe-changed" : undefined}>
              {text}
              {"\n"}
            </span>
          ))}
          {"\n".repeat(MAX_LINES - lines.length)}
        </code>
      </pre>
    </figure>
  );
}
