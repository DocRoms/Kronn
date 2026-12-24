// Vector examples use their own viewBox so the same drawing can be enlarged.
function diagram(id, group) {
  const tones = {
    agents: ['#5747da','#e5e2ff'], automatiser: ['#007c76','#d1f4ec'],
    suivi: ['#395bbc','#dbe7ff'], connexions: ['#8643b8','#f0deff'],
    reprise: ['#aa5621','#ffead4'], installer: ['#17658f','#d8f0fe'],
  };
  const [ink, paper] = tones[group];
  const dark='#1b2241', green='#00785e', gold='#b55622', mute='#616c86';
  const glyphs = {
    ...paths,
    clock:'M12 2a10 10 0 1 1 0 20 10 10 0 1 1 0-20m0 5v5l4 2',
    lock:'M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0v3m-4 4v3',
    book:'M12 6Q6 2 2 5v15q4-3 10 0 6-3 10 0V5q-4-3-10 1v14',
    cloud:'M6 18a4 4 0 0 1-1-8 7 7 0 0 1 14 0 4 4 0 0 1-1 8Z',
    play:'M6 3v18l15-9z',
    branch:'M3 3h7v7H3zM14 14h7v7h-7zM6 10v5q0 3 3 3h5',
    tick:'M12 2a10 10 0 1 1 0 20 10 10 0 1 1 0-20m-4 10 3 3 5-6',
    pause:'M8 5v14m8-14v14',
    folder:'M2 5h8l2 3h10v12H2z',
    star:'m12 2 3 7 7 1-5 5 1 7-6-4-6 4 1-7-5-5 7-1z',
    layers:'m2 7 10-5 10 5-10 5zM2 12l10 5 10-5M2 17l10 5 10-5',
  };
  const rect=(x,y,w,h,fill='#fff',r=14)=>`<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${r}" fill="${fill}"/>`;
  const panel=(x,y,w,h,fill)=>rect(x,y+5,w,h,'#25235610',18)+rect(x,y,w,h,fill,18);
  const label=(x,y,s,size=21,color=dark,align='middle')=>`<text x="${x}" y="${y}" fill="${color}" font-size="${size}" text-anchor="${align}">${s}</text>`;
  const stroke=(d,color=ink,width=3)=>`<path d="${d}" fill="none" stroke="${color}" stroke-width="${width}"/>`;
  const symbol=(x,y,key,color=ink,size=32)=>`<g transform="translate(${x-size/2} ${y-size/2}) scale(${size/24})">${stroke(glyphs[key],color,1.9)}</g>`;
  const chip=(x,y,key,color=ink)=>rect(x-25,y-25,50,50,color+'16')+symbol(x,y,key,color,28);
  const node=(x,y,key,text,color=ink,w=120)=>panel(x-w/2,y-54,w,108)+chip(x,y-15,key,color)+label(x,y+35,text,19);
  const arrow=(x,y,width=42)=>stroke(`M${x} ${y}h${width}m-9-9 9 9-9 9`);
  const flow=(a,b,c)=>node(85,150,...a)+arrow(151,150,22)+node(240,150,...b)+arrow(306,150,22)+node(395,150,...c);
  const two=(a,b)=>node(118,150,...a)+arrow(199,150,80)+node(362,150,...b);
  const row=(x,y,w,key,title,c=ink)=>panel(x,y,w,70)+chip(x+37,y+35,key,c)+label(x+76,y+42,title,21,dark,'start');
  const join=(a,b,c)=>stroke('M157 79H190Q213 79 213 102V198Q213 221 190 221H157')+arrow(213,150,72)
    + node(97,79,...a)+node(97,221,...b)+node(379,150,...c);
  const fork=(a,b,c)=>stroke('M259 82H232Q216 82 216 98V202Q216 218 232 218H259M216 150H139')
    +arrow(248,82,25)+arrow(248,218,25)+node(101,150,...a)+node(367,82,...b)+node(367,218,...c);
  const metric=(x,title,value,color)=>panel(x,72,186,156)+label(x+93,124,title,20,mute)+label(x+93,184,value,35,color);
  const list=(...entries)=>panel(55,32,370,236)+entries.map(([key,title,c],i)=>chip(100,77+i*73,key,c)+label(145,84+i*73,title,22,dark,'start')).join('');
  const chat=(x,y,key,name,body,c)=>panel(x,y,342,98)+chip(x+41,y+48,key,c)+label(x+81,y+39,name,22,c,'start')+label(x+81,y+71,body,19,dark,'start');
  const terminal=(command,result)=>panel(48,50,384,200,dark)+[0,1,2].map(n=>rect(71+n*22,73,12,12,['#fcaa78','#f0dc81','#5dd8bc'][n],6)).join('')
    +symbol(90,135,'terminal','#aea1ff',31)+label(118,143,command,24,'white','start')+symbol(89,200,'tick','#71dfb2',29)+label(118,208,result,21,'#89e9c2','start');
  const bars=(values)=>values.map((v,i)=>rect(96+48*i,216-v,27,v,i===values.length-1?green:ink,6)).join('');
  const draw={
    contexte:()=>chat(34,39,'chat','Claude Code',siteText("Je repère l’erreur."),ink)+chat(104,161,'code','Codex',siteText("Je corrige le fichier."),green),
    consignes:()=>list(['person',siteText("Mes préférences")],['folder',siteText("Règles du projet"),green],['report',siteText("Profil de revue"),'#4175bf']),
    apprentissage:()=>two(['book',siteText("Leçon"),ink,140],['tick',siteText("Validation"),green,140])+label(240,65,siteText("À vous de vérifier"),22),
    planifier:()=>panel(24,22,432,256)
      +symbol(60,58,'report',ink,28)+label(88,65,siteText("Filtrer les tickets ouverts"),23,dark,'start')
      +stroke('M46 90H434',paper,2)
      +stroke('M72 157V190m-6-6 6 6 6-6',mute,2)
      +chip(72,134,'tick',green)+label(114,129,'Codex',21,green,'start')
      +label(114,154,siteText("Filtre corrigé côté API"),19,dark,'start')
      +chip(72,222,'desktop',ink)+label(114,217,'Claude Code',21,ink,'start')
      +label(114,242,siteText("Vérification dans l’interface"),19,dark,'start'),
    publier:()=>flow(['git',siteText("Branche")],['person',siteText("Revue")],['tick',siteText("Accord"),green]),
    audit:()=>row(47,43,265,'search',siteText("Analyse du dépôt"))+stroke('M85 114v61q0 28 28 28h55')+row(130,166,306,'book','docs/AGENTS.md',green),
    partage:()=>two(['desktop',siteText("Mon Mac"),ink,148],['terminal','Linux',green,148])+symbol(240,98,'chat',ink,40)
      +stroke('M279 177h-80l9-9m-9 9 9 9'),
    generer:()=>chat(36,38,'chat',siteText("Votre demande"),siteText("Un bilan chaque matin"))+row(98,169,344,'report',siteText("Brouillon à relire"),green)+stroke('M71 136v48q0 20 20 20h7'),
    declencher:()=>panel(117,48,246,201)+rect(117,48,246,46,ink,18)+rect(117,73,246,21,ink,0)
      +[168,300].map(x=>rect(x,33,12,37,dark,6)).join('')+label(240,168,siteText("09 h 00"),45,ink)+label(240,211,siteText("Tous les matins"),21),
    regles:()=>terminal('npm test',siteText("Filtre vérifié")),
    decider:()=>fork(['terminal',siteText("Test")],['check',siteText("Valider"),green],['code',siteText("Corriger"),gold])+stroke('M367 274v11H101v-76l-8 9m8-9 8 9',gold),
    artifact:()=>panel(63,40,354,220)+label(95,87,siteText("Bilan des tests"),25,dark,'start')+bars([57,37,82,70,94,105])+stroke('M91 226h298',mute,2),
    lots:()=>[0,1,2].map(i=>panel(70+i*11,77+i*12,114,114)+symbol(127+i*11,134+i*12,'report')).join('')
      +arrow(224,150,50)+[0,1,2].map(i=>row(296,28+i*86,136,'check','#'+(41+i),green)).join(''),
    tickets:()=>flow(['search',siteText("Audit")],['report',siteText("Ticket")],['person',siteText("Revue"),green]),
    transfert:()=>two(['folder',siteText("Projet A")],['folder',siteText("Projet B"),green])+label(240,120,'JSON',21,ink),
    historique:()=>list(['tick',siteText("Lecture du ticket"),green],['tick',siteText("Ajout du filtre"),green],['alert',siteText("Test en échec"),gold]),
    cout:()=>metric(40,siteText("Durée"),siteText("1 min 02 s"),ink)+metric(254,siteText("Coût déclaré"),'0,11 $',green),
    prompts:()=>panel(61,56,358,190)+symbol(108,105,'chat',ink,37)+label(147,114,siteText("Résumer le ticket"),23,dark,'start')
      +rect(92,151,194,61,paper)+label(189,189,'{{ ticket }}',24,ink)+label(345,189,'v2',25),
    variantes:()=>fork(['report',siteText("Ticket")],['code',siteText("Skill v1")],['code',siteText("Skill v2"),green]),
    fusion:()=>join(['chat',siteText("Avis A")],['chat',siteText("Avis B"),green],['report',siteText("Synthèse"),ink,140]),
    cli:()=>terminal('codex',siteText("Agent disponible")),
    modeles:()=>fork(['branch',siteText("Étape")],['desktop','Ollama',green],['cloud','HTTP']),
    api:()=>join(['plug','API'],['terminal',siteText("Script"),green],['chart',siteText("Rapport"),ink,145]),
    mcp:()=>flow(['person',siteText("Agent")],['plug','MCP'],['layers',siteText("Outils"),green]),
    images:()=>panel(39,77,187,145)+rect(52,90,161,119,paper,8)
      +'<circle cx="163" cy="121" r="15" fill="#ffb356"/><path d="M53 192L109 129L145 173L175 148L213 188V208H53Z" fill="#8969de"/>'
      +arrow(236,150,42)+panel(290,88,150,123,dark)+symbol(365,150,'play','#fff',47),
    acces:()=>list(['tick',siteText("Lecture autorisée"),green],['lock',siteText("Clés protégées")],['person',siteText("Accord demandé"),gold]),
    transmission:()=>two(['desktop',siteText("En local"),green,144],['cloud',siteText("À distance"),ink,144])+symbol(240,109,'image')+label(240,187,siteText("Image"),19),
    quota:()=>two(['pause',siteText("Attente"),gold,140],['play',siteText("Reprise"),green,140])+symbol(240,102,'clock',ink,40)+label(240,188,siteText("14 h"),21),
    demarrage:()=>list(['tick',siteText("API connectée"),green],['tick',siteText("Modèle disponible"),green],['alert',siteText("Accès à vérifier"),gold]),
    erreur:()=>flow(['plug',siteText("HTTP 503"),gold],['refresh',siteText("Nouvel essai"),ink,128],['tick',siteText("HTTP 200"),green]),
    limite:()=>panel(66,51,348,198)+symbol(140,148,'refresh',ink,74)+label(299,150,'2 / 2',50,ink)+label(299,188,'retours',20),
    poste:()=>node(118,150,'desktop',siteText("Bureau"),ink,148)+label(240,157,siteText("ou"),21,mute)+node(362,150,'server','Docker',green,148),
    projet:()=>panel(90,57,300,188)+symbol(240,119,'code',ink,64)+label(240,210,'AGPL-3.0',33),
  };
  const art = `<svg xmlns="http://www.w3.org/2000/svg" width="960" height="600" viewBox="0 0 480 300" font-family="Arial,sans-serif" font-weight="600" stroke-linecap="round" stroke-linejoin="round">
    <defs>
      <linearGradient id="wash" x1="0" x2="1" y1="0" y2="1"><stop stop-color="${paper}"/><stop offset="1" stop-color="#f6f7ff"/></linearGradient>
      <pattern id="grid" width="18" height="18" patternUnits="userSpaceOnUse"><circle cx="9" cy="9" r="1.1" fill="${ink}" opacity=".13"/></pattern>
    </defs>
    ${rect(0,0,480,300,'url(#wash)',0)}${rect(0,0,480,300,'url(#grid)',0)}
    ${draw[id]()}
  </svg>`;
  return 'data:image/svg+xml;charset=utf-8,'+encodeURIComponent(art);
}
