import Link from "next/link";
import { Check } from "lucide-react";
import type { Step } from "@/lib/onboarding";
import { cn } from "@/lib/utils";

/** Step indicator: reachable steps are links, the others are greyed out. */
export function Stepper({ steps }: { steps: Step[] }) {
  return (
    <nav aria-label="Onboarding steps">
      <ol className="flex items-center gap-1 sm:gap-2">
        {steps.map((s, i) => {
          const bubble = (
            <span
              className={cn(
                "flex size-7 shrink-0 items-center justify-center rounded-full border text-xs font-medium transition-colors",
                s.status === "current" && "border-primary bg-primary text-primary-foreground",
                s.status === "done" && "border-primary/40 bg-primary/10 text-primary",
                s.status === "upcoming" && "bg-background text-muted-foreground",
              )}
            >
              {s.status === "done" ? <Check className="size-3.5" /> : i + 1}
            </span>
          );
          const label = (
            <span
              className={cn(
                "hidden whitespace-nowrap text-sm md:inline",
                s.status === "current" ? "font-medium text-foreground" : "text-muted-foreground",
              )}
            >
              {s.label}
            </span>
          );
          return (
            <li key={s.id} className={cn("flex items-center gap-2", i < steps.length - 1 && "flex-1")} aria-current={s.status === "current" ? "step" : undefined}>
              {s.reachable && s.status !== "current" ? (
                <Link href={`/onboarding?step=${s.id}`} className="flex shrink-0 items-center gap-2 rounded-md outline-none hover:opacity-80 focus-visible:ring-3 focus-visible:ring-ring/50">
                  {bubble}
                  {label}
                </Link>
              ) : (
                <span className={cn("flex shrink-0 items-center gap-2", !s.reachable && "opacity-60")}>
                  {bubble}
                  {label}
                </span>
              )}
              {i < steps.length - 1 && <span aria-hidden className={cn("h-px min-w-3 flex-1 bg-border", s.status === "done" && "bg-primary/40")} />}
            </li>
          );
        })}
      </ol>
    </nav>
  );
}
