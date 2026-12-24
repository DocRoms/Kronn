// Each series stays within one feature.
const photo = (file,caption) => ({
  src: 'screenshots/'+file, caption, kind:siteText("Capture")
});
const photos = {
  contexte: [
    photo('kronn_multi-ai_discussion.png',siteText("Claude Code et Codex examinent le même problème de cache Redis. Leurs avis divergent sur la priorité.")),
  ],
  planifier: [
    photo('kronn-planification.png',siteText("Ici, l’équipe cherche à corriger une panne de cache. La rubrique « Définition de fini » liste les trois critères à vérifier avant de clore la tâche.")),
  ],
  audit: [
    photo('KronnDocumentationView.jpg',siteText("Le projet conserve la documentation de son architecture dans la rubrique Docs.")),
    photo('kronn-projets.png',siteText("La fiche du projet détaille aussi les dépendances à mettre à jour.")),
  ],
  decider: [
    photo('workflows.png',siteText("Dans cet exemple de revue de code, l’étape 6 compare quatre relectures des mêmes modifications. Si GitHub limite l’envoi de l’avis à l’étape 8, la flèche en pointillé ramène à la lecture de la pull request à l’étape 2.")),
    photo('KronnCaptureAutoPilot.png',siteText("Après avoir défini les branchements, vous pouvez choisir l’agent chargé de la revue.")),
  ],
  artifact: [
    photo('kronn-live-page.png',siteText("Ici, un workflow met à jour une revue de presse avec les titres du jour et la météo de Lyon.")),
    photo('kronn-artifacts-dossier-run.png',siteText("Un autre exemple de résultat interactif, le jeu produit par un workflow.")),
  ],
  prompts: [
    photo('kronn-quick-prompts.png',siteText("Une consigne de traduction réutilisable dans l’éditeur de Quick Prompts.")),
    photo('kronn-selecteur-agent.png',siteText("Choix de l’agent qui exécutera la consigne.")),
    photo('kronn-qp-launch.png',siteText("Préparation du lancement depuis le même écran.")),
    {kind:siteText("Capture"),src:'media/dix.png',caption:siteText("Dans cette démo, dix modèles sont sélectionnés pour traduire le même texte en anglais. Les deux captures suivantes montrent une autre comparaison, réalisée avec trois modèles.")},
    photo('kronn-comparaison.png',siteText("Dans cet exemple, trois modèles reçoivent la même consigne de traduction. Leurs réponses s’affichent côte à côte.")),
    photo('kronn-comparaison-juge.png',siteText("Un agent évalue les trois traductions et justifie son classement. Vous pouvez relire chaque réponse.")),
  ],
  variantes: [
    photo('kronn-shadows-quatre-agents.png',siteText("Le journal réunit les durées, les tokens et les coûts déclarés par les agents pour une même consigne.")),
    photo('kronn-mosaique-quatre-jeux.png',siteText("Une même consigne, trois versions jouables. Claude Code en haut, Qwen en local à gauche et Codex à droite. Kronn réunit leurs jeux dans la même fenêtre.")),
    photo('kronn-artifacts-dossier-run.png',siteText("Kronn regroupe les trois jeux dans un dossier de la rubrique Artifacts. Ici, vous voyez la version de Codex.")),
  ],
  cli: [
    photo('kronn-agents-cli.png',siteText("Dans la configuration des agents, chaque fiche indique la disponibilité des outils sur la machine.")),
  ],
  mcp: [
    photo('mcps.png',siteText("Les extensions disponibles et les paramètres de connexion à un serveur MCP.")),
    photo('kronn-outils-modifies.png',siteText("Kronn signale les changements dans la liste des outils proposés par le serveur.")),
  ],
  images: [
    photo('kronn-media-room.png',siteText("Dans cette discussion, l’agent utilise un graphique sur les erreurs du serveur pour créer une vidéo.")),
    photo('kronn-connexions-media.png',siteText("La configuration des connexions permet de choisir les fournisseurs de médias.")),
    {kind:siteText("Capture"),src:'media/petit.jpg',caption:siteText("Le premier clip débute avec un jeune félin dans une forêt.")},
    {kind:siteText("Capture"),src:'media/lion.jpg',caption:siteText("Une image du lion dans le premier clip sert de référence pour créer le second.")},
    {kind:siteText("Capture"),src:'media/dragon.jpg',caption:siteText("Dans le second clip, le lion se transforme en dragon.")},
  ],
  acces: [
    photo('kronn-analyse-securite.png',siteText("L’analyse d’un serveur MCP indique les points à vérifier avant de lui faire confiance.")),
  ],
};
// Captured on the isolated demo instance, with seeded projects and messages.
const capture = (name,caption) => ({src:'media/'+name+'.png',caption,kind:siteText("Capture")});
const screens = {
  contexte:[
    capture('tickets',siteText("Dans cette discussion de démonstration, Codex reproduit le défaut du ticket nº 17. Claude corrige le filtre et demande à Codex de le vérifier.")),
    capture('found',siteText("Une recherche sur « nº 17 » retrouve les messages qui parlent du ticket. Cliquez sur un résultat pour relire la discussion.")),
  ],
  consignes:[capture('user-context',siteText("Les contextes et les profils permettent de conserver vos consignes pour les prochaines discussions."))],
  apprentissage:[capture('continual-learning',siteText("Les réglages de l’apprentissage continu permettent de choisir quand Kronn recherche des enseignements dans les discussions."))],
  planifier:[capture('task',siteText("La tâche « Filtrer les tickets ouverts » est en cours. Dans sa description, l’agent retrouve la consigne de vérifier l’API avant de modifier le filtre.")),
    capture('done',siteText("Le tableau Ma Todo a lancé le workflow de mise à jour. La tâche est maintenant terminée dans Planification."))],
  publier:[capture('git',siteText("Avant de publier une correction, vérifiez la branche active et les espaces de travail du dépôt dans l’onglet Git."))],
  audit:[capture('audit',siteText("Le briefing décrit votre projet à l’agent chargé de l’audit. La vue entière montre aussi les étapes de préparation."))],
  partage:[capture('partage',siteText("Dans le panneau de partage, Bob est en ligne et peut recevoir les messages."))],
  generer:[capture('demande',siteText("Dans la discussion, la demande précise les sources de presse à consulter et l’heure du rendez-vous hebdomadaire.")),
    capture('veille',siteText("Dans l’éditeur, on retrouve les étapes de la veille du lundi matin préparée par l’agent."))],
  declencher:[capture('cron',siteText("Ce workflow se lance toutes les cinq minutes. Le fuseau horaire est celui de Paris.")),
    capture('tracker',siteText("Un événement du gestionnaire de tickets peut aussi lancer un workflow. Les filtres précisent quels tickets retenir."))],
  regles:[capture('wf',siteText("Pour terminer une tâche, Ma Todo exécute deux étapes sans faire appel à un modèle.")),
    capture('run',siteText("Le journal confirme que les deux étapes ont réussi."))],
  decider:[capture('etapes',siteText("Sur les 11 étapes, deux utilisent l’IA. Le modèle local décide si une revue est nécessaire, puis un agent relit le code si besoin. La flèche en pointillé indique un retour à l’étape 2.")),
    capture('fusion',siteText("Pour la revue de code, l’étape 6 réunit la réponse de Claude Code et trois variantes. Ouvrez la vue entière pour situer cette étape sur la carte du workflow.")),
    capture('branch',siteText("Selon la décision prise à l’étape 5, le workflow peut passer directement à l’ajout des étiquettes.")),
    capture('limit',siteText("La règle RATE_LIMITED prévoit trois retours maximum. Si GitHub bloque l’envoi de l’avis, Kronn recharge la pull request (fetch_pr). L’agent revoit le code à jour et vous validez à nouveau avant l’envoi."))],
  artifact:[capture('todo',siteText("Dans l’Artifact « Ma Todo », la correction du filtre est en cours. Un bouton de la carte permet de terminer la tâche.")),
    capture('confirm',siteText("Avant de lancer le workflow, Kronn affiche la tâche concernée et demande confirmation.")),
    capture('run',siteText("Le journal du workflow « Ma Todo — faite » montre le résultat des deux étapes.")),
    capture('terminee',siteText("Le tableau actualisé montre la tâche « Filtrer les tickets ouverts » dans la colonne « Fait »."))],
  lots:[capture('batch',siteText("Le menu des étapes propose de traiter une liste avec des appels API ou un Quick Prompt en lot."))],
  tickets:[capture('tracker',siteText("Le déclencheur surveille un projet et peut filtrer les tickets par étiquette."))],
  transfert:[capture('export',siteText("Depuis l’Artifact, ouvrez le menu d’export pour récupérer le tableau et les workflows associés.")),
    capture('brief-initial',siteText("Avant le partage, votre tableau de bord présente les articles que votre veille a sélectionnés.")),
    capture('brief-artifact',siteText("Le Brief affiche les articles de la veille. À l’import, Léa récupère la mise en page et les workflows. Ses propres articles apparaîtront après la première exécution."))],
  historique:[capture('run',siteText("Le journal de « Ma Todo — faite » permet de vérifier chaque étape après le clic sur le tableau.")),
    capture('done',siteText("Dans Planification, la tâche correspondante porte bien le statut « Terminée »."))],
  cout:[photo('kronn-shadows-quatre-agents.png',siteText("Les durées et les coûts disponibles figurent à côté des résultats de chaque essai."))],
  fusion:[capture('fusion',siteText("L’option « Fusionner » est disponible sur l’étape de revue. Les trois variantes apparaissent sous l’agent principal."))],
  modeles:[capture('local-models',siteText("Ces réglages permettent de choisir les modèles locaux fournis par Ollama.")),
    capture('catalogue',siteText("Le catalogue indique la provenance des modèles disponibles."))],
  api:[capture('add-api',siteText("La bibliothèque propose des connexions à GitHub, GitLab et d’autres services, ainsi qu’une API personnalisée."))],
  transmission:[capture('media',siteText("Les réglages de ComfyUI indiquent à quelle adresse Kronn envoie les demandes de génération."))],
  quota:[capture('fallback',siteText("La connexion LiteLLM propose une autre connexion en cas d’indisponibilité. Vous pouvez ajuster cet ordre dans les réglages.")),
    capture('relais',siteText("Le premier repli de Haiku est Kimi via OpenCode. Le second repli est Qwen 4 via Ollama. Dans cette démo, le modèle local ne peut pas utiliser les outils MCP."))],
  demarrage:[capture('review',siteText("Dans les avertissements de conception, Kronn signale une règle qui attend un signal absent de la sortie de la commande."))],
  erreur:[capture('retry2',siteText("Pour cette étape, le champ « Tentatives supplémentaires » autorise deux nouveaux essais."))],
  limite:[capture('limit',siteText("La réponse RATE_LIMITED renvoie à l’étape fetch_pr. La valeur 3 limite le nombre de retours."))],
  poste:[photo('kronn-agents-cli.png',siteText("Après l’installation, vérifiez quels agents en ligne de commande Kronn détecte sur votre machine."))],
  projet:[capture('licence',siteText("Le lien « Source code (AGPL-3.0) » ouvre le dépôt de Kronn. La version installée apparaît juste au-dessus.")),
    capture('projet',siteText("Le projet acme-blog utilise la branche main d’un dépôt local. Kronn y détecte une modification."))],
};
const captions = {
  contexte:siteText("Claude Code décrit le problème. Codex reprend le fil pour modifier le fichier."),
  consignes:siteText("Les préférences personnelles, les règles du projet et le profil de revue guident l’agent."),
  apprentissage:siteText("Vous examinez une suggestion avant de conserver la leçon pour les prochaines discussions."),
  planifier:siteText("Codex note sa correction dans la tâche. Claude Code reprend le travail en vérifiant que seuls les tickets ouverts s’affichent."),
  publier:siteText("Vous relisez le changement sur sa branche avant de donner votre accord."),
  audit:siteText("L’audit prépare un point d’entrée pour les agents dans la documentation du dépôt."),
  partage:siteText("Une fois les machines associées, vous pouvez partager une discussion entre elles."),
  generer:siteText("L’agent prépare le workflow du bilan quotidien. Vous vérifiez le brouillon avant de l’activer."),
  declencher:siteText("Avec une planification quotidienne, le rapport se lance chaque matin à 9 h."),
  regles:siteText("Un script vérifie que seuls les tickets ouverts apparaissent, sans consulter de modèle."),
  decider:siteText("Le test peut ouvrir une étape de validation ou renvoyer le code à l’agent pour correction."),
  artifact:siteText("Chaque mise à jour du rapport peut reprendre les nouveaux résultats des tests."),
  lots:siteText("Un même traitement peut s’appliquer aux trois tickets d’une liste."),
  tickets:siteText("Après l’audit, vous pouvez créer un ticket et demander à un agent de vérifier si la modification est réalisable."),
  transfert:siteText("Votre collègue peut importer le workflow seul ou avec son interface, puis configurer ses propres accès."),
  historique:siteText("La lecture du ticket et la modification du code ont réussi. Le journal situe l’erreur à l’étape de test."),
  cout:siteText("L’exécution principale de Claude Code a duré 1 min 02 s. Le coût indiqué est celui du fournisseur."),
  prompts:siteText("Une variable permet de réutiliser la même consigne pour plusieurs tickets."),
  variantes:siteText("Pour comparer deux versions du skill, donnez-leur le même ticket à examiner."),
  fusion:siteText("La fusion facultative rassemble les avis retenus dans une réponse commune."),
  cli:siteText("Un agent en ligne de commande installé et connecté peut prendre en charge une tâche."),
  modeles:siteText("Vous choisissez le modèle de chaque étape selon la configuration et les outils nécessaires."),
  api:siteText("Le rapport du matin associe les tickets lus par API au bilan des tests fourni par un script."),
  mcp:siteText("L’agent accède aux outils que le serveur MCP expose."),
  images:siteText("Un modèle peut prendre une image de référence comme point de départ pour le clip."),
  acces:siteText("Consultez les droits accordés et les actions qui attendent votre validation."),
  transmission:siteText("Dans un workflow hybride, le service vidéo peut recevoir l’image produite localement."),
  quota:siteText("Si le fournisseur annonce un rétablissement à 14 h, Kronn peut attendre cette heure pour reprendre."),
  demarrage:siteText("Une connexion disponible ne suffit pas si une autorisation requise manque encore."),
  erreur:siteText("Après une erreur temporaire, une seconde lecture du même ticket peut réussir."),
  limite:siteText("Dans la simulation du test du filtre, la décision revient à l’utilisateur après deux retours automatiques."),
  poste:siteText("Choisissez l’application de bureau ou un déploiement avec Docker selon votre environnement."),
  projet:siteText("Le dépôt public contient le code source et les conditions de la licence AGPL-3.0."),
};
const galleries = new Map();
for (const [group, entries] of Object.entries(topics)) {
  for (const [id,action,title,answer,keywords] of entries) {
    const drawing = {kind:siteText("Schéma"), caption:captions[id]};
    const captures = [...(screens[id] || []), ...(photos[id] || [])];
    const slides = [...captures,drawing];
    galleries.set(id, {id,group,title,action,answer,keywords,slides,href:sitePage(group+'.html#'+id)});
  }
}
function source(feature,slide) {
  return slide.src ??= diagram(feature.id,feature.group);
}
const expandIcon = '<svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M4 10V4h6m4 0h6v6m0 4v6h-6m-4 0H4v-6"/></svg>';
// Coordinates are in the app's CSS pixels, independent of the capture density.
// The second rectangle, when present, isolates a control for narrow screens.
const frames = {
  tickets:[1440,[394,308,897,384]],
  compactHD:[509,[17,410,421,451]],
  found:[1280,[5,60,352,360]],
  'user-context':[1440,[279,88,689,238]],
  'continual-learning':[1440,[275,310,1123,261],[284,315,495,150]],
  task:[1440,[380,54,1040,155],[17,161,355,208]],
  done:[1280,[373,58,553,237]],
  git:[1280,[383,229,855,306],[387,232,379,302]],
  audit:[1280,[375,546,884,170],[379,547,537,163]],
  demande:[1280,[473,209,724,240]],
  veille:[1280,[369,132,812,206],[715,157,451,180]],
  cron:[1280,[611,299,619,215],[615,301,346,204]],
  tracker:[1280,[612,302,625,279]],
  wf:[1440,[406,193,977,144],[902,223,476,117]],
  run:[1440,[404,476,972,291],[405,474,403,293]],
  etapes:[966,[7,4,329,424]],
  fusion:[1280,[821,261,405,380]],
  branch:[1280,[652,401,561,166]],
  limit:[1280,[652,401,561,166]],
  todo:[1440,[731,299,338,217]],
  confirm:[1280,[670,321,312,435]],
  terminee:[1280,[964,331,291,205]],
  batch:[1280,[628,461,606,338]],
  export:[1280,[897,79,265,185]],
  'local-models':[1440,[280,182,655,549],[284,185,389,247]],
  catalogue:[1440,[284,173,762,454]],
  'add-api':[1280,[164,90,951,598],[482,292,315,308]],
  media:[1280,[263,180,617,290],[265,181,379,182]],
  fallback:[1280,[257,254,369,267]],
  review:[1440,[400,151,993,152],[400,153,548,139]],
  retry2:[1280,[648,257,462,122]],
  licence:[1280,[534,669,283,117]],
  projet:[1280,[382,425,503,103]],
  dix:[1060,[367,57,676,319]],
  tenZoom:[490,[8,145,475,420]],
  'kronn_multi-ai_discussion':[1600,[468,307,994,449]],
  'kronn-planification':[1600,[465,415,991,206],[469,416,491,193]],
  KronnDocumentationView:[1600,[777,265,690,440]],
  'kronn-projets':[1600,[472,407,996,325]],
  workflows:[1600,[481,188,964,575]],
  KronnCaptureAutoPilot:[1600,[976,458,378,524]],
  'kronn-live-page':[1600,[474,164,1008,564],[500,409,378,312]],
  'kronn-artifacts-dossier-run':[1600,[475,149,1016,842]],
  'kronn-quick-prompts':[1600,[451,589,1023,403],[457,598,512,394]],
  'kronn-selecteur-agent':[1600,[453,235,368,590]],
  'kronn-qp-launch':[1600,[441,51,1042,270]],
  'kronn-comparaison':[1600,[115,115,1374,662],[128,124,453,649]],
  'kronn-comparaison-juge':[1600,[866,116,626,872]],
  'kronn-shadows-quatre-agents':[1600,[470,182,990,373],[477,279,490,166]],
  'kronn-agents-cli':[1600,[369,139,1095,330],[368,143,539,177]],
  mcps:[1600,[453,146,1017,502]],
  'kronn-outils-modifies':[1600,[474,271,988,423]],
  'kronn-media-room':[1600,[475,132,886,665],[501,317,838,439]],
  'kronn-connexions-media':[1600,[365,235,1106,473],[369,237,538,241]],
  'kronn-analyse-securite':[1600,[471,262,997,627]],
};
function framing(src,narrow=false) {
  if (src.startsWith('data:')) return null;
  const name=src.split('/').pop().split('.')[0];
  const entry=frames[name];
  if (!entry) return null;
  const [width,wide,small]=entry;
  return {width,rect:narrow && small ? small : wide};
}
function previewImage(src,alt,thumbnail=false,frame=framing(src,true)) {
  const loading=thumbnail?'loading="lazy"':'';
  const image=`src="${src}" alt="${alt}" ${loading}`;
  if (!frame) return `<img ${image}>`;
  const {width,rect:[x,y,w,h]}=frame;
  return `<span class="crop" style="aspect-ratio:${w}/${h}"><img ${image}
    style="width:${width*100/w}%;left:-${x*100/w}%;top:-${y*100/h}%"></span>`;
}
// Each view points at an existing gallery so the visitor can inspect the complete screen.
const walkthroughs={
  agents:[
    [siteText("Discussion"),"contexte",0,siteText("Un échange entre Codex et Claude"),siteText("Codex reproduit le défaut du ticket nº 17. Claude corrige le filtre et demande à Codex de vérifier le résultat."),"media/compactHD.png"],
    [siteText("Recherche"),"contexte",1,siteText("Retrouver une décision"),siteText("Quelques semaines plus tard, cherchez « nº 17 » pour retrouver la discussion et les décisions de l’équipe.")],
    [siteText("Suivi"),"planifier",0,siteText("Passer la main à un agent"),siteText("La correction est en cours. L’agent suivant peut ouvrir la tâche de relecture pour reprendre le travail.")],
  ],
  automatiser:[
    [siteText("Workflow"),"generer",1,siteText("Quatre étapes, une seule avec IA"),siteText("Kronn lit deux sources, Claude en fait la synthèse, puis Kronn envoie la notification.")],
    [siteText("Demande"),"generer",0,siteText("Une consigne pour créer la veille"),siteText("Camille demande à Claude de résumer en cinq points les articles tech d’Euronews et du Monde.")],
    [siteText("Fréquence"),"declencher",0,siteText("Choisir quand démarrer"),siteText("La veille précédente démarre à la demande. Ici, un autre workflow est programmé toutes les cinq minutes.")],
  ],
  suivi:[
    [siteText("Consigne"),"prompts",0,siteText("Une consigne réutilisable"),siteText("Dans ce Quick Prompt, indiquez le texte à traduire et demandez un avis sur la traduction.")],
    [siteText("Réponses"),"prompts",4,siteText("Une traduction commentée"),siteText("Ollama traduit le même texte en cinq langues et justifie son choix de mots. Ouvrez la capture pour voir les autres réponses.")],
    [siteText("Évaluation"),"prompts",5,siteText("Un classement à vérifier"),siteText("Dans cet essai, le modèle chargé de l’évaluation donne 5 sur 5 à OpenCode. Vous pouvez ajouter votre propre note.")],
  ],
  connexions:[
    ["API","api",0,siteText("Vos services, y compris internes"),siteText("Choisissez une connexion existante ou ajoutez votre propre API pour récupérer les données de vos outils.")],
    ["Ollama","modeles",0,siteText("Vos modèles sur votre machine"),siteText("Choisissez les modèles disponibles sur votre serveur Ollama pour les utiliser dans Kronn.")],
    ["ComfyUI","transmission",0,siteText("Votre studio de création local"),siteText("Vérifiez que ComfyUI est en ligne, puis choisissez les modèles à utiliser pour vos images et vos vidéos.")],
  ],
  reprise:[
    [siteText("Quota"),"quota",0,siteText("Passer au fournisseur suivant"),siteText("Si le fournisseur atteint sa limite, Kronn peut essayer une autre connexion que vous avez configurée.")],
    [siteText("Panne"),"erreur",0,siteText("Réessayer après une coupure"),siteText("Pour une panne temporaire, fixez le nombre de nouveaux essais. Ici, Kronn peut réessayer deux fois.")],
    [siteText("Limite"),"limite",0,siteText("Éviter une boucle sans fin"),siteText("Si GitHub limite les appels, cette règle renvoie à la lecture des fichiers, trois fois au maximum.")],
  ],
};
const walkthrough=document.querySelector('.walkthrough');
if(walkthrough){
  const views=walkthroughs[page];
  walkthrough.innerHTML=`<div class="view-options" role="group" aria-label="${siteText("Choisir la vue")}">
    ${views.map(([label])=>`<button type="button" aria-controls="view-picture">${label}</button>`).join('')}
    </div><button id="view-picture" type="button" aria-haspopup="dialog"></button>
    <figcaption aria-live="polite"></figcaption>`;
  const picture=walkthrough.querySelector('#view-picture');
  const description=walkthrough.querySelector('figcaption');
  const choices=[...walkthrough.querySelectorAll('.view-options button')];
  function selectView(i){
    const [label,id,index,heading,text,alternate]=views[i];
    choices.forEach((button,n)=>button.setAttribute('aria-pressed',String(n===i)));
    const src=alternate || galleries.get(id).slides[index].src;
    // Focus on the output or score here. The viewer keeps the original frame and full screen.
    const highlights={
      'prompts-4':{width:1600,rect:[128,124,453,294]},
      'prompts-5':{width:1600,rect:[883,407,599,293]},
      'contexte-0':{width:509,rect:[17,410,421,299]},
      'api-0':{width:1280,rect:[482,292,315,259]},
    };
    const frame=highlights[id+'-'+index] || framing(src,true);
    const ratio=frame ? frame.rect[2]/frame.rect[3] : 1.6;
    picture.dataset.gallery=id;
    picture.dataset.start=index;
    picture.setAttribute('aria-label','' + siteText("Agrandir la capture ·") + ' '+label);
    picture.innerHTML=`<span class="view-image" style="--ratio:${ratio}">${previewImage(src,'',false,frame)}</span><i>${expandIcon}</i>`;
    description.innerHTML=`<strong>${heading}</strong><span>${text}</span>`;
    typeset(description);
  }
  choices.forEach((button,i)=>button.onclick=()=>selectView(i));
  selectView(0);
}
const inlineShots = {
  source:['api',0,siteText("La bibliothèque de Kronn permet de connecter un service ou d’ajouter une API personnalisée.")],
  travail:['publier',0,siteText("L’onglet Git indique la branche active du dépôt. Ici, le projet « acme-blog » utilise la branche main.")],
  diagnostic:['demarrage',0,siteText("L’avertissement désigne la commande à vérifier, ici « size_guard ».")],
  parcours:['decider',0,siteText("Le saut de l’étape 5 à l’étape 9 évite la revue. Le retour en pointillé ramène à la lecture de la demande de fusion.")],
  mesure:['historique',0,siteText("Le journal du workflow « Ma Todo — faite » montre le résultat de chaque étape.")],
  controle:['acces',0,siteText("Kronn aide à examiner les outils exposés par un serveur MCP avant de les confier à un agent.")],
  detection:['poste',0,siteText("Kronn indique les agents en ligne de commande disponibles sur cette machine.")],
  discussion:['contexte',0,siteText("Codex reproduit le bug. Claude corrige le filtre, puis Codex vérifie que le ticket fermé a disparu."),'media/compactHD.png'],
  plan:['planifier',0,siteText("Le plan regroupe les trois tâches du projet et leur état d’avancement.")],
  tableau:['artifact',0,siteText("La tâche « Filtrer les tickets ouverts » est en cours. La coche verte lance le workflow qui la termine.")],
  audit:['audit',0,siteText("Avant l’audit, remplissez le briefing du projet pour expliquer à l’agent ce qu’il doit vérifier.")],
  flux:['decider',1,siteText("Sous la revue principale, trois variantes testent d’autres réglages ou modèles. Vous choisissez les avis à fusionner.")],
  relais:['quota',1,siteText("Ici, le modèle local de dernier recours ne prend pas en charge les outils MCP.")],
  projet:['projet',1,siteText("Kronn a repéré une modification locale sur la branche main du projet.")],
  rapport:['artifact',4,siteText("Un même workflow actualise les prévisions météo de Lyon et les titres de la presse.")],
  comparaison:['variantes',0,siteText("Sur la même tâche, comparez le temps et les tokens consommés par Claude Code et Qwen.")],
  video:['images',3,siteText("Une image du premier clip sert de point de départ au suivant. Dans la vidéo, le lion se transforme en dragon.")],
};
for (const fig of document.querySelectorAll('figure[data-shot]')) {
  const [id,index,caption,alternate]=inlineShots[fig.dataset.shot];
  const {slides,title}=galleries.get(id);
  const src=alternate || slides[index].src;
  const label=siteText("Agrandir la capture");
  fig.innerHTML = `<button type="button" class="capture" data-gallery="${id}" data-start="${index}" aria-haspopup="dialog" aria-label="${label} · ${slides.length} ${siteText("images ·")} ${title}">
    ${previewImage(src,caption)}
    <strong>${expandIcon} ${label} · ${slides.length} ${siteText("images")}</strong></button><figcaption>${caption}</figcaption>`;
  typeset(fig);
}

for (const details of document.querySelectorAll('.faq details')) {
  const {slides} = galleries.get(details.id);
  const title = '' + siteText("Voir les") + ' '+slides.length+' ' + siteText("images") + '';
  details.insertAdjacentHTML('beforeend',`<button type="button" class="view-topic text" aria-haspopup="dialog" data-gallery="${details.id}">${icon('image')} ${title}</button>`);
}

const clean = s => s.normalize('NFD').replace(/\p{M}/gu,'').toLowerCase().replace(/[^\p{L}\p{N}]+/gu,' ').trim();
const entries = [...galleries.values()];
for (const item of entries) {
  item.terms = clean([sections[item.group],item.id,item.title,summaries[item.id],item.action,item.answer,item.keywords].join(' '));
}
function setupSearch() {
  const panel=document.createElement('dialog');
  panel.className='finder';
  panel.setAttribute('aria-label',siteText("Rechercher sur le site"));
  panel.innerHTML=`<form method="dialog">${icon('search')}<input type="search" autofocus placeholder="${siteText("Rechercher dans Kronn")}" aria-label="${siteText("Rechercher dans Kronn")}">
    <button type="button" aria-label="${siteText("Fermer la recherche")}">×</button></form>
    <p role="status"></p><div class="matches"></div>`;
  document.body.append(panel);
  const links=panel.querySelector('.matches'), input=panel.querySelector('input');
  const pages=[
    ['suivi.html#economies',siteText("Comparer la consommation de tokens"),siteText("économies cache contexte mesures temps Jira")],
    ['media/col/index.html','Les Feux du col',siteText("jeu 3d prompt agents opus astra qwen course")],
    ['installer.html#choisir',siteText("Installer Kronn"),siteText("docker bureau serveur")],
    ['index.html#prompt-autocode',siteText("Créer mon workflow d’autocode"),siteText("ticket agent Claude")],
    ['installer.html#libre',siteText("Suivre le projet open source"),siteText("github licence agpl versions historique")],
  ].map(([href,title,tags])=>({href:sitePage(href),title,terms:clean(title+' '+tags)}));
  const results=[...pages,...entries];
  function update(){
    const words=clean(input.value).split(/\s+/);
    const matches=results.filter(item=>words.every(word=>item.terms.includes(word)));
    links.replaceChildren(...matches.map(item=>{
      const a=document.createElement('a');
      a.href=item.href;
      a.innerHTML=`<span>${item.title}</span><small>${sections[item.group]||siteText("Guide")}</small>`;
      a.onclick=()=>{
        panel.close();
        if(a.href===location.href) reveal();
      };
      return a;
    }));
    links.scrollTop=0;
    panel.querySelector('p').textContent=matches.length?matches.length+(matches.length===1?' ' + siteText("résultat") + '':' ' + siteText("résultats") + ''):siteText("Aucun résultat. Essayez « workflow » ou « Ollama ».");
  }
  input.oninput=update;
  panel.querySelector('button').onclick=()=>panel.close();
  panel.querySelector('form').onsubmit=e=>{e.preventDefault(); links.firstElementChild?.click()};
  panel.onkeydown=e=>{
    if(!['ArrowDown','ArrowUp'].includes(e.key))return;
    e.preventDefault();
    const list=[input,...links.children], n=list.length;
    list[(list.indexOf(e.target)+(e.key==='ArrowDown'?1:-1)+n)%n].focus();
  };
  $('#open-search').onclick=()=>{
    if($('#nav').classList.contains('open')) $('#menu').click();
    input.value=''; update(); panel.showModal();
  };
  document.addEventListener('keydown',e=>{
    if((e.metaKey||e.ctrlKey)&&e.key.toLowerCase()==='k'&&!$('dialog[open]')){
      e.preventDefault();$('#open-search').click();
    }
  });
}
setupSearch();
function buildDirectory() {
  const search = $('#search'), selector = $('#group'), filters = $('#groups'), clear = $('#clear');
  const labels = {all:siteText("Aperçu"),agents:siteText("Agents"),automatiser:siteText("Workflows"),suivi:siteText("Observabilité"),connexions:siteText("Connexions"),reprise:siteText("Reprise"),installer:siteText("Installation")};
  const groups = Object.entries(labels);
  const showAll = $('#show-all');
  let expanded = false;
  filters.innerHTML = groups.map(([key,label])=>`<button data-group="${key}">${label}</button>`).join('');
  selector.innerHTML = groups.map(([key,label])=>`<option value="${key}">${key==='all'?siteText("Tous les thèmes"):label}</option>`).join('');
  function card(feature) {
    const {id,title,slides,href} = feature;
    const label=slides.length+' ' + siteText("images") + '';
    return `<article class="feature-card">
      <button type="button" data-gallery="${id}" aria-haspopup="dialog" aria-label="${siteText("Voir les")} · ${title} · ${label}">
        ${previewImage(slides[0].src,'',true)}<span class="image-count">${expandIcon} ${label}</span>
      </button>
      <a href="${href}"><h3>${title}</h3><p>${summaries[id]}</p>${icon('arrow')}</a>
    </article>`;
  }
  function filter() {
    const words = clean(search.value).split(/\s+/);
    const all = selector.value==='all';
    filters.querySelectorAll('button').forEach(button=>{
      button.setAttribute('aria-pressed',String(button.dataset.group===selector.value));
      if(button.dataset.group==='all') button.textContent = expanded || search.value ? siteText("Tout") : labels.all;
    });
    let count = 0;
    $('#results').innerHTML = Object.entries(sections).map(([group,label])=>{
      if(!all && selector.value!==group) return '';
      const found = entries.filter(entry=>entry.group===group && words.every(word=>entry.terms.includes(word)));
      if(!found.length) return '';
      count+=found.length;
      const more = all && !search.value && !expanded && found.length>3;
      return `<section class="collection">
        <div class="collection-title"><h2>${label}</h2>${more?`<button data-only="${group}">${siteText("Tout voir (")}${found.length}) ${icon('arrow')}</button>`:''}</div>
        <div class="feature-grid">${(more?found.slice(0,3):found).map(card).join('')}</div>
      </section>`;
    }).join('');
    typeset($('#results'));
    clear.hidden = all && !search.value;
    showAll.hidden = !clear.hidden;
    showAll.textContent = expanded ? siteText("Revenir à l’aperçu") : '' + siteText("Afficher les") + ' '+entries.length+' ' + siteText("fonctions") + '';
    const visible = $('#results').querySelectorAll('article').length;
    $('#count').textContent = count
      ? (visible<count ? visible+' ' + siteText("fonctions sur") + ' '+count : count+(count===1?' ' + siteText("fonction") + '':' ' + siteText("fonctions") + ''))
      : siteText("Aucun résultat pour cette recherche.");
  }
  showAll.onclick = ()=>{
    expanded = !expanded;
    filter();
  };
  function choose(key) {
    expanded=false;
    selector.value=key;
    filter();
    if ($('.filterbar').getBoundingClientRect().top<=1) $('.filterbar').scrollIntoView();
  }
  search.addEventListener('input',()=>choose(selector.value));
  filters.onclick = e=>{if(e.target.dataset.group) choose(e.target.dataset.group);};
  selector.onchange = ()=>choose(selector.value);
  clear.onclick = ()=>{search.value='';choose('all');search.focus({preventScroll:true});};
  $('#results').onclick = e=>{
    const button=e.target.closest('[data-only]');
    if (!button) return;
    choose(button.dataset.only);
    $('.filterbar').scrollIntoView();
    $('#results [data-gallery]').focus({preventScroll:true});
  };
  filter();
  window.addEventListener('pageshow',event=>{if (!event.persisted) filter();});
}
if ($('#search')) buildDirectory();


if(page==='index') galleries.set('col',{id:'col',title:'Les Feux du col',href:sitePage('media/col/index.html'),slides:[
  {kind:'Claude Code · xhigh',src:'media/col/opus4.webp',caption:siteText("Opus · La route, les montagnes et les sapins utilisent des textures générées en local avec ComfyUI.")},
  {kind:'Codex · max',src:'media/col/astra4.webp',caption:siteText("Astra · Le panorama et le grain du bitume viennent de ComfyUI. Le jeu calcule les reflets en temps réel.")},
  {kind:'Ollama',src:'media/col/qwen4.webp',caption:siteText("Qwen 4 · Le même prompt dans Ollama. Le jeu dessine le décor en Canvas 2D. Voici le résultat sans retouche.")},
]});
const viewer = document.createElement('dialog');
viewer.className='viewer';
viewer.setAttribute('aria-labelledby','viewer-title');
viewer.innerHTML = `<div class="viewer-head">
  <h2 id="viewer-title"></h2>
  <button class="detail">${siteText("Vue entière")}</button>
  <button class="zoom" aria-label="${siteText("Agrandir l’image")}" aria-pressed="false">${icon('search')}<span>${siteText("Zoom")}</span></button>
  <button class="dismiss" aria-label="${siteText("Fermer la visionneuse")}" autofocus>×</button>
</div>
<div class="viewport"><div class="picture"><img draggable="false" alt=""><span class="focus-box" aria-hidden="true"></span></div></div>
<div class="viewer-foot">
  <div class="controls">
    <button class="previous" aria-label="${siteText("Image précédente")}">${icon('arrow')}</button>
    <div class="dots"></div>
    <button class="next" aria-label="${siteText("Image suivante")}">${icon('arrow')}</button>
  </div>
  <div aria-live="polite" aria-atomic="true" class="description">
    <strong></strong><p></p>
  </div>
  <a class="text">${siteText("Lire l’explication")} ${icon('arrow')}</a>
</div>`;
document.body.appendChild(viewer);
const inside = selector=>viewer.querySelector(selector);
const viewport=inside('.viewport'), picture=inside('img'), zoom=inside('.zoom');
const previous=inside('.previous'), nextSlide=inside('.next'), dots=inside('.dots');
const detail=inside('.detail'), mat=inside('.picture');
const compactSources={'media/tickets.png':'media/compactHD.png','media/dix.png':'media/tenZoom.png'};
let active, current, opener, start, returnY, whole=false;
let guide=false;
function fitPicture() {
  if (!viewer.open || !picture.naturalWidth || !picture.complete) return;
  const frame=framing(picture.getAttribute('src'),viewport.clientWidth<630);
  const width=frame?.width || picture.naturalWidth;
  const height=width*picture.naturalHeight/picture.naturalWidth;
  const zoomed=viewport.classList.contains('zoomed');
  const full=[0,0,width,height];
  const focus=!whole && frame ? frame.rect : full;
  const [x,y,w,h]=zoomed ? full : focus;
  const density=picture.naturalWidth/width;
  const fit=Math.min((viewport.clientWidth-12)/focus[2],(viewport.clientHeight-12)/focus[3],density);
  const scale=zoomed ? Math.max(fit*1.4,Math.min(density,1.8),1.2) : fit;
  mat.style.width=w*scale+'px';
  mat.style.height=h*scale+'px';
  picture.style.width=width*scale+'px';
  picture.style.left=-x*scale+'px';
  picture.style.top=-y*scale+'px';
  const box=inside('.focus-box');
  if (zoomed) {guide=false;picture.getAnimations().forEach(a=>a.cancel());box.getAnimations().forEach(a=>a.cancel())}
  if (!guide || !frame || !matchMedia('(prefers-reduced-motion: no-preference)').matches) return;
  guide=false;
  const [fx,fy,fw,fh]=frame.rect;
  if (whole) {
    Object.assign(box.style,{left:fx*scale+'px',top:fy*scale+'px',width:fw*scale+'px',height:fh*scale+'px'});
    box.animate([{opacity:1},{opacity:1,offset:.7},{opacity:0}],{duration:1800});
  } else {
    box.getAnimations().forEach(a=>a.cancel());
    const ratio=Math.min((viewport.clientWidth-12)/width,(viewport.clientHeight-12)/height,density)/scale;
    picture.style.transformOrigin=(fx+fw/2)*scale+'px '+(fy+fh/2)*scale+'px';
    picture.animate([{transform:'scale('+Math.min(.94,Math.max(.75,ratio))+')'},{transform:'scale(1)'}],{duration:340,easing:'ease-out'});
  }
}
picture.addEventListener('load',fitPicture);
new ResizeObserver(fitPicture).observe(viewport);
function setZoom(on,point) {
  const box=picture.getBoundingClientRect(), view=viewport.getBoundingClientRect();
  const anchor=(value,offset,length)=>Math.min(1,Math.max(0,(value-offset)/length));
  const x=anchor(point?.clientX ?? view.left+view.width/2,box.left,box.width);
  const y=anchor(point?.clientY ?? view.top+view.height/2,box.top,box.height);
  viewport.classList.toggle('zoomed',on);
  zoom.setAttribute('aria-pressed',String(on));
  zoom.setAttribute('aria-label',on?siteText("Réduire l’image"):siteText("Agrandir l’image"));
  zoom.querySelector('span').textContent=on?siteText("Réduire"):siteText("Zoom");
  detail.textContent=whole?siteText("Détail"):siteText("Vue entière");
  fitPicture();
  if (on) {
    viewport.scrollLeft=x*mat.offsetWidth-viewport.clientWidth/2;
    viewport.scrollTop=y*mat.offsetHeight-viewport.clientHeight/2;
  } else viewport.scrollTo(0,0);
}
detail.onclick=()=>{
  whole=!whole; guide=true;
  setZoom(false);
};
function show(index) {
  if (index<0 || index>=active.slides.length) return;
  current=index;
  if(active.id==='col') inside('a').href=active.href+'#'+['opus4','astra4','qwen4'][index];
  const slide=active.slides[index], size=active.slides.length;
  whole=false;
  const src=source(active,slide);
  const file=viewport.clientWidth<630 ? (compactSources[src] || src) : src;
  detail.hidden=!framing(file);
  guide=!!framing(file);
  inside('.focus-box').getAnimations().forEach(a=>a.cancel());
  picture.src=file;
  setZoom(false);
  picture.alt=slide.caption;
  inside('.description strong').textContent=slide.kind+(size>1?' · '+(index+1)+' ' + siteText("sur") + ' '+size:'');
  inside('.description p').textContent=slide.caption;
  typeset(inside('.description'));
  inside('.controls').hidden=size===1;
  previous.disabled=index===0;
  nextSlide.disabled=index===size-1;
  [...dots.children].forEach((btn,i)=>btn.setAttribute('aria-current',String(i===index)));
  if (size>1 && document.activeElement===document.body) inside('.dismiss').focus({preventScroll:true});
}
function openSeries(button,index=Number(button.dataset.start||0)) {
  opener=button;
  returnY=window.scrollY;
  active=galleries.get(button.dataset.gallery);
  inside('h2').textContent=active.title;
  inside('a').href=active.href;
  inside('a').innerHTML=(active.id==='col'?siteText("Jouer à cette version"):siteText("Lire l’explication"))+' '+icon('arrow');
  inside('a').hidden=!!button.closest('.faq');
  dots.innerHTML=active.slides.map((slide,i)=>`<button aria-label="${siteText("Image")} ${i+1} · ${slide.kind}" data-index="${i}"></button>`).join('');
  viewer.showModal();
  show(index);
  inside('.dismiss').focus({preventScroll:true});
}
function closeSeries() {
  if (!viewer.open) return;
  viewer.close();
  opener.focus({preventScroll:true});
  window.scrollTo(0,returnY);
}
function dismiss() {
  if (history.state?.gallery) history.back();
  else closeSeries();
}
document.addEventListener('click',event=>{
  const button=event.target.closest('button[data-gallery]');
  if (!button) return;
  history.pushState({gallery:button.dataset.gallery,start:button.dataset.start},'');
  openSeries(button);
});
window.addEventListener('popstate',event=>{
  if (!event.state?.gallery) closeSeries();
  else if (!viewer.open) {
    const button=[...document.querySelectorAll('button[data-gallery]')].find(el=>
      !el.closest('[inert]') &&
      el.dataset.gallery===event.state.gallery && el.dataset.start===event.state.start);
    if(button) openSeries(button);
  }
});
viewer.addEventListener('cancel',e=>{e.preventDefault();dismiss();});
viewer.addEventListener('click',e=>{
  if (e.target===viewer) {
    const r=viewer.getBoundingClientRect();
    if(e.clientX<r.left || e.clientX>r.right || e.clientY<r.top || e.clientY>r.bottom) dismiss();
  }
});
inside('.dismiss').onclick=dismiss;
inside('a').onclick=e=>{
  if (e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  const url=e.currentTarget.href;
  closeSeries();
  location.replace(url);
};
previous.onclick=()=>show(current-1);
nextSlide.onclick=()=>show(current+1);
dots.onclick=e=>{if(e.target.dataset.index!==undefined) show(Number(e.target.dataset.index));};
viewer.addEventListener('keydown',e=>{
  if(e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
  const target={ArrowLeft:current-1,ArrowRight:current+1,Home:0,End:active.slides.length-1}[e.key];
  if (target!==undefined) {e.preventDefault();show(target);}
});
zoom.onclick=()=>setZoom(!viewport.classList.contains('zoomed'));
viewport.addEventListener('pointerdown',e=>{
  if (!e.isPrimary || e.button!==0) {start=null;return;}
  start={x:e.clientX,y:e.clientY,left:viewport.scrollLeft,top:viewport.scrollTop};
  viewport.setPointerCapture(e.pointerId);
});
viewport.addEventListener('pointermove',e=>{
  if(!start || !viewport.classList.contains('zoomed')) return;
  viewport.scrollLeft=start.left+start.x-e.clientX;
  viewport.scrollTop=start.top+start.y-e.clientY;
});
viewport.addEventListener('pointercancel',()=>start=null);
viewport.addEventListener('pointerup',e=>{
  if(!start) return;
  const dx=e.clientX-start.x,dy=e.clientY-start.y;
  start=null;
  if (Math.hypot(dx,dy)<6) setZoom(!viewport.classList.contains('zoomed'),e);
  else if(!viewport.classList.contains('zoomed') && Math.abs(dx)>50 && Math.abs(dx)>1.5*Math.abs(dy)) show(current+(dx<0?1:-1));
});
