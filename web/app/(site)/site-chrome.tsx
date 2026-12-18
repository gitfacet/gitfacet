import Link from "next/link";
import { MobileMenu, NavMenu } from "./product-menu";
import { PRODUCT_PAGES, SOLUTION_PAGES } from "./product-pages";

export const SITE_URL = "https://gitfacet.com";
/** The public blueprint: how GitFacet works and the hard problems a correct implementation must solve. */
export const BLUEPRINT_URL = "https://github.com/gitfacet/gitfacet-server";
/** How GitFacet Cloud answers each entry of the blueprint's hard problems. */
export const CLOUD_ANSWERS_URL = `${BLUEPRINT_URL}/blob/main/gitfacet-cloud.md`;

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
          <Link className="gf-nav-section" href="/docs">Docs</Link>
          <Link className="gf-nav-section" href="/integrations">Integrations</Link>
          <a className="gf-nav-section" href={BLUEPRINT_URL} rel="noopener">
            Blueprint
          </a>
        </nav>
        <div className="gf-header-actions">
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
            { href: "/docs", title: "Docs" },
            { href: "/integrations", title: "Integrations" },
            { href: BLUEPRINT_URL, title: "Blueprint", external: true },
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
          <Link href="/docs">Docs</Link> · <Link href="/integrations">Integrations</Link> · <a href={`${SITE_URL}/brand`}>Brand</a> ·{" "}
          <a href={BLUEPRINT_URL} rel="noopener">
            Blueprint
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
          <a className="gf-button" href={BLUEPRINT_URL} rel="noopener">
            Read the blueprint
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
