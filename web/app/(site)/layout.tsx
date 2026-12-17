import { Geist, Geist_Mono, Schibsted_Grotesk } from "next/font/google";
import { SiteFooter, SiteHeader } from "./site-chrome";
import "./brand-tokens.css";
import "./home.css";

// Brand typefaces, self-hosted by next/font: Schibsted Grotesk for headings, Geist and Geist Mono for
// text and code, the same as the app.
const display = Schibsted_Grotesk({ subsets: ["latin"], variable: "--font-display-site" });
const sans = Geist({ subsets: ["latin"], variable: "--font-geist-site" });
const mono = Geist_Mono({ subsets: ["latin"], variable: "--font-geist-mono-site" });

/** Public marketing pages (/home, /product/*, /manifesto, /pricing): shared brand, header and footer. */
export default function HomeLayout({ children }: { children: React.ReactNode }) {
  return (
    <div className={`gf-brand gf-fonts ${display.variable} ${sans.variable} ${mono.variable}`}>
      <SiteHeader />
      <main>{children}</main>
      <SiteFooter />
    </div>
  );
}
