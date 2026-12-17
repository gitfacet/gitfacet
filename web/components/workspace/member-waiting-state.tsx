export function MemberWaitingState({ workspaceName }: { workspaceName: string }) {
  return (
    <main className="mx-auto mt-[15vh] max-w-xl space-y-2 p-8">
      <h1 className="text-xl font-semibold">Workspace setup in progress</h1>
      <p className="text-muted-foreground">
        {workspaceName}&apos;s repository is still being set up. Check back in a moment — your workspace admin is finishing setup.
      </p>
    </main>
  );
}
