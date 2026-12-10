import { Archivo, JetBrains_Mono } from "next/font/google";
import "./brand-tokens.css";
import "./home.css";

// Brand typefaces (see site/brand/README.md), self-hosted by next/font. Archivo keeps its width axis.
const archivo = Archivo({ subsets: ["latin"], axes: ["wdth"], variable: "--font-archivo" });
const mono = JetBrains_Mono({ subsets: ["latin"], variable: "--font-jetbrains" });

export default function HomeLayout({ children }: { children: React.ReactNode }) {
  return <div className={`gf-brand gf-fonts ${archivo.variable} ${mono.variable}`}>{children}</div>;
}
