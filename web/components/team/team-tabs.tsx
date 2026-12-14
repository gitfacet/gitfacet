"use client";

import { useState } from "react";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { TEAM_TABS, type TeamTab } from "@/lib/team";

/**
 * The sections of the team settings. The open one is in the URL (`?tab=`), so a reload or a link keeps
 * it. All stay mounted: switching never drops a half-filled form or a client secret shown only once.
 */
export function TeamTabs({ initial, ...sections }: { initial: TeamTab } & Record<TeamTab, React.ReactNode>) {
  const [tab, setTab] = useState<TeamTab>(initial);
  return (
    <Tabs
      value={tab}
      onValueChange={(next: TeamTab) => {
        setTab(next);
        window.history.replaceState(null, "", `?tab=${next}`);
      }}
    >
      <TabsList aria-label="Team" className="max-w-full overflow-x-auto">
        {TEAM_TABS.map((t) => (
          <TabsTrigger key={t.id} value={t.id}>
            {t.label}
          </TabsTrigger>
        ))}
      </TabsList>
      {TEAM_TABS.map((t) => (
        <TabsContent key={t.id} value={t.id} keepMounted className={t.id === tab ? "space-y-6" : "hidden"}>
          {sections[t.id]}
        </TabsContent>
      ))}
    </Tabs>
  );
}
