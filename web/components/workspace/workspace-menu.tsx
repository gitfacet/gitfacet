"use client";

import { useEffect, useRef, useState } from "react";
import { useRouter } from "next/navigation";
import { authClient } from "@/lib/auth-client";
import { Check, ChevronsUpDown, Loader2, LogOut, Plus, Settings, ShieldCheck, Users } from "lucide-react";
import { cn } from "@/lib/utils";
import { clearAccessMemory } from "@/lib/access-memory";

/** Closes a popover on outside click or Escape. */
function usePopover() {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => ref.current && !ref.current.contains(e.target as Node) && setOpen(false);
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);
  return { open, setOpen, ref };
}

function OrgAvatar({ name, imageUrl, className }: { name: string; imageUrl?: string | null; className?: string }) {
  if (imageUrl)
    // eslint-disable-next-line @next/next/no-img-element -- remote avatar
    return <img src={imageUrl} alt="" className={cn("size-6 rounded-md object-cover", className)} />;
  return (
    <span className={cn("flex size-6 items-center justify-center rounded-md bg-primary/10 text-xs font-semibold text-primary", className)}>
      {name.slice(0, 1).toUpperCase() || "?"}
    </span>
  );
}

const panel = "absolute z-50 mt-1 w-64 overflow-hidden rounded-lg border bg-popover p-1 text-popover-foreground shadow-md";
const item = "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm outline-none hover:bg-muted focus-visible:bg-muted disabled:opacity-50";

/** The workspace: its settings and members, and the others to switch to. Only shows what the person can use. */
export function WorkspaceSwitcher({ admin, canCreate }: { admin: boolean; canCreate: boolean }) {
  const router = useRouter();
  const { data: organization, isPending: orgPending } = authClient.useActiveOrganization();
  const { data: organizations, isPending } = authClient.useListOrganizations();
  const { open, setOpen, ref } = usePopover();
  const [switching, setSwitching] = useState<string | null>(null);

  // The client loads after the page: keep the slot's size instead of flashing a wrong label.
  if (orgPending) return <span className="block h-8 w-36 animate-pulse rounded-lg bg-muted" aria-hidden />;

  function go(href: string) {
    setOpen(false);
    router.push(href);
  }

  async function choose(id: string) {
    if (id === organization?.id) return setOpen(false);
    setSwitching(id);
    await authClient.organization.setActive({ organizationId: id });
    setSwitching(null);
    setOpen(false);
    router.push("/");
    router.refresh();
  }

  return (
    <div ref={ref} className="relative">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        aria-haspopup="menu"
        aria-expanded={open}
        className="flex h-8 max-w-56 items-center gap-2 rounded-lg border px-2 text-sm outline-none hover:bg-muted focus-visible:ring-3 focus-visible:ring-ring/50"
      >
        {organization ? <OrgAvatar name={organization.name} imageUrl={organization.logo} className="size-5" /> : null}
        <span className="truncate">{organization?.name ?? "Choose a workspace"}</span>
        <ChevronsUpDown className="size-3.5 shrink-0 text-muted-foreground" />
      </button>
      {open && (
        <div role="menu" className={cn(panel, "right-0")}>
          {organization && (
            <>
              {admin && (
                <button role="menuitem" type="button" className={item} onClick={() => go("/settings")}>
                  <Settings className="size-4" /> Settings
                </button>
              )}
              <button role="menuitem" type="button" className={item} onClick={() => go("/team")}>
                <Users className="size-4" /> Members
              </button>
              <div className="my-1 h-px bg-border" />
            </>
          )}
          <p className="px-2 py-1 text-xs font-medium text-muted-foreground">Workspaces</p>
          {isPending ? (
            <p className="flex items-center gap-2 px-2 py-1.5 text-sm text-muted-foreground">
              <Loader2 className="size-3.5 animate-spin" /> Loading…
            </p>
          ) : (
            organizations?.map((o) => (
              <button key={o.id} role="menuitem" type="button" className={item} disabled={switching !== null} onClick={() => choose(o.id)}>
                <OrgAvatar name={o.name} imageUrl={o.logo} />
                <span className="min-w-0 flex-1 truncate">{o.name}</span>
                {switching === o.id ? <Loader2 className="size-3.5 animate-spin" /> : o.id === organization?.id && <Check className="size-3.5" />}
              </button>
            ))
          )}
          {canCreate && (
            <>
              <div className="my-1 h-px bg-border" />
              <button role="menuitem" type="button" className={item} onClick={() => go("/onboarding?step=workspace&new=1")}>
                <Plus className="size-4" /> New workspace
              </button>
            </>
          )}
        </div>
      )}
    </div>
  );
}

/** The signed-in person. GitFacet staff also get the platform console here, apart from workspace admin. */
export function UserMenu({ platformAdmin }: { platformAdmin: boolean }) {
  const router = useRouter();
  const { data } = authClient.useSession();
  const { open, setOpen, ref } = usePopover();
  const [busy, setBusy] = useState(false);
  const user = data?.user;
  if (!user) return <span className="size-8 rounded-full bg-muted" />;
  const name = user.name || user.email || "Account";
  return (
    <div ref={ref} className="relative">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label="Account menu"
        className="flex size-8 items-center justify-center overflow-hidden rounded-full outline-none focus-visible:ring-3 focus-visible:ring-ring/50"
      >
        {user.image ? (
          // eslint-disable-next-line @next/next/no-img-element -- remote avatar
          <img src={user.image} alt="" className="size-8 object-cover" />
        ) : (
          <span className="flex size-8 items-center justify-center bg-muted text-sm font-medium">{name.slice(0, 1).toUpperCase()}</span>
        )}
      </button>
      {open && (
        <div role="menu" className={cn(panel, "right-0")}>
          <div className="px-2 py-1.5">
            <p className="truncate text-sm font-medium">{name}</p>
            {user.name && <p className="truncate text-xs text-muted-foreground">{user.email}</p>}
          </div>
          <div className="my-1 h-px bg-border" />
          {platformAdmin && (
            <button
              role="menuitem"
              type="button"
              className={item}
              onClick={() => {
                setOpen(false);
                router.push("/admin");
              }}
            >
              <ShieldCheck className="size-4" /> GitFacet admin
            </button>
          )}
          <button
            role="menuitem"
            type="button"
            className={item}
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              clearAccessMemory();
              await authClient.signOut();
              window.location.href = "/home";
            }}
          >
            {busy ? <Loader2 className="size-4 animate-spin" /> : <LogOut className="size-4" />}
            Sign out
          </button>
        </div>
      )}
    </div>
  );
}
