import { loadRepo, REPO, REPO_URL } from "../lib/github.ts";
import Explorer from "./explorer.tsx";
import { auth } from "@clerk/nextjs/server";
import { OrganizationList } from "@clerk/nextjs";

export default async function Home({ searchParams }: { searchParams: Promise<{ path?: string; as?: string }> }) {
  const params = await searchParams;
  // Multi-tenant : un workspace = une organisation Clerk. Sans organisation active, on la fait choisir.
  const { orgId } = await auth.protect();
  if (!orgId) {
    return (
      <main className="flex min-h-[70vh] items-center justify-center p-8">
        <OrganizationList hidePersonal afterSelectOrganizationUrl="/" afterCreateOrganizationUrl="/" />
      </main>
    );
  }
  let data: Awaited<ReturnType<typeof loadRepo>>;
  try {
    data = await loadRepo();
  } catch (e) {
    return (
      <main className="mx-auto mt-[15vh] max-w-xl space-y-2 p-8">
        <h1 className="text-xl font-semibold">
          Impossible de lire {REPO.owner}/{REPO.name}
        </h1>
        <p className="text-muted-foreground">{(e as Error).message}</p>
      </main>
    );
  }
  return (
    <Explorer
      model={data.model}
      sha={data.sha}
      repo={{ owner: REPO.owner, name: REPO.name, url: REPO_URL }}
      initialPath={params.path ?? ""}
      initialAs={params.as ?? ""}
    />
  );
}
