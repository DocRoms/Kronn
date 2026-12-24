// Captured run totals, not estimates of future runs. The HTML size is the
// uncompressed published file, including embedded textures. See test-site.mjs.
// Kronn message_usage splits fresh input, cache reads, cache writes and output.
// Ollama reports aggregate traffic. Its second run below is a direct replay.
const runs = {
  opus4: {ms:3062974, tokens:108+11560948+328012+187039, usd:8.677498, bytes:2504228},
  astra4:{ms:2012813, tokens:155836+12592987+55156, usd:null, bytes:1068585},
  qwen4: {ms:1341840+396485, tokens:1083387+309270, usd:0, bytes:19058},
  'code-opus': {ms:892244, tokens:2+14049+24731+105446, usd:2.309586, bytes:51322},
  'code-astra':{ms:1691168, tokens:22733+19096+31604, usd:null, bytes:82622},
  'code-qwen': {ms:188522, tokens:1060+9106, usd:0, bytes:21504}
};
const lang = document.documentElement.lang;
const [time,traffic,cost,size,unknown,minutes,seconds,kb,mb] = {
  fr:['Durée totale','Tokens','Coût estimé','Fichier HTML','Tarif inconnu','min','s','ko','Mo'],
  en:['Total time','Tokens','Est. cost','HTML size','Rate unknown','min','s','kB','MB'],
  es:['Duración total','Tokens','Coste estimado','Archivo HTML','Tarifa desconocida','min','s','kB','MB'],
  'zh-Hans':['总耗时','Token 总数','预估费用','HTML 大小','费率未知','分','秒','kB','MB']
}[lang];
const [wait,resumed,cache,local,attempt] = {
  fr:['dont 20 min après livraison','reprise incluse','% lus en cache','Coût API en local','4ᵉ essai seul'],
  en:['incl. 20 min after delivery','incl. resume','% cache reads','Local API cost','4th attempt only'],
  es:['20 min tras la entrega','incluye reanudación','% de caché leída','Coste de API local','Solo el 4.º intento'],
  'zh-Hans':['含交付后等待的 20 分钟','含自动恢复','% 来自缓存','本地 API 费用','仅第 4 次尝试']
}[lang];
const [noCacheData,noHardware] = {
  fr:['Cache non détaillé','Hors matériel et électricité'],
  en:['Cache split unknown','Excl. hardware and power'],
  es:['Caché sin desglosar','Sin equipo ni electricidad'],
  'zh-Hans':['无缓存明细','不含硬件及电费']
}[lang];
const cachedReads = {opus4:11560948,astra4:12592987,'code-opus':14049,'code-astra':19096,'code-qwen':1055};
const count = new Intl.NumberFormat(lang,{useGrouping:'always'});
const money = new Intl.NumberFormat(lang,{style:'currency',currency:'USD',currencyDisplay:'narrowSymbol'});
for (const card of document.querySelectorAll('[data-game]')) {
  const {ms,tokens,usd,bytes}=runs[card.dataset.game];
  const cached = cachedReads[card.dataset.game];
  const cacheShare = cached == null ? noCacheData : Math.round(100*cached/tokens) + (lang==='fr' || lang==='es'?' ':'') + cache;
  const timing = {opus4:wait,qwen4:resumed,'code-qwen':attempt}[card.dataset.game];
  const duration=Math.round(ms/1000);
  const html=bytes>=1e6 ? count.format(Math.round(bytes/1e4)/100)+' '+mb : count.format(Math.round(bytes/100)/10)+' '+kb;
  const stats=document.createElement('span');
  stats.className='metrics';
  for(const [label,value,note] of [
    [time,Math.floor(duration/60)+' '+minutes+' '+String(duration%60).padStart(2,'0')+' '+seconds,timing],
    [traffic,count.format(tokens),cacheShare],
    [usd===0?local:cost,usd===null?unknown:money.format(usd),usd===0?noHardware:null],
    [size,html]
  ]){
    const metric=document.createElement('span');
    const caption=document.createElement('small');
    caption.textContent=label;
    metric.append(caption,document.createTextNode(value));
    if(note){
      const detail=document.createElement('small');
      detail.textContent=note;
      metric.append(detail);
    }
    stats.append(metric);
  }
  card.append(stats);
}
