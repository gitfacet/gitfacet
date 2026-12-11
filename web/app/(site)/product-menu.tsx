"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { useEffect, useRef } from "react";
import type { NavPage } from "./product-pages";

/** How long the pointer may leave the menu before it closes, so it can cross the gap to the panel. */
const HOVER_CLOSE_DELAY_MS = 150;

/**
 * Header dropdown ("Product", "Solutions"). A <details> element, so it also opens without JavaScript.
 * With a mouse it opens on hover, like most marketing sites; touch and keyboard toggle it on click.
 */
export function NavMenu({ label, pages }: { label: string; pages: readonly NavPage[] }) {
  const ref = useRef<HTMLDetailsElement>(null);
  const pathname = usePathname();
  const closeTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  function onPointerEnter(e: React.PointerEvent) {
    if (e.pointerType !== "mouse") return;
    clearTimeout(closeTimer.current);
    ref.current?.setAttribute("open", "");
  }
  function onPointerLeave(e: React.PointerEvent) {
    if (e.pointerType !== "mouse") return;
    closeTimer.current = setTimeout(() => ref.current?.removeAttribute("open"), HOVER_CLOSE_DELAY_MS);
  }
  // A mouse click on the toggle keeps the hover-opened menu open instead of closing it.
  // Keyboard activation (no pointer) and touch still toggle it.
  const lastPointer = useRef<string | null>(null);
  function onSummaryPointerDown(e: React.PointerEvent) {
    lastPointer.current = e.pointerType;
  }
  function onSummaryClick(e: React.MouseEvent) {
    const fromMouse = lastPointer.current === "mouse";
    lastPointer.current = null;
    if (fromMouse) {
      e.preventDefault();
      ref.current?.setAttribute("open", "");
    }
  }

  useEffect(() => () => clearTimeout(closeTimer.current), []);

  // Close after navigating to another page.
  useEffect(() => {
    ref.current?.removeAttribute("open");
  }, [pathname]);

  // Close on a click outside the menu, or on Escape (focus goes back to the toggle).
  useEffect(() => {
    function onPointerDown(e: PointerEvent) {
      const el = ref.current;
      if (el?.open && !el.contains(e.target as Node)) el.removeAttribute("open");
    }
    function onKeyDown(e: KeyboardEvent) {
      const el = ref.current;
      if (e.key === "Escape" && el?.open) {
        el.removeAttribute("open");
        el.querySelector("summary")?.focus();
      }
    }
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, []);

  const active = pages.some((p) => p.href === pathname);

  return (
    <details
      className="gf-menu"
      ref={ref}
      data-active={active || undefined}
      onPointerEnter={onPointerEnter}
      onPointerLeave={onPointerLeave}
    >
      <summary onPointerDown={onSummaryPointerDown} onClick={onSummaryClick}>
        {label}
        <svg viewBox="0 0 10 6" aria-hidden focusable="false">
          <path d="M1 1l4 4 4-4" fill="none" stroke="currentColor" strokeWidth="1.5" />
        </svg>
      </summary>
      <ul className="gf-menu-panel">
        {pages.map((p) => (
          <li key={p.href}>
            <Link href={p.href} aria-current={pathname === p.href ? "page" : undefined}>
              <strong>{p.title}</strong>
              <span>{p.text}</span>
            </Link>
          </li>
        ))}
      </ul>
    </details>
  );
}
