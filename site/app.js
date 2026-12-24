const page = document.body.dataset.page;
const repo = 'https://github.com/DocRoms/Kronn';
const $ = selector => document.querySelector(selector);
const paths = {
  pencil: 'M15 5l4 4M4 20l5-1L21 7a2.8 2.8 0 0 0-4-4L5 15z',
  copy: 'M8 8h12v13H8zM15 5V3H4v13h1',
  expand: 'M4 10V4h6m4 0h6v6m0 4v6h-6m-4 0H4v-6',
  arrow: 'M4 12h16m-6-6 6 6-6 6',
  external: 'M5 19 19 5M6 5h13v13',
  download: 'M12 3v13m-5-5 5 5 5-5M4 17v4h16v-4',
  chat: 'M5 4h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H9l-6 4V6q0-2 2-2ZM8 9h8m-8 4h5',
  git: 'M6 3a3 3 0 1 1 0 6 3 3 0 1 1 0-6Zm0 6v7m0 0a3 3 0 1 1 0 6 3 3 0 1 1 0-6Zm12-1a3 3 0 1 1 0 6 3 3 0 1 1 0-6Zm0 0v-4q0-5-5-5h-1m3-3-3 3 3 3',
  branch: 'M3 3h7v7H3zM14 14h7v7h-7zM6 10v5q0 3 3 3h5',
  chart: 'M4 4v16h16M9 15v-4m5 4V5m5 10V9',
  plug: 'm14 7 4-4m-1 7 4-4m-10 0 7 7M12 7l-4 4a3.5 3.5 0 0 0 5 5l4-4M9 16l-5 5',
  search: 'M10 3a7 7 0 1 1 0 14 7 7 0 1 1 0-14Zm5 12 6 6',
  close: 'M6 6l12 12M18 6 6 18',
  menu: 'M4 6h16M4 12h16M4 18h16',
  refresh: 'M3 4v6h6M3 10a9 9 0 1 1 1 7',
  check: 'm4 12 5 5L20 6',
  terminal: 'm4 5 7 7-7 7m9-1h7',
  code: 'm7 6-6 6 6 6m10-12 6 6-6 6M14 3l-4 18',
  report: 'M5 3h14v18H5zM9 8h6m-6 4h6m-6 4h4',
  image: 'M3 3h18v18H3zM3 17l5-5 4 4 4-6 5 7M8 7v1',
  desktop: 'M2 4h20v13H2zm10 13v4m-5 0h10',
  server: 'M3 4h18v6H3zM3 14h18v6H3zM7 7h1m-1 10h1',
  alert: 'M12 5v9m0 4v1',
  person: 'M12 3a4 4 0 1 1 0 8 4 4 0 1 1 0-8ZM4 21a8 7 0 1 1 16 0',
};
const icon = id => `<svg aria-hidden="true" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="${paths[id]}"/></svg>`;
const brand = `<a class="brand" href="${sitePage('index.html')}"><img width="38" height="38" src="favicon.svg" alt="">Kronn</a>`;
const menuItems = {agents:siteText("Agents"),automatiser:siteText("Workflows"),suivi:siteText("Observabilité"),connexions:siteText("Connexions")};
const navLink = (name,label=sections[name]) => `<a href="${sitePage(name+'.html')}" ${page === name ? 'aria-current="page"' : ''}>${label}</a>`;
const productLinks = Object.entries(menuItems).map(([name,label])=>navLink(name,label)).join('');
const installAction = page==='index' || page==='installer'
  ? `<a id="show-install" href="${page==='index'?'#prompt-docker':'#installation'}" aria-label="${siteText("Installer Kronn")}">${icon('terminal')}<span>${siteText("Installer")}</span></a>`
  : `<button id="show-install" aria-haspopup="dialog" aria-label="${siteText("Installer Kronn")}">${icon('terminal')}<span>${siteText("Installer")}</span></button>`;
$('header').id = 'haut';
$('header').innerHTML = `<div class="wrap head">${brand}
  <nav id="nav" aria-label="${siteText("Navigation principale")}">${productLinks}${navLink('fonctions',siteText("Toutes les fonctions"))}</nav>
  <div class="tools">
    <button id="open-search" title="${siteText("Rechercher sur le site")}" aria-haspopup="dialog" aria-keyshortcuts="Control+k Meta+k"><span class="finder-label">${siteText("Rechercher sur le site")} </span>${icon('search')}<kbd>${/Mac|iPhone|iPad/.test(navigator.platform)?'⌘ K':'Ctrl K'}</kbd></button>
    ${navLink('fonctions',siteText("Toutes les fonctions"))}
    ${installAction}
    <button id="menu" class="icon" aria-expanded="false" aria-controls="nav" aria-label="${siteText("Menu")}">${icon('menu')}</button>
  </div></div>`;
function setupInstallPrompt(){
  const inline = $('#installation');
  const dialog = inline ? null : document.createElement('dialog');
  const card = inline || dialog;
  if (dialog) {
    dialog.className='install-dialog';
    dialog.setAttribute('aria-labelledby','prompt-title');
    document.body.append(dialog);
    $('#show-install').onclick=()=>dialog.showModal();
  }
  const prompts=[
    {id:'docker',title:siteText("Installer avec Docker"),short:'Docker',
      text:`Hey <b>@codex</b>${siteText(", aide-moi à installer Kronn pas à pas avec Docker.")}
<span>${repo}</span>

${siteText("Pour chaque workflow ou processus évoqué dans nos échanges, liste tout ce que Kronn pourrait améliorer. Commence par ce qui me ferait gagner le plus de temps.\n\nQuels appels à l’IA remplacer par des scripts ou des appels API déterministes pour économiser le plus de tokens ? Comment simplifier ma stack pour partager et réutiliser nos workflows et Artifacts en équipe ?")}`},
    {id:'autocode',title:siteText("Créer mon autocode"),short:siteText("Autocode"),
      text:`Hey <b>@claude</b>${siteText(", prépare mon workflow d’autocode dans Kronn.")}
<span>${repo}</span>

${siteText("Commence par la doc de Kronn. Si tu as accès à son serveur MCP, consulte tool_manual({tool: \"workflow-architect\"}) et vérifie les outils disponibles.\n\nIdentifie mon outil de suivi des tickets et vérifie si une connexion ou une API existe déjà. Sinon, dis-moi si ça vaut la peine d’en créer une.\n\nDans mon dépôt, repère les conventions de branche, les commandes de test, les règles de revue et les skills disponibles. Résume-moi comment on traite un ticket aujourd’hui, puis demande-moi ce qui te manque ou ce que je voudrais changer.\n\nCrée un Artifact Kronn où je peux choisir un ticket et suivre automatiquement son avancement, les tests et la revue. Prévois aussi une sélection automatique par tag. On choisira le tag ensemble.\n\nPrépare un brouillon du workflow. À la sélection d’un ticket, confie-le à un agent. S’il a besoin d’un arbitrage, qu’il me pose la question dans Kronn et attende ma réponse. Sinon, qu’il commence directement à coder.\n\nLance les tests, puis fais relire le code par un autre agent. Si les tests échouent ou si la revue demande des changements, renvoie les résultats à l’agent pour correction. Relance les tests et la revue après chaque correction. Limite ces retours à 3 au total. Si le problème persiste, arrête la boucle et montre-moi ce qui bloque.\n\nTeste le brouillon sur un ticket d’exemple, y compris le cas où la revue échoue. Montre-moi le résultat. Avant d’activer le workflow, demande-moi quelles étapes je veux valider. Garde la validation finale pour moi.")}`},
    {id:'veille',title:siteText("Créer ma veille tech"),short:siteText("Veille tech"),
      text:`Hey <b>@ollama</b>${siteText(", aide-moi à créer ma veille tech dans Kronn.")}
<span>${repo}</span>

${siteText("À partir de nos échanges et des dépendances de mes projets, propose les sujets à suivre. Fais-moi confirmer les sources et la fréquence.\n\nPrépare un workflow qui élimine les doublons sans IA et alimente un tableau de bord. Pour chaque nouveauté, indique la source, le projet concerné et ce que je devrais vérifier.")}`},
  ];
  const input = text=>`<div class="prompt-input" contenteditable="plaintext-only" role="textbox" aria-label="${siteText("Prompt à personnaliser")}" aria-multiline="true" spellcheck="false">${text}</div>`;
  const tabs=page==='index';
  const content=tabs
    ? `<div class="prompt-tabs" role="tablist" aria-label="${siteText("Choisir un prompt pour démarrer avec Kronn")}">
        ${prompts.map(({id,title,short})=>`<button type="button" role="tab" id="tab-${id}" aria-controls="prompt-${id}"><span>${title}</span><span>${short}</span></button>`).join('')}
      </div>
      <div class="prompt-panels">${prompts.map(({id,text})=>`<div id="prompt-${id}" class="prompt-message" role="tabpanel" aria-labelledby="tab-${id}" >${input(text)}</div>`).join('')}</div>`
    : `<div class="prompt-bar">
        <strong id="prompt-title">${icon('terminal')} ${prompts[0].title}</strong>
        ${dialog?'<button class="icon" aria-label="' + siteText("Fermer") + '">×</button>':''}
      </div>
      <div class="prompt-message">${input(prompts[0].text)}</div>`;
  card.innerHTML=`<div class="prompt-card">
    ${content}
    <div class="copy-row">
      <button type="button" class="edit-prompt">${icon('pencil')} ${siteText("Modifier")}</button>
      ${tabs?'<button type="button" class="edit-prompt" id="read-prompt" aria-controls="prompt-autocode" aria-expanded="false" hidden>' + siteText("Tout lire") + '</button>':''}
      <span role="status"></span>
      <button type="button" class="btn" id="copy-prompt">${icon('copy')} ${siteText("Copier le prompt")}</button>
    </div>
  </div>`;
  if(dialog){
    dialog.querySelector('.icon').onclick=()=>dialog.close();
    dialog.insertAdjacentHTML('beforeend','<a class="plain-install" href="' + sitePage('installer.html#choisir') + '">' + siteText("Téléchargements et guide Docker") + '</a>');
  }
  const messages=[...card.querySelectorAll('.prompt-message')];
  const status=card.querySelector('[role="status"]');
  const copy=$('#copy-prompt');
  let active=0, pending=false, timer;
  const fields=messages.map(panel=>panel.querySelector('.prompt-input'));
  const edit=card.querySelector('.edit-prompt');
  function clearFeedback(){
    clearTimeout(timer);
    status.textContent='';
    copy.disabled=!fields[active].textContent.trim();
  }
  if(!fields[0].isContentEditable) edit.remove();
  else edit.onclick=()=>fields[active].focus();
  for(const field of fields) field.addEventListener('input',clearFeedback);
  if(tabs) {
    const buttons=[...card.querySelectorAll('[role=tab]')];
    const read=$('#read-prompt');
    function expandPrompt(expanded){
      read.setAttribute('aria-expanded',String(expanded));
      read.textContent=expanded?siteText("Réduire"):siteText("Tout lire");
      $('#prompt-autocode').classList.toggle('expanded',expanded);
    }
    read.onclick=()=>{
      const expanded=read.getAttribute('aria-expanded')==='true';
      expandPrompt(!expanded);
      card.scrollIntoView({block:'start'});
    };
    function changeTab(index){
      active=index;
      read.hidden=prompts[index].id!=='autocode';
      expandPrompt(false);
      buttons.forEach((button,i)=>{
        button.tabIndex=i===index?0:-1;
        button.setAttribute('aria-selected',String(i===index));
        messages[i].inert=i!==index;
      });
      clearFeedback();
    }
    buttons.forEach((button,i)=>{
      button.onclick=()=>changeTab(i);
      button.onkeydown=event=>{
        const count=buttons.length;
        const to={ArrowLeft:(i+count-1)%count,ArrowRight:(i+1)%count,Home:0,End:count-1}[event.key];
        if(to===undefined) return;
        event.preventDefault();
        changeTab(to);
        buttons[to].focus();
      };
    });
    changeTab(0);
  }
  copy.onclick=async()=>{
    if(pending) return;
    const message=messages[active],field=fields[active];
    const value=field.innerText;
    pending=true;
    clearTimeout(timer);
    let copied=false;
    try {
      await navigator.clipboard.writeText(value);
      copied=true;
    } catch {
      if(message.inert || field.innerText!==value) return;
      const selection=window.getSelection();
      selection.selectAllChildren(field);
      try { copied=document.execCommand('copy'); } catch { /* Leave the text selected. */ }
      if(copied) selection.removeAllRanges();
    } finally {
      pending=false;
    }
    if(message.inert || field.innerText!==value) return;
    status.textContent=copied?siteText("Prompt copié."):siteText("Copiez le texte sélectionné.");
    if(copied) timer=setTimeout(()=>{status.textContent='';},4000);
  };
}
setupInstallPrompt();
const menuButton = $('#menu'), mainNav = $('#nav');
function setMenu(open) {
  menuButton.setAttribute('aria-expanded', String(open));
  mainNav.classList.toggle('open', open);
  menuButton.innerHTML = icon(open ? 'close' : 'menu');
  if (open) mainNav.querySelector('a').focus({preventScroll:true});
}
menuButton.onclick = () => setMenu(!mainNav.classList.contains('open'));
document.addEventListener('keydown', e => {
  if (e.key === 'Escape' && mainNav.classList.contains('open')) {
    setMenu(false);
    menuButton.focus();
  }
});
function dismissMenu(e) {
  if (mainNav.classList.contains('open') && !mainNav.contains(e.target) && !menuButton.contains(e.target)) setMenu(false);
}
document.addEventListener('focusin', dismissMenu);
document.addEventListener('pointerdown', dismissMenu);
matchMedia('(max-width:940px)').addEventListener('change',()=>setMenu(false));

$('footer').innerHTML = `<div class="wrap bottom">
  <div class="identity">${brand}<a class="source" href="${repo}"><img width="19" height="19" src="media/logos/github.svg" alt="">GitHub ${icon('external')}</a></div>
  <nav aria-label="${siteText("Produit")}"><strong>${siteText("Produit")}</strong>${productLinks}</nav>
  <nav aria-label="${siteText("Découvrir Kronn")}"><strong>${siteText("Découvrir")}</strong>
    ${navLink('fonctions',siteText("Toutes les fonctions"))}<a href="${sitePage('index.html#demos')}">${siteText("Démonstrations")}</a>
    <a href="${sitePage('media/col/index.html')}">Les Feux du col</a>${navLink('reprise',siteText("Reprise sur erreur"))}</nav>
  <nav aria-label="${siteText("Ressources")}"><strong>${siteText("Ressources")}</strong>
    ${navLink('installer',siteText("Installation"))}<a href="${repo}/tree/main/docs">${siteText("Documentation")} ${icon('external')}</a>
    <a href="${repo}/blob/main/CHANGELOG.md">${siteText("Versions")} ${icon('external')}</a></nav>
  <div class="legal"><a href="${sitePage('installer.html#libre')}">${siteText("Open source · AGPL-3.0")}</a><a href="#haut">${siteText("Haut de page")} ${icon('arrow')}</a></div>
</div>`;
document.querySelectorAll('i[data-icon]').forEach(node => node.innerHTML = icon(node.dataset.icon));

if (topics[page]) {
  const heading = {
    agents: siteText("Coordonnez votre équipe"), automatiser: siteText("Configurez vos workflows"),
    suivi: siteText("Analysez vos résultats"), connexions: siteText("Choisissez vos connexions"),
    reprise: siteText("Préparez vos solutions de repli"), installer: siteText("Pour aller plus loin"),
  }[page];
  const onward={
    agents:['automatiser',siteText("Créer un workflow avec un agent")],
    automatiser:['suivi',siteText("Comparer les résultats")],
    suivi:['reprise',siteText("Reprendre après une erreur")],
    connexions:['automatiser',siteText("Relier ces outils dans un workflow")],
    reprise:['fonctions',siteText("Parcourir toutes les fonctions")],
    installer:['agents',siteText("Découvrir le travail à plusieurs agents")],
  }[page];
  $('main').insertAdjacentHTML('beforeend', `<section class="wrap block faq"><div><div class="eyebrow">${siteText("En pratique")}</div><h2>${heading}</h2>
    ${navLink(...onward)}</div>
    <div>${topics[page].map(([id,action,,answer])=>`<details id="${id}"><summary>${action}</summary><p>${answer}</p></details>`).join('')}</div></section>`);
}
function reveal() {
  const target = document.getElementById(location.hash.slice(1));
  if (!target) return;
  if (target.matches('.prompt-panels [role="tabpanel"]')) {
    document.getElementById(target.getAttribute('aria-labelledby')).click();
    if(target.id==='prompt-autocode') $('#read-prompt').click();
    else $('#installation').scrollIntoView();
    return;
  }
  if (target.tagName === 'DETAILS') target.open = true;
  target.scrollIntoView();
}
window.addEventListener('hashchange', reveal);
const line = (symbol,title,info,status='') => `<div class="line ${status}"><i>${icon(symbol)}</i><div><strong>${title}</strong><p>${info}</p></div>${status==='ok'?icon('check'):''}</div>`;
const choice = (dest,label,extra='') => `<button data-next="${dest}" class="btn ${extra}">${label}</button>`;
const next = (dest,label) => choice(dest,label,'secondary');
function demo(id,render,first,initial=first) {
  const box = $('#'+id);
  if (!box) return;
  const panel = box.querySelector('[aria-live]');
  function show(state,focus) {
    panel.innerHTML = render(state);
    if (focus) (panel.querySelector('button') || box.querySelector('[data-reset]')).focus({preventScroll:true});
  }
  box.addEventListener('click',event=>{
    const button = event.target.closest('button');
    if (button) {
      show(button.dataset.next || first,true);
      typeset(box);
    }
  });
  show(initial);
}
demo('replay',state=>{
  const check=line('plug',siteText("Réponse interrompue"),siteText("La requête est partie. Kronn n’a pas reçu le numéro du ticket."),'warn');
  if(state==='check') return '<div class="timeline">'+check
    +'<div class="run-actions">'+choice('found',siteText("Le ticket existe"))+next('missing',siteText("Aucun ticket trouvé"))+'</div></div>';
  return '<div class="timeline">'+check
    +(state==='found'?line('git',siteText("Conserver le ticket existant"),siteText("Relevez son numéro et vérifiez les étapes qui en ont besoin. Rejouer la création risquerait de produire un doublon."),'ok')
      :line('search',siteText("Confirmer le résultat côté GitHub"),siteText("Vérifiez le dépôt, les filtres et les créations récentes. Ne relancez la création qu’après avoir confirmé son échec.")))
    +'</div>';
},'check');
demo('finding',state=>{
  const accepted=state==='intentional';
  const finding=line('report',siteText("Point relevé par l’agent"),siteText("Le rapport paraît même quand le serveur de tests ne répond pas. Les tickets restent visibles."),'warn');
  if (state==='review') return '<div class="timeline">'+finding
    +'<div class="run-actions">'+choice('intentional',siteText("C’est un choix de l’équipe"))+next('issue',siteText("C’est une anomalie"))+'</div></div>';
  return '<div class="timeline">'+finding
    +(accepted?line('person',siteText("Décision de l’équipe"),siteText("Le support a besoin des tickets dès 9 h, même si les résultats des tests manquent."))
      +line('report',siteText("Décision documentée"),siteText("Les agents peuvent retrouver la règle avant de proposer de bloquer le rapport."),'ok')
      :line('person',siteText("Anomalie confirmée"),siteText("Le point reste à traiter dans la dette technique du projet. La validation de l’audit ne modifie pas le code.")))
    +'<div class="run-actions">'+next('review',siteText("Revoir la décision"))+'</div></div>';
},'review');
demo('trial',state=>{
  const result=state==='result';
  return '<div class="timeline">'
    +line('code',siteText("Données reçues"),siteText("Le serveur renvoie deux tickets ouverts et un ticket fermé."))
    +line('report',siteText("Skill v1 · Version principale"),result?siteText("« Les trois tickets ont le format attendu. » Le défaut passe inaperçu."):siteText("Vérifier le format de chaque ticket."),result?'warn':'')
    +line('branch',siteText("Skill v2 · Shadow run"),result?siteText("« Le ticket nº 17 est fermé. Le filtre aurait dû l’exclure. »"):siteText("Vérifier aussi que chaque ticket est ouvert."),result?'ok':'')
    +'<div class="run-actions">'+(result?next('setup',siteText("Revoir les consignes")):choice('result',siteText("Comparer les réponses")))+'</div></div>';
},'setup');
demo('board',state=>{
  const started=state==='started';
  return '<div class="timeline">'
    +line('refresh',siteText("Synchronisation avec GitHub"),siteText("Toutes les 15 minutes, sans appel à un modèle."),'ok')
    +line('git',siteText("Ticket nº 42 · Filtre des tickets ouverts"),started?siteText("Le ticket vous est attribué."):siteText("Des tickets fermés apparaissent dans la liste."),started?'ok':'')
    +(started?line('chat',siteText("Codex a démarré le diagnostic"),siteText("La discussion reprend la description du ticket et le lien vers le dépôt."),'current'):'')
    +'<div class="run-actions">'+(started?next('ready',siteText("Recommencer")):choice('started',siteText("Me l’attribuer et lancer Codex")))+'</div></div>';
},'ready');
demo('review',state=>'<div class="timeline">'
  + line('code',siteText("API · Claude Code"),state==='fix'?siteText("L’API renvoie encore un ticket fermé."):siteText("L’API renvoie uniquement les tickets ouverts."),state==='fix'?'warn':'ok')
  + line('desktop',siteText("Interface · Codex"),siteText("Le filtre transmet le bon statut à l’API."),'ok')
  + line('person',state==='done'?siteText("Revue terminée"):siteText("Votre revue"),state==='fix'?siteText("Le test de l’API a échoué."):state==='done'?siteText("Vous pouvez choisir les dépôts à publier. Cette simulation ne modifie aucun dépôt."):siteText("Les tests passent sur les deux dépôts."),state==='done'?'ok':'current')
  + '<div class="run-actions">'+(state==='fix'?choice('pass',siteText("Renvoyer à Claude")):state==='pass'?choice('done',siteText("Valider les deux changements")):next('fix',siteText("Recommencer")))+'</div></div>', 'fix');
demo('draft', state=>{
  if (state==='draft') return '<div class="timeline">'
    +line('chat',siteText("Brouillon de l’agent"),siteText("Désactivé jusqu’à votre accord."))
    +line('plug',siteText("Lire les tickets Jira"),siteText("Garder uniquement les tickets bloquants."))
    +line('terminal',siteText("Consulter les résultats des tests"),siteText("Un script lit le bilan de la nuit."))
    +line('report',siteText("Mettre à jour le tableau"),siteText("Compter les tickets et les échecs chaque matin à 9 h."))
    +'<div class="run-actions">'+choice('ok',siteText("Simuler le rapport de 9 h"))+'</div></div>';
  const blocked=state==='blocked', partial=state==='partial';
  return `<div class="pad"><h3>${blocked?siteText("La mise à jour a échoué"):partial?siteText("Rapport partiel"):siteText("Rapport à jour")}</h3>
    ${blocked?'':`<div class="metrics"><div><strong>3</strong> ${siteText("tickets bloquants")}</div><div><strong>${partial?'—':'2'}</strong> ${siteText("tests en échec")}</div></div>`}
    <p>${blocked?siteText("Jira ne répond pas. Cette source est obligatoire, le tableau précédent reste en place."):partial?siteText("Le serveur de tests ne répond pas. Le tiret indique que le nombre de tests en échec est inconnu. Les tickets Jira restent visibles."):siteText("Les deux sources ont répondu. Le rapport est disponible dans la page de votre projet.")}</p>
    <h4>${siteText("Simuler un autre scénario")}</h4>
    <div class="actions">${[['ok',siteText("Tout fonctionne")],['partial',siteText("Panne du serveur de tests")],['blocked',siteText("Panne de Jira")]].map(([key,title])=>choice(key,title,state===key?'':'secondary')).join('')}</div>
    <details><summary>${siteText("Journal simulé")}</summary><p>${blocked?siteText("ERROR · La collecte a échoué. Publication annulée."):partial?siteText("PARTIAL · Trois tickets comptés. Rapport publié sans les résultats des tests."):siteText("OK · Les deux sources ont répondu. Données comptées et publiées.")}</p></details></div>`;
},'draft',new URLSearchParams(location.search).get('rapport')==='partiel'?'partial':'draft');
const fromFailedTest = new URLSearchParams(location.search).get('test') === 'echec';
let corrections=0,visits=0;
demo('loop',state=>{
  if(state==='start') {
    corrections=visits=0;
    if (fromFailedTest) {
      visits=1;
      state='decide';
    }
  }
  if(state==='fix') {
    if(corrections===2) state='limit';
    else corrections++;
  }
  if(state==='test' && ++visits>10) state='guard';
  $('#counter').textContent = '' + siteText("Retours automatiques :") + ' '+corrections+' ' + siteText("sur 2") + '';
  const ask = choice('manual',siteText("Demander une correction"))+next('stop',siteText("Arrêter"));
  const rerun = choice('test',siteText("Relancer le test"));
  const [title,copy,buttons] = {
    start:[siteText("Le service de tickets ne répond pas"),siteText("Après une erreur 503, Kronn attend avant de réessayer. Choisissez la réponse du service au second essai."),choice('test',siteText("Le ticket est disponible"))+next('offline',siteText("Nouvelle erreur 503"))],
    offline:[siteText("Le ticket reste inaccessible"),siteText("Après deux essais, ce scénario s’arrête sans modifier le code.")],
    test:[siteText("Le test vérifie le filtre"),siteText("Choisissez ce que renvoie le script de test. Le workflow peut valider le filtre ou demander un diagnostic."),choice('decide',siteText("Un ticket fermé apparaît"))+next('pass',siteText("Seuls les tickets ouverts apparaissent"))],
    decide:[siteText("Le test du filtre a échoué"),siteText("Le modèle analyse le journal du test. Choisissez son diagnostic pour voir quelle branche le workflow emprunte."),choice('fix',siteText("Erreur dans le code"))+next('env',siteText("Panne externe"))+next('unsure',siteText("Diagnostic incertain"))],
    fix:[siteText("Retour au code"),siteText("Claude reçoit le résultat du test et corrige la condition qui laissait passer les tickets fermés."),rerun],
    env:[siteText("Le service de test est en panne"),siteText("Le workflow vous passe la main. Après le rétablissement du service, vous pouvez refaire le test sans toucher au code."),rerun+next('stop',siteText("Arrêter"))],
    unsure:[siteText("L’agent a besoin de votre avis"),siteText("La confiance est trop faible. Vous pouvez lui demander de vérifier le statut transmis à l’API."),ask],
    manual:[siteText("Votre demande est transmise"),siteText("L’agent applique votre correction. Votre demande ne compte pas comme un retour automatique."),rerun],
    limit:[siteText("La décision vous revient"),siteText("Après deux retours automatiques, la règle passe à la validation humaine. Vous pouvez encore demander une correction."),ask],
    pass:[siteText("Le test du filtre est passé"),siteText("L’API renvoie uniquement les tickets ouverts. Après relecture, validez-vous la correction ?"),choice('done',siteText("Oui, je valide"))+next('manual',siteText("Demander une correction"))],
    stop:[siteText("Vous avez arrêté le workflow"),siteText("La livraison reste en attente.")],
    done:[siteText("Vous avez validé la correction"),siteText("La simulation s’arrête ici. Aucun fichier ne sera publié.")],
    guard:[siteText("La limite de sécurité est atteinte"),siteText("Après dix passages par les tests, le workflow s’arrête pour éviter de tourner en boucle.")],
  }[state];
  return `<div class="pad" data-state="${state}"><h3>${title}</h3><p>${copy}</p><div class="actions">${buttons||next('start',siteText("Recommencer"))}</div></div>`;
},'start');

function switcher(selector,defaults,render) {
  const list = [...document.querySelectorAll(selector+' button')];
  if (!list.length) return;
  list.forEach((b,i)=>b.onclick=()=>{
    list.forEach(other=>other.setAttribute('aria-pressed',String(other===b)));
    render(i);
    typeset(b.closest('.window'));
  });
  list[defaults].click();
}
switcher('.records',0,i=>{
  $('#reading').textContent = [
    siteText("Claude Code exécute la version principale. Le coût déclaré est de 0,11 $. Les trois autres essais servent ici à la comparaison."),
    siteText("Qwen tourne en local avec Ollama. Il met plus de six minutes à produire le jeu. Vous pouvez examiner le résultat avant de décider si ce délai vous convient."),
    siteText("Codex a produit un jeu. Le coût de cet essai reste inconnu. Pour juger la qualité, il faut encore vérifier que le jeu fonctionne."),
    siteText("OpenCode s’arrête au bout de trois secondes sans produire de jeu. Sa durée est la plus courte, mais l’essai a échoué."),
  ][i];
});
switcher('#modes',0,i=>{
  const [key,writer,reviewer,image,video,copy] = [
    ['local','Clef Flash 9B',siteText("Qwen 4 si besoin"),'ComfyUI','ComfyUI',siteText("Clef lit votre consigne. Si elle manque de détails, Qwen 4 la complète. Ollama héberge les deux modèles. Pour travailler hors ligne, installez aussi les modèles et les extensions de ComfyUI et utilisez uniquement des ressources locales.")],
    ['hybrid','Claude Code','Ollama','ComfyUI','OpenRouter',siteText("Claude Code prépare le texte. Ollama fait créer l’image en local par ComfyUI, puis envoie cette image au service vidéo distant.")],
    ['cloud','Claude Code','Codex',siteText("LiteLLM ou OpenRouter"),'OpenRouter',siteText("Claude Code utilise les outils de création de Kronn. Ils transmettent la demande et les références visuelles, comme le logo du projet, aux services en ligne configurés.")],
  ][i];
  const steps = key==='local' ? [siteText("Analyser la demande"),siteText("Préciser le prompt")] : [siteText("Rédiger la consigne"),siteText("Vérifier la charte")];
  $('#recipe').innerHTML = `<dl>${[...steps,siteText("Créer l’image"),siteText("Animer l’image")].map((step,n)=>`<div><dt>${step}</dt><dd>${[writer,reviewer,image,video][n]}</dd></div>`).join('')}</dl>
    <p>${copy}</p><a class="text" href="${repo}/blob/main/docs/examples/design-system-first-visual.${key}.json">${key==='local'?siteText("Voir un autre exemple local"):siteText("Voir le workflow à importer")} ${icon('external')}</a>`;
});
// Keep French punctuation and the end of each sentence together.
function typeset(root) {
  if (siteLanguage !== 'fr') return;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) {
    const node = walker.currentNode;
    if (!node.data.trim() || node.parentElement.closest('script,style,code,svg,.prompt-message')) continue;
    const source = node.parentElement.closest('h1,h2,h3,summary') ? node.data.replace(/(\p{L})-(?=\p{L})/gu,'$1‑') : node.data;
    const spaced = source.replace(/ (?=[?!:»%])/g,'\u00a0').replace(/(\d) (?=h\b|min\b|s\b|\$|\d{3}\b)/g,'$1\u00a0').replace(/« /g,'«\u00a0');
    const text = node.parentElement.closest('p,summary,h1,h2,h3,blockquote,figcaption,.lead,.text,button')
      ? spaced.replace(/([^\s]{1,14}) ([^ ]{1,15})$/u, (m,a,b) => m.length <= 21 ? a+'\u00a0'+b : m)
      : spaced;
    if(node.data!==text) node.data=text;
  }
}
typeset(document.body);

document.fonts.ready.then(reveal);

switcher('#providers',0,i=>{
  // A and D medians in docs/research/token-economics-ab-2026-08-12.json.
  const values=i===0 ? [[75880,7876],[10506,6862]] : [[50254,5253],[13635,5010]];
  const format=n=>n.toLocaleString(document.documentElement.lang);
  const reduction=(1-values[1][0]/values[0][0]).toLocaleString(document.documentElement.lang,{style:'percent',maximumFractionDigits:2});
  $('#bench-readout').innerHTML=values.map(([tokens,ms],j)=>
    `<div><b>${j?siteText("Contexte ciblé"):siteText("Historique complet")}</b>
      <span>${format(tokens)} ${siteText("tokens ·")} ${format(ms/1000)} s</span>
      <div class="meter"><i style="width:${tokens/values[0][0]*100}%"></i></div></div>`
  ).join('')+`<strong>${reduction} ${siteText("de tokens échangés en moins")}</strong>`;
});
