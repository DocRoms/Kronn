// Rebuild the static social previews with the same fonts, UI and screenshots as the site.
import { chromium } from '../frontend/node_modules/@playwright/test/index.mjs';
import { mkdir, readdir } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';

const site = new URL('../site/', import.meta.url);
const output = new URL('share/',site);
await mkdir(output,{recursive:true});
const browser = await chromium.launch({executablePath:process.env.CHROMIUM_PATH});
const captures = {
  agents:'media/tickets.png', automatiser:'media/etapes.png',
  connexions:'media/local-models.png', reprise:'media/relais.png',
  suivi:'screenshots/kronn-shadows-quatre-agents.png', fonctions:'media/todo.png',
  installer:'screenshots/kronn-agents-cli.png', brief:'media/brief-artifact.png'
};
const style = `
  body {margin:0; background:radial-gradient(circle at 100% 5%,#cfebfb,transparent 55%),linear-gradient(122deg,#fff 22%,#ece9ff)}
  .share {display:grid; grid-template-columns:510px 532px; gap:38px; align-items:center; width:1200px; height:630px; margin:auto; padding:0 60px}
  .share .brand {font-size:44px; gap:14px; letter-spacing:-.05em}
  .share .brand img {height:60px;width:60px}
  .share h1 {font-size:54px; margin:48px 0 32px; font-weight:740; line-height:1.12; letter-spacing:-.05em; text-wrap:balance}
  .share em {display:block; font-style:normal; color:var(--accent)}
  .share p {font-size:24px; color:var(--green); font-weight:600; text-wrap:balance}
  .share aside {container-type:inline-size}
  .share .exhibit,.share .capture-image {display:block; width:100%; max-height:514px; object-fit:contain; border-radius:25px; box-shadow:0 24px 60px #362a9426,0 0 0 1px #34336815}
  .share .results-preview i {display:none}
  .share .exhibit h2 {font-size:24px}
`;

try {
  const page=await browser.newPage({viewport:{width:1200,height:630},reducedMotion:'reduce'});
  const files=(await readdir(site)).filter(name=>name.endsWith('.html')).sort();
  for (const file of files) {
    await page.goto(new URL(file,site).href);
    const {name,lang}=await page.evaluate(()=>({
      name:document.body.dataset.page,lang:document.documentElement.lang.split('-')[0]
    }));
    const topics=name==='index' ? ['index','col','brief'] : [name];
    for (const topic of topics) {
      if(topic!==name) await page.goto(new URL(file,site).href);
      await page.addStyleTag({content:style});
      await page.evaluate(async ({topic,shot})=>{
        const brand=document.querySelector('.head .brand');
        const title=document.querySelector('h1');
        const subtitle=document.createElement('p');
        subtitle.textContent=document.querySelector('main .eyebrow').innerText.trim();
        if (topic==='col') {
          title.textContent='Les Feux du col';
          subtitle.textContent=document.querySelector('#title-jeux').innerText;
        }
        if (topic==='brief') {
          title.textContent=document.querySelector('#featured-title').innerText;
          subtitle.textContent='Kronn · Artifact';
        }
        const main=document.createElement('main');
        main.className='share';
        const text=document.createElement('div'), art=document.createElement('aside');
        text.append(brand,title,subtitle);
        if(shot) {
          const image=new Image();
          image.className='capture-image';
          image.src=shot;
          await image.decode();
          art.append(image);
        } else {
          art.append(document.querySelector('.wiring'),document.querySelector('#scene-jeux .exhibit'));
        }
        main.append(text,art);
        document.body.replaceChildren(main);
        window.scrollTo(0,0);
        await document.fonts.ready;
        await Promise.all([...document.images].map(image=>image.decode()));
        for (let size=54;size>=40;size--) {
          title.style.fontSize=size+'px';
          if(text.scrollHeight<=510 && title.scrollWidth<=510 && (topic!=='index'||title.clientHeight<=size*2.3)) break;
        }
        if(text.scrollHeight>510 || title.scrollWidth>510 || art.scrollHeight>530) throw Error('Overflow in '+location.pathname);
      },{topic,shot:captures[topic]});
      await page.screenshot({path:fileURLToPath(new URL(topic+'-'+lang+'.jpg',output)),type:'jpeg',quality:92});
      // GitHub repository settings accept a single social preview, independent of Pages.
      if (topic==='index' && lang==='fr') {
        await page.setViewportSize({width:1280,height:640});
        const css = await page.addStyleTag({content:'.share {height:640px}'});
        await page.screenshot({path:fileURLToPath(new URL('github.jpg',output)),type:'jpeg',quality:94});
        await css.evaluate(node=>node.remove());
        await page.setViewportSize({width:1200,height:630});
      }
    }
  }
} finally {
  await browser.close();
}
