import Link from "next/link";
import { BookOpen, GitBranch } from "lucide-react";
import { buttonVariants } from "@/components/ui/button";

/** Opens the repository in the reader, on its default branch or on another one the person can see. */
export function BrowseRepo({ href, defaultBranch, branches }: { href: string; defaultBranch: string; branches: { name: string }[] }) {
  const others = branches.filter((b) => b.name !== defaultBranch);
  return (
    <div className="space-y-3">
      <Link href={href} className={buttonVariants()}>
        <BookOpen />
        Open the repository
      </Link>
      {others.length > 0 && (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted-foreground">
          <span>Other branches:</span>
          {others.map((b) => (
            <Link key={b.name} href={`${href}?branch=${encodeURIComponent(b.name)}`} className="inline-flex items-center gap-1 hover:text-foreground hover:underline">
              <GitBranch className="size-3.5" />
              {b.name}
            </Link>
          ))}
        </div>
      )}
    </div>
  );
}
