// Poster crops use source pixels. Chapter coordinates centre a paused frame on the action.
const library = 'screenshots/kronn-';
const films = {
  veille: {
    title:siteText("Créer un bot à partir d’une discussion"), seconds:36, file:'media/brief', poster:'brief.jpg',
    crop:[0,0,1280,800],
    intro:siteText("Un agent vous aide à créer le bot. À l’heure choisie, Kronn trie vos flux RSS, actualise votre tableau de bord (un Artifact) et vous envoie les titres par e-mail."),
    execution:{rules:siteText("4 étapes déterministes"),tokens:siteText("0 token par exécution")},
    note:siteText("Le workflow est programmé à 8 h. Pour cette démo, on le lance à la main avec des articles fictifs et une boîte de test locale. La discussion avec Claude a été préparée."),
    preview:sitePage('media/brief.html'),
    steps:[[0,siteText("Créer son propre bot"),528,393],[3.5,siteText("La demande à Claude"),632,446],[13,siteText("Les 4 étapes sans IA"),908,488],[18.5,siteText("La nouvelle édition"),458,467],[23.5,siteText("L’heure d’envoi"),615,302],[27.75,siteText("L’e-mail reçu"),600,394]],
  },
  presse: {
    title:siteText("Créer un workflow avec une IA 100 % locale"), seconds:15, file:library+'page-vivante', poster:'page-vivante.jpg',
    crop:[408,327,283,185],
    execution:{rules:siteText("3 étapes sans IA"),model:siteText("1 avec Ollama")},
    intro:siteText("Kronn récupère la météo et les titres du jour en ligne. Ollama rédige la synthèse sur votre machine. Les trois autres étapes s’exécutent sans IA et le tableau de bord se met à jour."),
    steps:[[0,siteText("Les quatre étapes"),866,244],[3.5,siteText("La synthèse avec Ollama"),857,267],[7.5,siteText("Le tableau de bord à jour"),742,370]],
  },
  agent: {
    title:siteText("Changer de modèle en un clic sans modifier le reste du workflow"), seconds:11, file:library+'step-agent-swap', poster:'step-agent-swap.jpg',
    crop:[797,314,126,78],
    intro:siteText("Pour résumer les articles, passez de Claude Code à un modèle local avec Ollama. Le prompt, les données reçues et le format du résumé restent les mêmes."),
    steps:[[0,siteText("Repérer l’étape de synthèse"),870,267],[4,siteText("Choisir le modèle local"),889,382]],
  },
  tableau: {
    title:siteText("Piloter vos workflows depuis vos propres interfaces"), seconds:17, file:'media/tableau', poster:'todo.png',
    crop:[667,300,275,167],
    execution:{rules:siteText("2 étapes sans IA"),tokens:siteText("0 token")},
    intro:siteText("Dans « Ma Todo », cochez une tâche et confirmez. Le journal montre les deux étapes qui la mettent à jour sans faire appel à un modèle."),
    steps:[[0,siteText("Terminer la tâche"),827,442],[6,siteText("Vérifier son statut"),558,133],[11.3,siteText("Lire le journal"),623,597],[14.5,siteText("Revoir le tableau"),1015,380]],
  },
  recherche: {
    title:siteText("Reprendre le fil d’un projet en quelques secondes"), seconds:13, file:'media/recherche', poster:'found.png',
    crop:[10,109,241,146],
    intro:siteText("Le numéro du ticket suffit pour retrouver la correction de Claude et la vérification de Codex. Les messages ont été préparés pour la démo."),
    steps:[[0,siteText("Chercher le ticket nº 17"),163,170],[4,siteText("Lire les résultats"),175,371],[8,siteText("Rouvrir la discussion"),709,458]],
  },
  comparaison: {
    title:siteText("Comparer plusieurs modèles sur un même prompt"), seconds:24, file:library+'comparaison-flux', poster:'comparaison-flux.jpg',
    crop:[971,338,205,124],
    intro:siteText("Ollama, Claude Code et OpenCode traduisent le même texte. Consultez leurs réponses côte à côte, puis les notes et les explications du modèle qui les évalue."),
    steps:[[0,siteText("Ouvrir la comparaison"),271,263],[6,siteText("Lire les traductions"),563,355],[13.5,siteText("Examiner le classement"),944,424]],
  },
  medias: {
    title:siteText("Créer une vidéo plan par plan"), seconds:30, file:library+'media-generation', poster:'media-generation.jpg',
    crop:[469,237,480,291],
    intro:siteText("Sélectionnez une image de la vidéo du lion et utilisez-la comme point de départ pour le clip suivant."),
    steps:[[0,siteText("Décrire la scène"),819,145],[6,siteText("Lire la vidéo"),746,400],[13.5,siteText("Réutiliser une image"),660,407],[22.5,siteText("Voir le second clip"),746,400],[25.3,siteText("Retrouver les médias"),1031,358]],
  },
};
const playIcon = '<svg aria-hidden="true" width="18" height="18" viewBox="0 0 20 20" fill="currentColor"><path d="M5 2.8v14.4L17 10z"/></svg>';
function executionSummary(film) {
  if(!film.execution) return '';
  const {rules,model,tokens}=film.execution;
  return `<span class="execution"><span>${rules}</span> <span class="${model?'model':'tokens'}">${model || tokens}</span></span>`;
}
function filmCard(key,featured) {
  const film=films[key];
  const {title,seconds,poster,crop:[x,y,w,h]}=film;
  const frame=`<span class="still" style="aspect-ratio:${w}/${h}"><img src="media/${poster}" width="1280" height="800" loading="lazy" alt=""
      style="width:${1280*100/w}%;left:-${x*100/w}%;top:-${y*100/h}%"></span>`;
  if(featured) return `<button type="button" class="film-cover" data-watch="${key}" aria-describedby="featured-title">
      ${frame}
      <span class="play-demo"><i>${playIcon}</i>${siteText("Voir la démo")} <small>${seconds} s</small></span>
    </button>`;
  return `<button type="button" data-watch="${key}">${frame}<span><strong>${title}</strong>${executionSummary(film)}</span><small>${seconds} s</small><i>${playIcon}</i></button>`;
}
for (const list of document.querySelectorAll('[data-films]')) {
  const featured=list.classList.contains('films');
  if(featured){
    const film=films[list.dataset.films];
    const intro=list.querySelector('.film-intro');
    intro.textContent=film.intro;
    intro.insertAdjacentHTML('afterend',executionSummary(film));
    typeset(intro);
  }
  list.insertAdjacentHTML('beforeend',list.dataset.films.split(' ').map(key=>filmCard(key,featured)).join(''));
}
for (const button of document.querySelectorAll('[data-watch]')) {
  const film = films[button.dataset.watch];
  button.setAttribute('aria-haspopup','dialog');
  button.setAttribute('aria-description',siteText("Lire la vidéo"));
  if (!button.closest('[data-films]')) {
    button.innerHTML = `${playIcon}<span>${button.dataset.label || film.title}</span><small>${film.seconds} s</small>`;
  }
  typeset(button);
  button.onclick = ()=>playFilm(film);
}
function playFilm(film) {
  const {title,file,poster,intro,steps,note,preview}=film;
  const panel = document.createElement('dialog');
  panel.className='cinema';
  panel.setAttribute('aria-labelledby','film-title');
  panel.innerHTML = `<div class="viewer-head"><h2 id="film-title">${title}</h2>
    <button class="icon" autofocus aria-label="${siteText("Fermer la vidéo")}">×</button></div>
    <div class="film-frame">
    <video lang="fr" controls playsinline preload="none" poster="media/${poster}" aria-label="${title}" aria-describedby="film-summary">
      <source src="${file}.mp4" type="video/mp4">
      <source src="${file}.webm" type="video/webm">
    </video>
    </div>
    <div class="film-tools">
      <span class="film-position"></span>
      <button type="button" class="film-zoom" aria-pressed="false">${icon('search')}<span>${siteText("Agrandir l’image")}</span></button>
    </div>
    <div class="film-info">
      ${executionSummary(film)}
      <p id="film-summary">${note || intro}${siteLanguage==='fr'?'':' '+siteText('Interface en français.')}</p>
      ${preview ? `<a class="film-preview" href="${preview}" target="_blank" rel="noopener">${siteText("Explorer l’Artifact et lire l’e-mail ↗")}</a>` : ''}
      <div class="film-chapters" role="group" aria-label="${siteText("Chapitres de la vidéo")}">${steps.map(([t,label])=>
        `<button><small>0:${String(Math.floor(t)).padStart(2,'0')}</small>${label}</button>`).join('')}</div>
    </div>`;
  document.body.append(panel);
  const video = panel.querySelector('video');
  const chapters = panel.querySelectorAll('.film-chapters button');
  const frame=panel.querySelector('.film-frame');
  const zoomButton=panel.querySelector('.film-zoom');
  zoomButton.disabled=true;
  video.addEventListener('loadeddata',()=>{zoomButton.disabled=false;},{once:true});
  const position=panel.querySelector('.film-position');
  let current=-1, resume=false;
  const highlight = ()=>{
    const index = steps.findLastIndex(([time])=>time<=video.currentTime);
    if(index===current) return;
    current=index;
    if(!frame.classList.contains('magnified')) position.textContent=steps[index][1];
    chapters.forEach((b,i)=>b.setAttribute('aria-current',String(i===current)));
  };
  const play = ()=>video.play().catch(()=>{}); // Native controls remain usable if playback needs a second gesture.
  // A paused frame can be read at full source resolution without losing the playhead.
  function inspectFrame(on){
    frame.classList.toggle('magnified',on);
    zoomButton.setAttribute('aria-pressed',String(on));
    zoomButton.querySelector('span').textContent=on?siteText("Retour à la vidéo"):siteText("Agrandir l’image");
    video.controls=!on;
    if(on){
      resume=!video.paused;
      video.pause();
      frame.tabIndex=0;
      frame.setAttribute('aria-label',siteText("Image en pause. Utilisez les flèches pour vous déplacer."));
      frame.setAttribute('role','region');
      position.textContent=siteText("Image en pause · Faites défiler pour explorer");
      const [,,x,y]=steps[current];
      frame.scrollTo(x*video.offsetWidth/1280-frame.clientWidth/2,y*video.offsetHeight/800-frame.clientHeight/2);
    }else{
      frame.removeAttribute('tabindex');
      frame.removeAttribute('aria-label');
      frame.removeAttribute('role');
      position.textContent=steps[current][1];
      frame.scrollTo(0,0);
    }
  }
  let drag;
  frame.addEventListener('pointerdown',event=>{
    if(event.pointerType!=='mouse' || event.button!==0 || !frame.classList.contains('magnified')) return;
    frame.setPointerCapture(event.pointerId);
    drag={x:event.clientX+frame.scrollLeft,y:event.clientY+frame.scrollTop};
  });
  frame.addEventListener('pointermove',event=>{
    if(drag) frame.scrollTo(drag.x-event.clientX,drag.y-event.clientY);
  });
  frame.addEventListener('lostpointercapture',()=>drag=null);
  zoomButton.onclick=()=>{
    const on=!frame.classList.contains('magnified');
    inspectFrame(on);
    if(!on && resume) play();
  };
  chapters.forEach((button,i)=>button.onclick=()=>{
    if(frame.classList.contains('magnified')) inspectFrame(false);
    video.currentTime = steps[i][0];
    highlight();
    play();
  });
  panel.querySelector('.film-preview')?.addEventListener('click',()=>video.pause());
  video.ontimeupdate = highlight;
  panel.querySelector('.icon').onclick = ()=>panel.close();
  panel.onclick = event=>{
    if(event.target!==panel) return;
    const rect=panel.getBoundingClientRect();
    if(event.clientX<rect.left || event.clientX>rect.right || event.clientY<rect.top || event.clientY>rect.bottom) panel.close();
  };
  panel.onclose = ()=>{
    video.pause();
    panel.remove();
  };
  typeset(panel);
  panel.showModal();
  highlight();
  play();
}
