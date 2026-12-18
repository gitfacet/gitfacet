"use client";

import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

const tracks = [
  { id: "agent", label: "I already have a coding agent" },
  { id: "starter", label: "I don't have a coding agent yet" },
] as const;
type Track = (typeof tracks)[number]["id"];

export function TutorialTabs(panels: Record<Track, ReactNode>) {
  const [active, setActive] = useState<Track>("agent");
  const buttons = useRef<Partial<Record<Track, HTMLButtonElement>>>({});

  useEffect(() => {
    function readTrack() {
      const track = new URLSearchParams(window.location.search).get("track");
      setActive(track === "starter" ? "starter" : "agent");
    }
    readTrack();
    window.addEventListener("popstate", readTrack);
    return () => window.removeEventListener("popstate", readTrack);
  }, []);

  function select(track: Track) {
    setActive(track);
    const url = new URL(window.location.href);
    url.searchParams.set("track", track);
    window.history.replaceState(null, "", url);
    buttons.current[track]?.focus();
  }

  function navigate(event: KeyboardEvent<HTMLButtonElement>) {
    switch (event.key) {
      case "Home": select("agent"); break;
      case "End": select("starter"); break;
      case "ArrowLeft":
      case "ArrowRight": select(active === "agent" ? "starter" : "agent"); break;
      default: return;
    }
    event.preventDefault();
  }

  return (
    <>
      <div role="tablist" aria-label="Choose your setup path" className="guide-tabs">
        {tracks.map(({ id, label }) => (
          <button
            key={id}
            ref={(button) => { if (button) buttons.current[id] = button; }}
            type="button"
            id={`tab-${id}`}
            role="tab"
            aria-selected={active === id}
            aria-controls={`panel-${id}`}
            tabIndex={active === id ? 0 : -1}
            onClick={() => select(id)}
            onKeyDown={navigate}
          >
            {label}
          </button>
        ))}
      </div>
      {tracks.map(({ id }) => (
        <div key={id} role="tabpanel" id={`panel-${id}`} aria-labelledby={`tab-${id}`} hidden={active !== id} tabIndex={0}>
          {panels[id]}
        </div>
      ))}
    </>
  );
}
