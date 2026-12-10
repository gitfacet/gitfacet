## MODIFIED Requirements

### Requirement: Aucun état durable
L'image OSS (`dist/Dockerfile`) MUST NOT utiliser de base de données, de volume persistant ni de cache extérieur. Elle SHALL n'écrire que dans le dossier temporaire, dont la perte au redémarrage n'a aucune conséquence fonctionnelle, et plusieurs instances SHALL pouvoir servir en même temps. Sans volume (Railway par défaut), ce dossier est perdu à chaque redémarrage : le premier clone suivant reconstruit le cache de josh.

L'image SaaS (`dist/Dockerfile.saas`) fait exception : elle garde le cache de josh de chaque espace de travail sur un volume monté sur `/cache/josh`, et le plan de contrôle `web` garde ses données dans Postgres. Le volume MUST rester un cache : sa perte SHALL n'avoir aucune conséquence fonctionnelle (le premier clone de chaque espace de travail le reconstruit), et aucun jeton ni secret MUST NOT y être écrit. Comme un volume ne se partage pas, le service `gateway` SHALL tourner à une seule instance.

#### Scenario: opérations réparties sur deux instances
- **GIVEN** deux instances neuves de l'image OSS derrière la même adresse
- **WHEN** bob clone sur la première puis lance `git fetch` sur la seconde
- **THEN** le fetch ne reçoit aucun commit et `origin/main` garde le même identifiant

#### Scenario: premier clone après démarrage à vide (11)
- **GIVEN** une instance qui vient de démarrer avec un dossier temporaire vide
- **WHEN** alice clone
- **THEN** le clone réussit sans autre action

#### Scenario: image SaaS après perte du volume
- **GIVEN** une instance de l'image SaaS dont le volume `/cache/josh` est neuf et appartient à root
- **WHEN** alice clone le dépôt de son organisation
- **THEN** le clone réussit sans autre action, et le volume ne contient que des caches de josh (aucun fichier de jeton)

### Requirement: Processus non privilégié
Tous les processus de l'image OSS MUST tourner sous un utilisateur non administrateur, sans capacité système supplémentaire, et l'image MUST fonctionner avec un système de fichiers en lecture seule hormis le dossier temporaire `/tmp`.

L'image SaaS démarre en root le temps de préparer son volume (les volumes Railway sont montés en root) : `entrypoint.sh` MUST seulement créer `/cache/josh` et le dossier d'état, les donner à l'utilisateur `git` (UID 2001) s'ils ne lui appartiennent pas déjà, puis abandonner ses droits avant de lancer quoi que ce soit d'autre. Une fois démarrée, aucun processus de l'image SaaS MUST NOT tourner en root ; elle MUST fonctionner avec `--cap-drop=ALL` plus les seules capacités `CHOWN`, `SETUID` et `SETGID`, et aucun binaire de l'image ne SHALL garder de bit setuid ou setgid.

#### Scenario: utilisateur du conteneur
- **WHEN** on lance l'image OSS avec `docker run --read-only --tmpfs /tmp …` (système de fichiers en lecture seule, avec un dossier `/tmp` en mémoire seul accessible en écriture) puis on liste les processus
- **THEN** aucun processus ne tourne sous l'utilisateur `root` et l'instance devient prête

#### Scenario: image SaaS après l'abandon des droits
- **GIVEN** l'image SaaS lancée avec `--cap-drop=ALL --cap-add=CHOWN --cap-add=SETUID --cap-add=SETGID --security-opt=no-new-privileges:true`
- **WHEN** l'instance est prête et on liste les processus
- **THEN** le processus n° 1 est `tini` et tous les processus, dont `gitfacet-saas`, tournent en UID 2001
