<p align="center"><img src="site/screenshots/workflows.png" alt="Page Automatisation de Kronn montrant un workflow de revue de pull request multi-étapes avec des steps déterministes, agent, gate et notification." /></p>

<p align="center">
  <a href="https://docroms.github.io/Kronn/"><img src="https://img.shields.io/badge/%F0%9F%8C%90%20Site%20web-8b5cf6?style=flat" alt="Site web" /></a>
  &nbsp;
  <a href="README.md"><img src="https://img.shields.io/badge/Read%20in%20English-lightgrey?style=flat" alt="Read in English" /></a>
</p>

<p align="center">
  <a href="https://github.com/DocRoms/Kronn/releases/latest"><img src="https://img.shields.io/github/v/release/DocRoms/Kronn?label=release&color=blue" alt="Dernière release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-green" alt="Licence : AGPL-3.0" /></a>
  <a href="https://github.com/DocRoms/Kronn/actions"><img src="https://img.shields.io/github/actions/workflow/status/DocRoms/Kronn/desktop-build.yml?label=build" alt="État du build" /></a>
</p>

<p align="center">
  <a href="https://github.com/DocRoms/Kronn/stargazers"><img src="https://img.shields.io/github/stars/DocRoms/Kronn?style=social" alt="Étoiles GitHub" /></a>
  <a href="https://github.com/DocRoms/Kronn/commits/main"><img src="https://img.shields.io/github/last-commit/DocRoms/Kronn?label=dernier%20commit" alt="Dernier commit" /></a>
  <a href="CONTRIBUTING.md"><img src="https://img.shields.io/badge/contributions-bienvenues-brightgreen" alt="Contributions bienvenues" /></a>
  <a href="https://github.com/DocRoms/Kronn/issues?q=is%3Aopen+label%3A%22good+first+issue%22"><img src="https://img.shields.io/github/issues/DocRoms/Kronn/good%20first%20issue?label=premi%C3%A8res%20issues&color=7057ff" alt="Premières issues ouvertes (good first issue)" /></a>
</p>

**Kronn réunit tes agents IA, tes scripts et tes API sur ton ordinateur ou ton serveur.** Automatise les tâches répétitives avec des règles déterministes. Tu choisis quand faire intervenir un modèle.

Par exemple, demande à un agent de préparer un workflow qui récupère un ticket par étiquette, le confie à un agent de développement, lance les tests et fait relire le code par un autre agent. En cas d’échec, prévois jusqu’à trois corrections avant de reprendre la main. Suis chaque ticket dans un tableau de bord que ton équipe peut réutiliser.

- **Passe le relais sans réexpliquer le projet.** La discussion conserve les fichiers, les décisions et le plan de travail. Donne à chaque agent accès aux projets et aux outils dont il a besoin.
- **Réserve l’IA aux étapes qui le justifient.** Une commande lance les tests. Une règle vérifie le code de sortie. Un agent peut analyser un échec. [Choisir les étapes](docs/guides/the-kronn-way.md).
- **Mesure l’effet d’un changement.** Compare plusieurs versions d’un prompt, d’un skill ou d’un modèle sur les mêmes entrées au fil des exécutions. Examine les réponses, la durée et les tokens déclarés avec les [shadow runs](docs/guides/shadow-runs.md).

> **Statut : 0.15.5 (version actuelle).** Fonctionnel mais pré-1.0. Les versions mineures peuvent introduire des breaking changes ; les patch versions sont safe.
> **Licence : AGPL-3.0.** Utiliser Kronn localement pour développer *ton propre* produit ne déclenche pas le copyleft ; il ne s'applique que si tu redistribues une version modifiée à d'autres. Voir [Notes sur la licence](#notes-sur-la-licence-agpl-30).

**[Politique de publication](docs/releases/README.md#choosing-a-version)** — À partir de la 0.16.0, chaque version mineure regroupe les tickets qui répondent à un même besoin utilisateur. Les patchs sont réservés aux correctifs, à la stabilisation et aux petits ajustements d’ergonomie.

## Nouveautés de la 0.15.5

- **Reprends un run là où il s’est arrêté.** « Reprendre » relance l’étape en échec dans le même run et garde les résultats précédents. Si une action hors de Kronn risque d’être répétée, seule une personne peut l’autoriser. La cloche montre ce qui s’est arrêté, pourquoi, et ce que tu peux faire.
- **Laisse un workflow écrire du code sans ouvrir tout ton ordinateur.** En dessous de l’Accès complet, une étape Claude Code ou Codex peut modifier la copie de travail de son run, dans un bac à sable qui garde fermés ton dépôt principal et tes autres projets. [Ce qu’elle peut encore atteindre](docs/architecture/agent-vault-protection.md#what-an-agent-signs-in-with-kt-2528)
- **Sache ce qui sort de Kronn.** Un export montre chaque valeur masquée et demande confirmation avant d’en inclure une en clair. Quand un agent modifie un workflow, compare les versions avant de le réactiver.
- **Travaille plus facilement avec plusieurs agents.** Fais relire un même changement par plusieurs modèles, cède une tâche avec sa copie de travail et vois pourquoi un build attend.

**Avant la mise à jour.** En dessous de l’Accès complet, Claude Code ne suit plus le mode de permission par défaut de tes propres réglages. Une étape qui lançait des commandes grâce à ce mode a besoin de « Peut modifier les fichiers » avec un run isolé, ou de l’Accès complet. [Toutes les précautions avant la mise à jour](docs/releases/0.15.5-notes.md#before-upgrading)

[Journal complet des modifications](CHANGELOG.md#0155---2026-12-30)

## Ton premier prompt

Dans Kronn, ouvre une discussion sur un de tes projets et colle le prompt qui te correspond.

**Première fois avec Kronn**

> Fais-moi la visite de Kronn, puis lis ce projet. Pose-moi jusqu’à trois questions sur les tâches que je répète. À partir de mes réponses, propose un premier petit workflow : quelles étapes se passent de modèle, où un agent est utile, et comment je vérifie le résultat. Ne crée et ne modifie rien avant mon accord.

**Mise à jour vers la 0.15.5**

> Je viens de mettre Kronn à jour vers la 0.15.5. Lis https://github.com/DocRoms/Kronn/blob/0.15.5/docs/releases/0.15.5-notes.md, ou demande-moi de le coller si tu ne peux pas l’ouvrir. Lis ensuite mes workflows. Dis-moi lesquels sont concernés par la section « Before upgrading » et pourquoi. Liste ceux dont le dernier run a échoué ou s’est arrêté, et ce qu’une reprise garderait. Termine par la nouveauté qui m’aiderait le plus. Ne reprends et ne modifie rien.

## Un workflow, n'importe quel moteur

Choisis le moteur de chaque étape parmi tes agents CLI comme Claude Code ou Codex, tes modèles locaux avec Ollama et tes fournisseurs HTTP comme LiteLLM ou OpenRouter.
Pour créer un premier visuel, un agent lit la charte du dépôt et rédige un prompt. Un second en vérifie la cohérence. Kronn transmet le prompt et les références au modèle d’image configuré. Un modèle vidéo peut ensuite animer le résultat.
Pour tout exécuter en local, utilise Ollama pour le texte et configure les modèles d’image et de vidéo dans [ComfyUI](docs/architecture/media-generation.md#local-comfyui-kt-1381). Un agent connecté peut demander à Kronn de générer une texture via `local:comfyui`, la retrouver dans la discussion et l’intégrer au projet.
Dans un workflow hybride, vérifie les fichiers reçus par chaque étape. Un service vidéo distant reçoit l’image que tu lui envoies, même si tu l’as générée en local.

<p align="center"><img src="docs/screenshots/engines-workflow.fr.svg" alt="Un workflow, trois couloirs pour les mêmes quatre étapes. Cloud : Claude Code écrit le prompt, Codex le relit, LiteLLM ou OpenRouter génère l'image à partir du prompt et d'images de référence, OpenRouter fait la vidéo. 100 % local : Ollama avec Qwen, un second modèle Ollama, ComfyUI pour l'image et la vidéo. Hybride : Claude Code, Ollama, ComfyUI, puis OpenRouter pour la vidéo" /></p>

<sub>* La vidéo locale demande une machine très puissante ; c'est quasi impossible même sur un bon Mac.</sub>

Importe un couloir : [cloud](docs/examples/design-system-first-visual.cloud.json), [100 % local](docs/examples/design-system-first-visual.local.json) ou [hybride](docs/examples/design-system-first-visual.hybrid.json), puis vois [ce qu'il faut configurer](docs/examples/README.md#design-system-first-visual).

## Sommaire

- [Nouveautés de la 0.15.5](#nouveautés-de-la-0155)
- [Ton premier prompt](#ton-premier-prompt)
- [Un workflow, n'importe quel moteur](#un-workflow-nimporte-quel-moteur)
- [Capacités clés](#capacités-clés)
- [L'approche Kronn](#lapproche-kronn--de-lingénierie-pas-de-lincantation)
- [Démarrage rapide](#démarrage-rapide)
- [Modèle de sécurité](#modèle-de-sécurité)
- [Concepts](#concepts)
- [Quand Kronn est utile, et quand il ne l'est pas](#quand-kronn-est-utile-et-quand-il-ne-lest-pas)
- [Licence et liens](#licence-et-liens)

---

## Capacités clés

### Tous les agents au même endroit

Choisis un agent CLI pris en charge, un modèle Ollama ou un service HTTP compatible. Les agents CLI peuvent utiliser le [MCP kronn-internal](docs/operations/mcp-servers/kronn-internal.md#choose-a-tool-by-goal). Les agents HTTP disposent d’outils natifs distincts. Les outils accessibles dépendent de la session, du projet et des autorisations.
Les **modèles de décision** d'Ollama répondent à des questions typées avec une probabilité. Voir [les modèles locaux Ollama](docs/operations/ollama-local-models.md#decision-models-kt-1366) et [le transport HTTP](docs/operations/http-transport.md).

<p align="center"><img src="site/screenshots/kronn-agents-cli.png" alt="Config › Agents : les agents CLI (Claude Code, Codex, OpenCode, Vibe, Gemini CLI, Kiro, GitHub Copilot) avec leurs versions et leurs niveaux Éco / Standard / Avancé, et la section Ollama locale" /></p>

### Rooms et orchestration

Une **room** est une discussion que plusieurs agents rejoignent, sur plusieurs projets si tu le permets.
L'orchestrateur découpe le travail en couloirs de workers, chacun dans son propre worktree git, relit chaque livraison au regard de sa Definition of Done, puis intègre le résultat dans une seule PR. Voir [l'orchestration de tâches](docs/guides/task-orchestration.md).

**Tes machines, une seule discussion :** appaire le Kronn de ton Mac, de ton PC Windows (natif ou WSL) et de ta machine Linux, ou celui d'un collègue, et partage une discussion ; chaque côté répond avec ses propres agents, sur son propre OS. Désactivé par défaut. Voir [contacts et discussions partagées](docs/guides/contacts-and-shared-discussions.md) (en anglais).

<p align="center"><img src="docs/screenshots/orchestration-flow.fr.svg" alt="Orchestration de tâches de gauche à droite : une room, son principal, des couloirs de workers chacun dans un worktree git, une revue au regard de la Definition of Done qui peut renvoyer le travail au même worker, l'intégration par Kronn, et une seule pull request que tu fusionnes" /></p>

### Workflows

Construis ton workflow ou demande à un agent de le préparer. Parmi les [16 types d’étapes](backend/src/api/workflow_step_schema.json), `ApiCall` interroge une API, `Exec` lance une commande, `Decide` consulte un modèle de décision, `Agent` confie le travail à un agent et `Gate` attend ton accord. Lance le workflow à la main, à heure fixe, depuis un ticket ou dès qu’une source surveillée change.
Tu peux figer la version d’un skill ou d’un Quick Prompt sur une étape. Si le fournisseur épuise son quota, un agent de repli compatible peut prendre le relais selon ta configuration. Pour un test en échec, définis une règle de correction ou de reprise. [Moteur de workflow](docs/architecture/overview.md#workflow-engine)

<p align="center"><img src="docs/screenshots/kronn-workflow-wizard.png" alt="Éditeur de workflow sur l'onglet Steps : un step Agent typé avec son sélecteur de modèle par step et un lien vers un Quick Prompt réutilisable" /></p>

### Planification et mémoire

Un seul backlog de **Planification** classe les tâches par bande de priorité et relie chacune, avec ses blocages et sa **Definition of Done**, à plusieurs projets et discussions.
Un agent qui arrive en cours de route peut lire les derniers changements, vérifier les dépendances et retrouver la prochaine tâche prête. Tu peux confier son exécution à un worker. [Plans de discussion](docs/design/planning-and-discussion-plans.md)

<p align="center"><img src="site/screenshots/kronn-planification.png" alt="Page Planification : tâches classées par bande de priorité, avec leurs projets, leurs discussions et leur Definition of Done" /></p>

### Docs IA du dépôt

Commence par un audit du projet. Vérifie les constats et explique les choix volontaires. Les agents peuvent ensuite consulter la documentation produite dans `docs/`. La revalidation cible les changements.
L'audit complet est chaîné : 9 étapes de docs, puis chaque passe ciblée (sécurité, performance, accessibilité, qualité du code…), 16 étapes en un seul lancement.
La garde anti-hallucination signale les fichiers et lignes inventés. Voir [le guide d'audit](docs/guides/ai-audit.md) et [la garde anti-hallucination](docs/conventions/anti-hallucination-guard.md).

<p align="center"><img src="site/screenshots/KronnDocumentationView.jpg" alt="Vue Documentation d'un projet : les docs IA générées par l'audit, section par section" /></p>

### Artifacts et médias

Un **Artifact** est une interface HTML versionnée. Un workflow peut y actualiser les tickets et un autre les résultats des tests. Chaque ligne peut proposer un bouton pour lancer une action enregistrée. [Partage le tableau de bord et ses dépendances](docs/architecture/live-pages.md#portable-json-bundles) pour que tes collègues puissent configurer leurs propres connexions.
Une image ou un clip peut partir de plusieurs images sources, ComfyUI compris (FLUX.2 Klein 4B en prend jusqu'à quatre), et une étape de workflow sur un agent local ou HTTP (Ollama, LiteLLM…) génère elle-même ses médias. Les clips générés s'enchaînent en un seul film dans la discussion. Voir [les Artifacts](docs/architecture/live-pages.md) et [la génération de médias](docs/architecture/media-generation.md).

<p align="center"><img src="site/screenshots/kronn-media-room.png" alt="Une discussion où un agent a généré un court clip vidéo d'un tableau de bord d'erreurs, avec son coût et l'image source" /></p>

## L'approche Kronn : de l'ingénierie, pas de l'incantation

Découper : le code fait ce que le code sait faire (récupérer, transformer, lancer une commande) sans dépenser de token, et un agent n'intervient que là où il faut du jugement, avec un prompt court et borné.
Mesurer : les skills et les Quick Prompts sont versionnés, et un shadow d'étape montre si une nouvelle version est vraiment meilleure avant sa mise en service. Voir [l'approche Kronn](docs/guides/the-kronn-way.md).

### Comparer les versions sur des données réelles (shadows d’étape)

Sur une étape `Agent` compatible, ajoute une ou plusieurs variantes pour tester en parallèle un autre agent, modèle, prompt ou skill sur les mêmes données. Observe les résultats sur plusieurs exécutions.
Par défaut, seul le résultat principal poursuit le workflow. Les étapes de validation humaine et celles signalées comme ayant des effets externes sont exclues. Vérifie ce réglage avant de tester une étape qui publie ou envoie des données.
Dans la vue d’exécution, compare les réponses, les durées, les tokens et les coûts disponibles. Un agent peut analyser l’historique et préparer une variante. C’est toi qui configures les shadows dans l’interface et qui choisis la version à retenir.
Tu peux aussi activer la fusion pour combiner le résultat principal et les variantes choisies. [Fonctionnement des shadow runs](docs/guides/shadow-runs.md)

<p align="center"><img src="docs/screenshots/shadow-runs.fr.svg" alt="Une étape reçoit son entrée. L'exécution principale, publiée, est l'étape telle quelle. À côté, un shadow identique et un shadow variante (autre agent, modèle, prompt ou skills) rejouent uniquement cette étape sur la même entrée, sans effet de bord. Une comparaison par étape montre ce qui diffère, les tokens, le coût, la durée, un diff des sorties et une synthèse de déterminisme, et la version testée se promeut en un clic. Une fusion optionnelle condense l'exécution principale avec les shadows choisis, avec vérification et provenance, et le résultat fusionné devient la sortie de l'étape" /></p>

---

## Démarrage rapide

**Prérequis :** au moins un agent CLI local, [Ollama](https://ollama.com) ou un proxy LiteLLM existant. Kronn pilote le runtime que tu utilises déjà ; il n'embarque pas son propre LLM. L'assistant d'installation détecte ce qui est dans ton `$PATH`, avec un repli `npx` pour les agents publiés sur npm.

### Application desktop : recommandée pour un usage solo

Télécharge l'installeur de ton OS depuis les [Releases](https://github.com/DocRoms/Kronn/releases/latest). Ni Docker, ni runtime supplémentaire. Étapes par OS dans [docs/install.md](docs/install.md).

### Docker : images publiées

```bash
git clone --branch 0.15.5 --depth 1 https://github.com/DocRoms/Kronn.git   # dernière version stable
cd Kronn
./kronn start        # installation guidée et lancement (Docker) → http://localhost:3140
```

`./kronn start` (et `make start`) récupère les images publiées (`ghcr.io/docroms/kronn-backend` et `-frontend`, amd64 et arm64) et ne compile rien. Les builds depuis les sources, leur vérification mémoire et la façon dont `VERSION` choisit l'image : [docs/install.md](docs/install.md#published-images-and-source-builds). Sous Windows, passe par WSL2.

### macOS et contributeurs : `start-dev`

Docker sur macOS ne peut ni lancer tes agents hôtes ni lire le Trousseau : sur Mac, utilise `./kronn start-dev`, qui lance le backend et l'UI en natif, avec rechargement à chaud du backend. Il faut Rust, Node 26 (24 fonctionne encore, pas 25), pnpm et Watchexec ; la commande nomme chaque outil manquant avec une piste d'installation. Détails : [docs/install.md](docs/install.md#develop--run-from-source-natively-no-app-build-hot-reload).

**Les 5 premières minutes :** commence par le [prompt de première fois](#ton-premier-prompt), ou ouvre un projet trouvé par l'assistant (Kronn reprend son `.mcp.json`), lance une discussion avec un agent, puis enregistre un prompt utile comme Quick Prompt avec des `{{variables}}`. Pour du travail en plusieurs étapes, planifié ou soumis à validation, passe à un [workflow](docs/architecture/overview.md#workflow-engine).

---

## Modèle de sécurité

<p align="center"><img src="docs/screenshots/data-flow.fr.svg" alt="Couches de sécurité : toi et l'interface avec un authentificateur ; le backend Kronn avec les niveaux de confiance, l'échelle du coffre et le dossier de données ; les agents CLI dans un bac à sable de l'OS qui cache le dossier de données, les agents HTTP derrière la porte d'outils de Kronn, les modèles locaux ; le rappel par le pont MCP ; les fournisseurs externes seulement pour un agent cloud" /></p>

- **Niveaux de confiance.** Standard (chaque action sensible demande), Confiance et Accès complet, réglés pour l'instance, un workflow ou une room ; le réglage le plus étroit l'emporte. Un niveau n'approuve à ta place que ce qui te protège de tes propres agents, le journalise et le reprend quand tu le baisses. Voir [les niveaux de confiance](docs/architecture/trust-levels.md).
- **Bac à sable de l'OS.** Les processus d'agents natifs et tout ce qu'un niveau approuve tournent sous `sandbox-exec` (macOS) ou bubblewrap (Linux), qui cache le dossier de données de Kronn : base, clés, configuration, sauvegardes. Le réseau et tes autres fichiers restent comme dans ton terminal. Sans bac à sable (Windows, pas de bubblewrap), Réglages › Sécurité indique que la protection est indisponible. Voir [la protection du coffre](docs/architecture/agent-vault-protection.md).
- **Confirmation forte.** Une fois une application d'authentification enregistrée (TOTP, plus dix codes de secours), relever un niveau de confiance et les routes qui révèlent un secret ou détruisent des données demandent son code, quel que soit le canal, loopback compris. Voir [les routes à confirmation forte](docs/architecture/strong-confirmation-routes.md).
- **Le coffre.** Les identifiants sont chiffrés (AES-256-GCM) dans la base ; `config.toml` ne contient aucun secret. La clé vient d'une échelle : la variable d'environnement `KRONN_ENCRYPTION_KEK`, puis le trousseau de l'OS (builds de release macOS et Windows ; Linux n'en a pas), puis un fichier sidecar `encryption_key` (`0600`) dans le dossier de données. Une phrase de récupération (Argon2id) enveloppe la clé dans `recovery.key`, qui survit ainsi à la perte de la machine. Voir [la gestion des clés](docs/operations/key-management.md).
- **Exécution locale.** Un modèle Ollama local traite sa requête sur ta machine. Vérifie aussi les outils, les API, les agents de repli et les connexions média avant de compter sur un fonctionnement hors ligne.
- **Frontière conteneur/hôte.** En mode Docker, ton `$HOME` est monté en lecture seule, les chemins d'identifiants trouvés (`~/.ssh`, `~/.aws`, …) sont masqués et aucun socket Docker n'est monté par défaut. Voir [docs/install.md](docs/install.md).
- **Durcissement.** Garde-fous SSRF sur les plugins API (RFC 1918, IPv6 ULA, détection du DNS rebinding). Les steps `Exec` passent par une allowlist, sans `sh -c`, avec des argv littéraux uniquement. Auth et TLS : [docs/operations/auth-and-tls.md](docs/operations/auth-and-tls.md).
- **Bus factor.** Un seul mainteneur principal aujourd'hui, AGPL-3.0, toute la doc de conception et de contribution sous [docs/](docs/AGENTS.md). Les forks sont bienvenus ; on peut remplacer n'importe quel backend d'agent sans toucher au moteur.

### État de sécurité des serveurs MCP et des skills

Un serveur MCP ou un skill, c'est du texte et des réglages de démarrage écrits par quelqu'un d'autre, et un agent lit tout. Kronn analyse ce contenu avec des règles fixes (pas de modèle, aucun appel réseau) et montre ce qu'il a trouvé à côté de chaque plugin et de chaque skill.

<p align="center"><img src="docs/screenshots/security-scan.fr.svg" alt="Ce que Kronn analyse (réglages de démarrage MCP, réponse tools/list épinglée par empreinte, chaque version d'un skill), les règles fixes qu'il applique sans modèle ni appel réseau, et les quatre états : signal critique trouvé, signaux trouvés, aucun signal trouvé, ce qui n'est pas une garantie, pas analysé en entier. En dessous, un signal avec sa règle, son emplacement et le contenu décodé, et une liste d'outils qui a changé depuis son épinglage" /></p>

- **Ce qui est analysé.** Pour un serveur MCP : la commande de démarrage, ses arguments et son environnement (un paquet en `@latest`, un téléchargement envoyé dans un shell, un secret écrit en clair, une variable qui change ce qui s'exécute) et la réponse `tools/list` que Kronn lit quand il vérifie la connexion (noms, descriptions, schémas). Pour un skill : chaque version de son `SKILL.md`, et pour un skill porté par un dépôt tous les fichiers de son dossier (scripts, liens qui sortent du dossier, chemins d'identifiants, adresses externes). Partout : l'Unicode invisible (caractères d'étiquette, forçages du sens du texte, largeur nulle), les commentaires HTML qui disparaissent au rendu, et les contenus en base64, décodés couche par couche dans des limites fixes. Vous voyez ce qu'ils contiennent ; les agents reçoivent l'alerte sans ce contenu, pour que l'analyse n'écrive jamais en clair une consigne cachée au modèle qu'elle protège.
- **Listes d'outils épinglées.** La première réponse `tools/list` d'une connexion est hachée et épinglée. Une réponse ultérieure différente marque le serveur comme modifié et montre quels outils ont été ajoutés, retirés, reformulés ou dotés d'un autre schéma, et ce premier changement reste affiché même si le serveur revient en arrière : un serveur qui change après son adoption, c'est le principe du « rug pull ».
- **Les quatre états.** *Signal critique trouvé* (caractères d'étiquette ou forçages du sens : rien de légitime n'en a besoin), *Signaux trouvés* (à lire et à juger), *Aucun signal trouvé — pas une garantie*, et *Pas analysé en entier* (trop gros, illisible, ou liste d'outils jamais lue).
- **Pourquoi il n'y a pas de badge « sûr ».** Des règles fixes ne reconnaissent que ce pour quoi elles ont été écrites. Une instruction rédigée en mots simples et visibles les traverse. Un badge vert en dirait plus que ce que l'analyse sait ; le meilleur état dit donc exactement ce qui s'est passé : aucun signal n'a été trouvé.
- **Lecture seule pour l'instant.** L'analyse informe ; elle ne bloque rien dans cette version. Détails et limites : [analyse des MCP et des skills](docs/architecture/mcp-skill-security-scan.md).

---

## Concepts

| Terme | Ce que c'est |
|---|---|
| **Projet** | Un dépôt git que Kronn connaît, avec ses docs IA et sa détection de dérive. |
| **Discussion / room** | Un échange avec un agent, un débat multi-agents, ou une room que plusieurs CLI rejoignent par MCP ; éventuellement dans son propre worktree git. |
| **Tâche, plan, DoD** | Une tâche classée, partagée entre projets et discussions, avec sous-tâches, blocages et Definition of Done. |
| **Worker** | Un agent qui exécute une tâche dans son propre worktree et sa sous-discussion, relu par le principal de la room. |
| **Quick Prompt / Quick API / Quick Exec** | Modèle de prompt réutilisable avec `{{variables}}` ; appel d'API enregistré ; collecteur CLI borné, sans shell. |
| **Workflow** | Des étapes reliées par des règles, avec des appels de modèles, des reprises limitées et des validations si nécessaire. |
| **Shadow d’étape** | Variante d’une étape compatible exécutée en parallèle sur les mêmes données. |
| **Artifact** | Une interface HTML versionnée reliée à des jeux de données et à des actions enregistrées. |
| **Profil / Skill / Directive** | Qui est l'agent, ce qu'il sait, comment il parle : 18 profils et 30 skills intégrés, plus les tiens. |
| **Plugin** | Intégration MCP, API, hybride ou Custom API avec secrets chiffrés : plus de 55 intégrés (GitHub, GitLab, Jira, Slack, Stripe…), n'importe quelle API REST via Custom API. |
| **Niveau de confiance** | Standard, Confiance ou Accès complet : ce que les agents peuvent faire sans demander, par instance, workflow ou room. |

Tous les autres termes : [docs/glossary.md](docs/glossary.md).

---

## Quand Kronn est utile, et quand il ne l'est pas

**Utile** si tu pilotes plusieurs CLI IA et veux **décomposer ton travail IA en workflows bornés** (PR review, audit, génération depuis specs, batch sur tickets), où les steps mécaniques sont du code déterministe et l'IA ne se déclenche que sur le raisonnement. Bonus : tout self-hosted, avec tes secrets dans ton coffre.

**Pas utile** pour des pipelines RAG purs, pour de l'orchestration Python in-process (LangGraph est le meilleur choix), ou des workloads qui ont besoin de multi-tenancy géré. Kronn est un **moteur de workflow mixte (CLI agents + code déterministe) sur des fichiers locaux**, pas un framework LLM Python, pas un SaaS multi-tenant.

**Vs les autres outils :**

| Outil | Pourquoi pas eux | Où Kronn comble la niche |
|---|---|---|
| **Cursor / Copilot Workspace** | Un agent, un mega-prompt, pas de workflow engine, pas de batch, pas de compare-agents | Quand tu veux passer du one-shot au pipeline répétable + auditable |
| **n8n** | Automatisation générique, pas de contexte agent, pas de MCP | Quand l'IA est un step parmi d'autres, pas l'orchestrateur |
| **Temporal** | Exécution durable à très grande échelle (niveau Uber/Stripe) avec replay + signals ; overkill pour orchestrer des CLI agents sur un laptop, pas de primitives IA | Quand tu veux le pattern workflow sans l'empreinte opérationnelle de Temporal |
| **LangGraph** | Python in-process, pas de CLI agents, pas de plumbing MCP, pas de compare | Quand tu veux orchestrer les CLI réels (Claude, Codex…) avec leurs propres caches/sessions |
| **LiteLLM** | Routeur d’API LLM, sans workflow ni control plane pour agents CLI | Kronn utilise ton proxy LiteLLM comme agent de discussion/workflow et lui ajoute projets, outils et orchestration |

---

## Licence et liens

### Notes sur la licence (AGPL-3.0)

En pratique, pour 99 % des usages :

- **Utiliser Kronn en local pour développer ton propre produit ?** L'AGPL ne s'applique pas : tu ne distribues pas Kronn.
- **Faire tourner Kronn en SaaS pour d'autres utilisateurs ?** L'AGPL s'applique : ton Kronn modifié doit être open-sourcé aussi.
- **Forker Kronn pour usage interne en entreprise ?** L'AGPL ne se déclenche pas (pas de distribution hors de l'org).

Texte complet dans [LICENSE](LICENSE). Si ton équipe juridique veut plus de nuance, les discussions sur une double licence sont ouvertes.

### Liens

- Découvrez Kronn en [français](https://docroms.github.io/Kronn/), en [anglais](https://docroms.github.io/Kronn/en.html), en [espagnol](https://docroms.github.io/Kronn/es.html) ou en [chinois simplifié](https://docroms.github.io/Kronn/zh.html).
- [docs/install.md](docs/install.md) : installation par OS, Docker, WSL2, application desktop Tauri
- [docs/install-by-agent.md](docs/install-by-agent.md) : l'installation qu'un agent IA peut mener de bout en bout, et comment vérifier que les agents ont les outils Kronn
- [L'approche Kronn](docs/guides/the-kronn-way.md) : décomposition, batchs, compare-agents, modèles locaux
- [docs/architecture/overview.md](docs/architecture/overview.md) : topologie backend/frontend, référence du moteur de workflow
- [docs/architecture/trust-levels.md](docs/architecture/trust-levels.md) : niveaux de confiance, bac à sable, confirmation forte
- [docs/AGENTS.md](docs/AGENTS.md) : référence complète pour contributeurs (humains et agents IA)
- [CONTRIBUTING.md](CONTRIBUTING.md) : DCO, règles de code, politique de tests
- [CHANGELOG.md](CHANGELOG.md) : notes de version
- [LICENSE](LICENSE) : AGPL-3.0
