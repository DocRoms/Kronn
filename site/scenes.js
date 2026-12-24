(function(){
  const shell=document.querySelector('.walkthrough');
  if(!shell) return;
  const logo='<img class="flow-mark" src="favicon.svg" alt="" width="42" height="42">';
  const tick=icon('check');
  const flag=(state,label)=>`<span class="flag ${state}">${label}</span>`;
  const stamp=(symbol,style='')=>`<i class="stamp ${style}">${icon(symbol)}</i>`;
  const messages=[
    ['Codex',siteText("J’ai reproduit le défaut. Le ticket nº 17 est fermé, mais il apparaît encore.")],
    ['Claude Code',siteText("J’ai corrigé le filtre côté API. Codex, peux-tu vérifier le résultat ?")],
    ['Codex',siteText("Le test passe. Il ne reste que les deux tickets ouverts.")]
  ];
  const examples={
    agents:{
      title:siteText("Le filtre des tickets"),
      steps:[
        [siteText("Discussion partagée"),siteText("Codex reproduit le problème et transmet son diagnostic à Claude.")],
        [siteText("Correction de l’API"),siteText("Claude demande une vérification dans la même discussion.")],
        [siteText("Vérification du résultat"),siteText("Codex reprend le test avec les données qui ont révélé le défaut.")],
        [siteText("Plan de travail mis à jour"),siteText("La correction est vérifiée. Le prochain agent retrouve le résultat dans la tâche.")]
      ],
      render:n=>`<div class="exchange">
        ${messages.map(([agent,copy],i)=>`<div class="bubble ${i===1?'claude':''} ${n<i?'waiting':n===i?'live':''}">
          <strong>${agent}</strong><span>${n<i?(i===1?siteText("En attente du diagnostic"):siteText("Vérification à venir")):copy}</span></div>`).join('')}
        <div class="task-strip">${stamp('check','mint')}<b>${siteText("Vérifier le filtre")}</b>${flag(n===3?'ok':'',n===3?siteText("Terminée"):siteText("En cours"))}</div>
      </div>`
    },
    automatiser:{
      title:siteText("Bannière de la newsletter"),
      steps:[
        [siteText("Arrivée d’un fichier"),siteText("Le workflow lit les dimensions de l’image dans le dossier surveillé.")],
        [siteText("Contrôle du format"),siteText("La bannière est trop grande. Une règle déclenche la correction.")],
        [siteText("Correction automatique"),siteText("Une commande locale redimensionne l’image et la renvoie au contrôle.")],
        [siteText("Second passage"),siteText("Le fichier respecte les dimensions prévues. La branche de publication s’ouvre.")],
        [siteText("Bannière prête"),siteText("L’image rejoint la newsletter. Toutes les étapes de cet exemple se passent d’IA.")]
      ],
      render:n=>`<div class="image-flow">
        <div class="art-file"><div class="landscape"></div><div><b>banniere.png</b><span>${n<3?'2 400 × 1 260':'1 200 × 630'} px</span></div></div>
        <div class="pipe"></div>
        <div class="decision">${stamp('branch')}<b>${siteText("Format 1 200 × 630 px")}</b>${flag(n<1?'':n<3?'hot':'ok',n<1?siteText("Vérifier"):n<3?siteText("Non"):siteText("Oui"))}</div>
        <div class="forks">
          <div class="${n===1||n===2?'current-path':''}"><span>${siteText("Non")}</span><b>${icon('image')} ${siteText("Redimensionner")}</b><small>${n===2?siteText("Retour au contrôle ↑"):n>2?siteText("1 correction"):siteText("1 retour max.")}</small></div>
          <div class="${n>2?'current-path good-path':''}"><span>${siteText("Oui")}</span><b>${icon('report')} ${siteText("Insérer")}</b><small>${n===4?siteText("Newsletter prête"):siteText("Dans la newsletter")}</small></div>
        </div></div>`
    },
    suivi:{
      title:siteText("Traduction · 3 variantes"),
      steps:[
        [siteText("Même texte, quatre lectures"),siteText("La version en service continue d’alimenter le workflow. Trois prompts sont testés en parallèle.")],
        [siteText("Premiers résultats"),siteText("Chaque traduction est relue. Les barres comptent les textes acceptés sans retouche.")],
        [siteText("Dix textes comparés"),siteText("La version 3 arrive en tête sur cet échantillon. Relisez les réponses avant de décider.")],
        [siteText("À vous de choisir"),siteText("Vous pouvez garder la version actuelle ou appliquer celle qui a donné les meilleurs résultats.")]
      ],
      render:n=>{
        const count=[1,5,10,10][n];
        const values=[[1,1,1,0],[3,4,5,3],[7,8,9,6]][Math.min(n,2)];
        return `<div class="experiment">
          <div class="chart-heading"><b>${siteText("Traductions validées")}</b><span>${count} texte${count>1?'s':''}</span></div>
          ${values.map((v,i)=>`<div class="score-row ${i===2 && n>=2?'winner':''}"><span>${i?siteText("Prompt v")+(i+1):siteText("Actuel · v1")}</span><div><i style="width:${10*v}%"></i></div><b>${v}/${count}</b></div>`).join('')}
          <div class="pick">${n<3?flag('',n===2?siteText("Comparaison terminée"):siteText("Essai en cours")):'<button type="button" class="btn" data-promote>' + siteText("Adopter la v3 dans la démo") + '</button>'}</div>
        </div>`
      }
    },
    connexions:{
      title:siteText("Votre trajet du matin"),
      steps:[
        [siteText("Trois sources à 7 h 30"),siteText("Un appel API récupère les départs, un autre lit la météo et une commande consulte votre agenda.")],
        [siteText("Collecte en parallèle"),siteText("Chaque réponse apporte une information au tableau de bord.")],
        [siteText("Calcul du trajet"),siteText("Une règle sélectionne le prochain train qui vous permet d’arriver avant le rendez-vous.")],
        [siteText("Votre départ en un coup d’œil"),siteText("L’interface personnalisée, un Artifact, réunit l’itinéraire et la météo. Aucune synthèse IA nécessaire.")]
      ],
      render:n=>`<div class="commute">
        <div class="feeds">${[['plug',siteText("Trains"),siteText("8 h 12")],['chart',siteText("Météo"),siteText("12 °C")],['terminal',siteText("Agenda"),siteText("9 h 00")]].map(([key,title,value])=>`<div>${stamp(key)}<b>${title}</b><span>${n?value:key==='terminal'?'CLI':'API'}</span></div>`).join('')}</div>
        <div class="junction">${logo}</div>
        <div class="trip ${n>=2?'ready':''}">
          <div><small>${n===3?siteText("Trajet conseillé"):siteText("Prochain départ")}</small><strong>${n>=2?siteText("8 h 12"):'— —'}</strong></div>
          <div>${n>=2?'<b>' + siteText("Arrivée à 8 h 46") + '</b><span>' + siteText("14 min avant le rendez-vous") + '</span>':'<b>' + siteText("Correspondances") + '</b><span>' + siteText("Calcul du trajet…") + '</span>'}</div>
        </div></div>`
    },
    reprise:{
      title:siteText("Synthèse de presse"),
      steps:[
        [siteText("Un quota atteint"),siteText("Le premier agent ne peut plus répondre. La chaîne de repli est configurée pour cette étape.")],
        [siteText("Premier repli"),siteText("Kronn transmet la même consigne à Kimi via OpenCode.")],
        [siteText("Relais local"),siteText("Kimi est également indisponible. Qwen 4 prend la suite sur votre machine avec Ollama.")],
        [siteText("La synthèse est prête"),siteText("Le workflow reprend à l’étape suivante. Le journal indique le modèle qui a produit la synthèse.")]
      ],
      render:n=>`<div class="rescue">
        ${[['Haiku','Claude Code'],['Kimi','OpenCode'],['Qwen 4',siteText("Ollama · local")]].map(([agent,provider],i)=>{
          const state=i===0?'hot':n<i?'':i===1&&n>1?'hot':n===3?'ok':'active';
          return `<div class="rescue-node ${state}">${stamp(i===2?'desktop':'chat')}<div><b>${agent}</b><small>${provider}</small></div>${flag(state,!i?siteText("Quota atteint"):n<i?siteText("En attente"):state==='hot'?siteText("Indisponible"):state==='ok'?siteText("Terminé"):siteText("En cours"))}</div>`
        }).join('')}
        <div class="rescue-result">${n===3?tick:icon('report')} ${n===3?siteText("Synthèse transmise"):siteText("Étape suivante en attente")}</div>
      </div>`
    }
  };
  const scene=examples[page];
  const count=scene.steps.length;
  const reduced=matchMedia('(prefers-reduced-motion: reduce)');
  const shots=document.createElement('div');
  shots.id='tour-captures';
  shots.hidden=true;
  shots.append(...shell.childNodes);
  shell.setAttribute('aria-label',scene.title+' ' + siteText("et captures de Kronn") + '');
  shell.innerHTML=`<div class="tour-mode" role="group" aria-label="${siteText("Mode de présentation")}">
    <button aria-pressed="true" aria-controls="tour-example">${siteText("Simulation")}</button>
    <button aria-pressed="false" aria-controls="tour-captures">${siteText("Dans Kronn")}</button>
  </div>
  <div id="tour-example">
    <div class="tour-body">
      <div class="topic-line">${logo}<strong>${scene.title}</strong></div>
      <div class="stage"></div>
    </div>
    <div class="tour-controls"><button class="toggle" type="button"></button>
      ${scene.steps.map(([title],i)=>`<button data-index="${i}" aria-label="${siteText("Étape")} ${i+1} · ${title}"><i></i></button>`).join('')}
      <span></span>
    </div>
    <div class="explanation" aria-live="off"><strong></strong><span></span></div>
  </div>`;
  shell.append(shots);
  const el=sel=>shell.querySelector(sel);
  const [animation,captures]=shell.querySelectorAll('.tour-mode button');
  const stage=el('.stage'), play=el('.toggle'), note=el('.explanation');
  const timeline=[...shell.querySelectorAll('[data-index]')];
  let step=0,running=!reduced.matches,visible=false,clock;
  function sync(){
    const finished=step===count-1;
    const canPlay=running && visible && shots.hidden && !document.hidden && !document.querySelector('dialog[open]');
    shell.classList.toggle('playing',canPlay);
    play.setAttribute('aria-label',finished?siteText("Rejouer la simulation"):running?siteText("Mettre en pause"):siteText("Lire la simulation"));
    play.innerHTML=finished?icon('refresh'):`<svg aria-hidden="true" viewBox="0 0 20 20" width="17" height="17" fill="currentColor"><path d="${running?'M4 3h4v14H4zM12 3h4v14h-4z':'M5 2l13 8-13 8z'}"/></svg>`;
    if(!clock || clock.playState==='finished') return;
    if(canPlay) clock.play();else clock.pause();
  }
  function show(n){
    clock?.cancel();
    step=n;
    if(step===count-1) running=false;
    stage.innerHTML=scene.render(step);
    stage.dataset.step=step;
    note.querySelector('strong').textContent=scene.steps[n][0];
    note.querySelector('span').textContent=scene.steps[n][1];
    typeset(note);
    el('.tour-controls span').textContent=(n+1)+' / '+count;
    timeline.forEach((b,i)=>{
      b.setAttribute('aria-current',String(i===step));
      b.classList.toggle('complete',i<step || (step===i && step===count-1));
    });
    clock=null;
    if(step<count-1){
      clock=timeline[n].firstChild.animate([{transform:'scaleX(0)'},{transform:'scaleX(1)'}],{duration:3800,fill:'both'});
      clock.onfinish=()=>{if(step===n && running) show(n+1)};
    }
    sync();
  }
  function manual(i){
    running=false;
    note.setAttribute('aria-live','polite');
    show(i);
  }
  function mode(real){
    shots.hidden=!real;
    el('#tour-example').hidden=real;
    animation.setAttribute('aria-pressed',String(!real));
    captures.setAttribute('aria-pressed',String(real));
    sync();
  }
  animation.onclick=()=>mode(false);
  captures.onclick=()=>mode(true);
  play.onclick=()=>{
    running=!running;
    note.setAttribute('aria-live',running?'off':'polite');
    if(step===count-1) show(0);else sync();
  };
  timeline.forEach((b,i)=>{
    b.onclick=()=>manual(i);
    b.onkeydown=e=>{
      if(!['ArrowLeft','ArrowRight'].includes(e.key))return;
      e.preventDefault();
      const next=Math.max(0,Math.min(count-1,i+(e.key==='ArrowRight'?1:-1)));
      manual(next);
      timeline[next].focus();
    };
  });
  stage.onclick=e=>{
    if(!e.target.closest('[data-promote]'))return;
    el('.pick').innerHTML=flag('ok',siteText("Version 3 sélectionnée"));
    note.setAttribute('aria-live','polite');
    note.querySelector('strong').textContent=siteText("Version 3 adoptée pour cette étape");
    note.querySelector('span').textContent=siteText("Les autres workflows conservent leurs réglages. Cette simulation ne modifie aucun projet.");
    play.focus({preventScroll:true});
  };
  new IntersectionObserver(([entry])=>{visible=entry.intersectionRatio>=.2;sync()},{threshold:.2}).observe(shell);
  new MutationObserver(sync).observe(document.body,{subtree:true,attributes:true,attributeFilter:['open']});
  document.addEventListener('visibilitychange',sync);
  reduced.addEventListener('change',()=>{running=false;sync()});
  show(0);
})();
