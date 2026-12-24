// Keep the chosen example in place while the visitor reads, zooms or watches the recording.
const carousel = document.querySelector('.specimen');
const selectors = [...carousel.querySelectorAll('.scene-nav [aria-controls]')];
const scenes = selectors.map(button=>document.getElementById(button.getAttribute('aria-controls')));
const rotation=carousel.querySelector('.rotation');
const motion=matchMedia('(prefers-reduced-motion: reduce)');
const progress=carousel.querySelector('.time-track span').animate(
  [{transform:'scaleX(0)'},{transform:'scaleX(1)'}],
  {duration:8000,fill:'both'}
);
progress.pause();
let automatic=false, inView=false, resumeOnLeave=false;
let selectedScene=0;

// The visible bar is the only clock. Background tabs and offscreen scenes
// suspend the same animation without overriding an explicit pause.
function syncProgress(){
  if(automatic && inView && !document.hidden && !document.querySelector('dialog[open]')) progress.play();
  else progress.pause();
}
function setAutomatic(on,temporary=false){
  automatic=on;
  resumeOnLeave=temporary;
  rotation.classList.toggle('paused',!on);
  rotation.setAttribute('aria-label',on?siteText("Mettre le carrousel en pause"):siteText("Démarrer le carrousel"));
  syncProgress();
}
function selectScene(index, focus=false) {
  selectedScene = (index+scenes.length)%scenes.length;
  scenes.forEach((scene,i)=>{
    const selected = i===selectedScene;
    scene.inert = !selected;
    selectors[i].setAttribute('aria-pressed',String(selected));
  });
  progress.currentTime=0;
  syncProgress();
  if (focus) selectors[selectedScene].focus({preventScroll:true});
  if(location.hash.startsWith('#scene-') && location.hash!=='#'+scenes[selectedScene].id) {
    history.replaceState(history.state,'','#'+scenes[selectedScene].id);
  }
}
function choose(index,focus=false){
  if(automatic) setAutomatic(false);
  selectScene(index,focus);
}
function openSceneFromLink(){
  const index=scenes.findIndex(scene=>'#'+scene.id===location.hash);
  if(index>=0) {
    if(automatic) setAutomatic(false,true);
    selectScene(index);
  }
}
progress.onfinish=()=>{
  if(automatic && progress.playState==='finished') selectScene(selectedScene+1);
};
rotation.onclick=()=>setAutomatic(!automatic);
// A mouse selection holds the example until the pointer leaves the carousel.
// Touch, keyboard navigation and a deliberate pause have no such exit signal.
carousel.addEventListener('pointerdown',event=>{
  if(event.target.closest('button:not(.rotation)')) {
    const temporary=event.pointerType==='mouse' && (automatic || resumeOnLeave);
    setAutomatic(false,temporary);
  }
});
carousel.addEventListener('pointerleave',event=>{
  if(event.pointerType==='mouse' && resumeOnLeave && !document.querySelector('dialog[open]')) {
    setAutomatic(true);
  }
});
carousel.addEventListener('focusin',event=>{
  if(event.target!==rotation && event.target.matches(':focus-visible')) setAutomatic(false);
});
carousel.addEventListener('click',event=>{
  if(!event.target.closest('.rotation') && event.detail===0) setAutomatic(false);
},true);
new IntersectionObserver(([entry])=>{
  inView=entry.isIntersecting;
  syncProgress();
}).observe(carousel);
document.addEventListener('visibilitychange',syncProgress);
document.addEventListener('toggle',event=>{
  if(event.target.matches('dialog[open]')) syncProgress();
},true);
// Catch close before a video dialog removes itself and loses its queued toggle.
document.addEventListener('close',event=>{
  if(!event.target.matches('dialog')) return;
  if(resumeOnLeave && !carousel.matches(':hover') && !document.querySelector('dialog[open]')) setAutomatic(true);
  else syncProgress();
},true);
motion.addEventListener('change',()=>{if(motion.matches) setAutomatic(false);});
setAutomatic(!motion.matches);
openSceneFromLink();
window.addEventListener('hashchange',openSceneFromLink);
selectors.forEach((button,i)=>button.onclick=()=>choose(i));
for (const button of carousel.querySelectorAll('[data-move]')) {
  button.onclick=()=>choose(selectedScene+Number(button.dataset.move),true);
}
for (const button of carousel.querySelectorAll('[data-film]')) {
  button.onclick=()=>playFilm(films[button.dataset.film]);
}
// Switch between the two outcomes of the local triage step in the demo.
const workflow=carousel.querySelector('#scene-workflow');
const flow=workflow.querySelector('.workflow-demo');
const choices=flow.querySelectorAll('.route-choice button');
const rule=workflow.querySelector('.rule-link');
for(const choice of choices) {
  choice.onclick=()=>{
    const path=choice.dataset.path;
    flow.dataset.path=path;
    choices.forEach(button=>button.setAttribute('aria-pressed',String(choice===button)));
    workflow.querySelectorAll('figcaption span[data-path]').forEach(span=>
      span.setAttribute('aria-hidden',String(span.dataset.path!==path)));
    rule.dataset.start=path==='code'?'3':'2';
    rule.textContent=path==='code'?siteText("Voir la boucle"):siteText("Voir la condition");
  };
}
carousel.addEventListener('keydown',event=>{
  if(event.altKey || event.ctrlKey || event.metaKey) return;
  if(['ArrowRight','ArrowLeft','Home','End'].includes(event.key)) setAutomatic(false);
  if(event.target.closest('.route-choice')) {
    if(['ArrowRight','ArrowLeft','Home','End'].includes(event.key)) {
      event.preventDefault();
      const target=event.key==='Home'?choices[0]:event.key==='End'?choices[1]:
        [...choices].find(button=>button!==event.target);
      target.focus({preventScroll:true});
      target.click();
    }
    return;
  }
  const target={ArrowLeft:selectedScene-1, ArrowRight:selectedScene+1, Home:0, End:scenes.length-1}[event.key];
  if(typeof target!=='number') return;
  event.preventDefault();
  choose(target,true);
});
let touchOrigin;
carousel.addEventListener('touchstart',event=>{
  touchOrigin=event.touches.length===1 ? event.touches[0] : null;
},{passive:true});
carousel.addEventListener('touchcancel',()=>{touchOrigin=null;});
carousel.addEventListener('touchend',event=>{
  if(!touchOrigin) return;
  const dx=event.changedTouches[0].clientX-touchOrigin.clientX;
  const dy=event.changedTouches[0].clientY-touchOrigin.clientY;
  touchOrigin=null;
  if(Math.abs(dx)>45 && Math.abs(dx)>1.5*Math.abs(dy)) {
    if(event.cancelable) event.preventDefault();
    setAutomatic(false);
    choose(selectedScene+(dx<0?1:-1));
  }
},{passive:false});

// Move the same editor so a change of orientation keeps edits and the selected tab.
const mobileIntro=matchMedia('(max-width:820px)');
function placePrompts(){
  const editor=document.querySelector('#installation');
  if(mobileIntro.matches) document.querySelector('#demos .films').after(editor);
  else document.querySelector('.opening').append(editor);
}
mobileIntro.addEventListener('change',placePrompts);
placePrompts();

const shadowViews=document.querySelectorAll('#daily .views button');
for (const button of shadowViews) {
  button.onclick=()=>{
    for (const view of shadowViews) {
      const active=view===button;
      view.setAttribute('aria-pressed',String(active));
      document.getElementById(view.getAttribute('aria-controls')).hidden=!active;
    }
  };
}

const handoff=document.querySelector('.handoff');
const advance=handoff.querySelector('.handoff-step button');
const shareSteps=[
  [advance.querySelector('span').textContent,handoff.querySelector('p').textContent],
  [siteText("Configurer et activer"),siteText("Les jeux de données sont vides. Léa vérifie les dépendances et renseigne ses accès.")],
  [siteText("Rejouer"),siteText("Léa active les workflows. Dès la première exécution, ses articles s’affichent dans Le Brief.")],
];
advance.onclick=()=>{
  const stage=(Number(handoff.dataset.stage)+1)%shareSteps.length;
  handoff.dataset.stage=stage;
  const preview=handoff.querySelector('.preview-brief button');
  preview.hidden=stage===1;
  preview.dataset.start=stage===2?'2':'1';
  const image=preview.querySelector('img');
  const slide=screens.transfert[Number(preview.dataset.start)];
  image.src=slide.src;
  image.alt=slide.caption;
  handoff.querySelector('.import-state').hidden=stage!==1;
  handoff.querySelector('small').textContent='' + siteText("Simulation ·") + ' '+(stage+1)+' ' + siteText("sur") + ' '+shareSteps.length;
  handoff.querySelector('p').textContent=shareSteps[stage][1];
  advance.querySelector('span').textContent=shareSteps[stage][0];
  advance.querySelector('i').innerHTML=icon(stage===2?'refresh':'arrow');
};

// Hash changes are handled in app.js. The same link also works after switching tabs.
for (const link of document.querySelectorAll('a[href="#prompt-docker"]')) {
  link.onclick=()=>{if(location.hash==='#prompt-docker') reveal()};
}
