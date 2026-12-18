import Link from "next/link";
import { Suspense } from "react";
import { MobileMenu, NavMenu } from "./product-menu";
import { PRODUCT_PAGES, SOLUTION_PAGES } from "./product-pages";

export const SITE_URL = "https://gitfacet.com";
export const GITHUB_REPO_URL = "https://github.com/gitfacet/gitfacet-server";
export const BLUEPRINT_URL = GITHUB_REPO_URL;
export const CLOUD_ANSWERS_URL = BLUEPRINT_URL + "/blob/main/gitfacet-cloud.md";

const STAR_CACHE_TTL_MS = 60 * 60 * 1000;
let starCache: { stars: number | null; fetchedAt: number } | null = null;
let starInflight: Promise<number | null> | null = null;

function refreshStarCount(): Promise<number | null> {
  if (!starInflight) {
    starInflight = (async () => {
      try {
        const res = await fetch("https://api.github.com/repos/gitfacet/gitfacet-server", {
          headers: { Accept: "application/vnd.github+json" },
          cache: "no-store",
          signal: AbortSignal.timeout(1500),
        });
        if (!res.ok) {
          starCache = { stars: starCache?.stars ?? null, fetchedAt: Date.now() };
          return starCache.stars;
        }
        const { stargazers_count } = (await res.json()) as { stargazers_count?: unknown };
        if (typeof stargazers_count !== "number") {
          starCache = { stars: starCache?.stars ?? null, fetchedAt: Date.now() };
          return starCache.stars;
        }
        starCache = { stars: stargazers_count, fetchedAt: Date.now() };
        return stargazers_count;
      } catch {
        starCache = { stars: starCache?.stars ?? null, fetchedAt: Date.now() };
        return starCache.stars;
      } finally {
        starInflight = null;
      }
    })();
  }
  return starInflight;
}

/** Star count for the public repository, served from an in-memory 1 h SWR cache without blocking layout renders. */
async function getStarCount(): Promise<number | null> {
  if (starCache) {
    if (Date.now() - starCache.fetchedAt >= STAR_CACHE_TTL_MS) {
      void refreshStarCount();
    }
    return starCache.stars;
  }
  return refreshStarCount();
}

function formatStars(n: number): string {
  return new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 }).format(n);
}

function GitHubStars({ stars }: { stars: number | null }) {
  return (
    <a
      className="gf-github"
      href={GITHUB_REPO_URL}
      rel="noopener"
      aria-label={stars === null ? "GitFacet on GitHub" : "GitFacet on GitHub, " + stars + " stars"}
    >
      <svg className="gf-github-mark" viewBox="0 0 16 16" aria-hidden focusable="false">
        <path
          fill="currentColor"
          d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z"
        />
      </svg>
      <span>GitHub</span>
      {stars !== null && (
        <span className="gf-github-count">
          <svg viewBox="0 0 16 16" aria-hidden focusable="false">
            <path fill="currentColor" d="m8 1.2 2.08 4.22 4.66.68-3.37 3.28.8 4.64L8 11.83l-4.17 2.19.8-4.64L1.26 6.1l4.66-.68L8 1.2Z" />
          </svg>
          {formatStars(stars)}
        </span>
      )}
    </a>
  );
}

/** The facet mark (see site/brand/README.md): the core of three circles, cut into three facets. */
function Mark({ className }: { className?: string }) {
  return (
    <svg className={className} viewBox="229 226 182 179" aria-hidden focusable="false">
      <path
        className="mark-body"
        d="M 320 232.27 A 190 190 0 0 0 235.36 378.86 A 190 190 0 0 0 404.64 378.86 A 190 190 0 0 0 320 232.27 Z"
      />
      <path className="mark-edge" d="M 320 330 L 320 232.27 M 320 330 L 235.36 378.86 M 320 330 L 404.64 378.86" />
    </svg>
  );
}

async function LiveGitHubStars() {
  return <GitHubStars stars={await getStarCount()} />;
}

export function SiteHeader() {
  return (
    <header className="gf-header">
      <div className="gf-container">
        <Link className="gf-brandmark" href="/home">
          <Mark className="gf-mark" />
          GitFacet
        </Link>
        <nav className="gf-nav" aria-label="Main">
          <Link className="gf-nav-section" href="/manifesto">Manifesto</Link>
          <NavMenu label="Product" pages={PRODUCT_PAGES} />
          <NavMenu label="Solutions" pages={SOLUTION_PAGES} />
          <Link className="gf-nav-section" href="/pricing">Pricing</Link>
          <Link className="gf-nav-section" href="/guides">Guides</Link>
          <Link className="gf-nav-section" href="/docs">Docs</Link>
        </nav>
        <div className="gf-header-actions">
          <Suspense fallback={<GitHubStars stars={starCache?.stars ?? null} />}>
            <LiveGitHubStars />
          </Suspense>
          <Link className="gf-header-button" href="/sign-in">
            Sign in
          </Link>
          <Link className="gf-header-button gf-header-button-primary" href="/request-access">
            Create a workspace
          </Link>
        </div>
        <MobileMenu
          groups={[
            { label: "Product", pages: PRODUCT_PAGES },
            { label: "Solutions", pages: SOLUTION_PAGES },
          ]}
          links={[
            { href: "/manifesto", title: "Manifesto" },
            { href: "/pricing", title: "Pricing" },
            { href: "/guides", title: "Guides" },
            { href: "/docs", title: "Docs" },
            { href: GITHUB_REPO_URL, title: "GitHub", external: true },
          ]}
        />
      </div>
    </header>
  );
}

export function SiteFooter() {
  return (
    <footer className="gf-footer">
      <div className="gf-container">
        <p>© {new Date().getFullYear()} GitFacet</p>
        <p>
          {[...PRODUCT_PAGES, ...SOLUTION_PAGES].map((p) => (
            <span key={p.href}>
              <Link href={p.href}>{p.title}</Link> ·{" "}
            </span>
          ))}
          <Link href="/manifesto">Manifesto</Link> · <Link href="/pricing">Pricing</Link> ·{" "}
          <Link href="/guides">Guides</Link> · <Link href="/docs">Docs</Link> · <a href={`${SITE_URL}/brand`}>Brand</a> ·{" "}
          <a href={GITHUB_REPO_URL} rel="noopener">
            GitHub
          </a>
        </p>
      </div>
    </footer>
  );
}

/** Closing call to action shared by every marketing page. */
export function ClosingCta({ title, text }: { title: string; text: string }) {
  return (
    <section className="gf-section">
      <div className="gf-container gf-closing" style={{ marginTop: 0, borderTop: 0, paddingTop: 0 }}>
        <div>
          <h2>{title}</h2>
          <p>{text}</p>
        </div>
        <div className="gf-actions">
          <Link className="gf-button gf-button-primary" href="/request-access">
            Create a workspace
          </Link>
          <a className="gf-button" href={GITHUB_REPO_URL} rel="noopener">
            View on GitHub
          </a>
        </div>
      </div>
    </section>
  );
}

/** Page header for inner marketing pages. */
/** `compact`: less room around the title, for pages whose content must show without scrolling. */
export function PageHero({ label, title, lead, compact }: { label: string; title: React.ReactNode; lead: React.ReactNode; compact?: boolean }) {
  return (
    <section className="gf-hero">
      <div className={`gf-container gf-page-hero${compact ? " gf-page-hero-compact" : ""}`}>
        <p className="gf-label">{label}</p>
        <h1>{title}</h1>
        <p className="gf-lead">{lead}</p>
      </div>
    </section>
  );
}
