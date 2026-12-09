# Tests

| Banc | Ce qu'il vérifie |
|---|---|
| [`phase0/`](phase0/README.md) | Les hypothèses josh dont dépend git-acl, sur un vrai `josh-proxy` : vues filtrées, push, coupure dans le temps, révocation, fuites possibles. |
| [`idp/`](idp/README.md) | La vérification des jetons d'identité (connexion Google) que la passerelle doit appliquer, face à un faux fournisseur d'identité. |
| [`e2e/`](e2e/README.md) | La passerelle Rust de `server/`, construite telle quelle, devant `josh-proxy` durci et un serveur Git amont : vues par identité, refus, délai d'application des droits, push, coût ; écarts avec la spécification du MVP consignés à part. |
| [`demo-harness/`](demo-harness/README.md) | Harnais interactif et E2E autour de `etdej/git-acl-demo` dans Docker (`up`/`reset`/`inspect`/`test`/`self-test`/`down`), branché sur la passerelle Rust `server/` (`--gateway`) ou tout binaire proxy (`--proxy-cmd`/`--proxy-url`), avec double évaluation réponse client + état final du dépôt amont (visibilité, écriture, concurrence). |

```bash
tests/run.sh
```

Lance les trois bancs l'un après l'autre (environ cinq minutes, plus une minute la première
fois pour compiler la passerelle) et rend un code de sortie non nul si l'un échoue.
Prérequis : `bash`, `git`, `docker` (avec `docker compose`), `node` 22 ou plus, `npm`, `curl`
et `perl`. Tout ce que les bancs démarrent est détruit à la fin.

Détails, options et lancement d'un seul scénario : voir les README de chaque banc.
