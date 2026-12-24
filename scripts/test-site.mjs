// Run with node scripts/test-site.mjs after installing the frontend Playwright dependencies.
import { chromium } from '../frontend/node_modules/@playwright/test/index.mjs';
import { existsSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';

const root = new URL('../site/', import.meta.url);
const site = process.env.SITE_URL ? new URL(process.env.SITE_URL) : root;
function localPath(url) {
  assert.ok(url.href.startsWith(site.href), url.href);
  return fileURLToPath(new URL(url.href.slice(site.href.length),root));
}
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH });
const targets = new Map();
const references = new Map();
const previews = new Set();
const failures = new Set();
const screenshots = process.env.SITE_SCREENSHOTS;
const pages = ['index','agents','automatiser','suivi','connexions','reprise','installer','fonctions','media/brief','media/col/index'];
const locales = ['fr','en','es','zh'];
function address(page, lang) {
  return new URL((lang === 'fr' ? page : page.endsWith('index') ? page.slice(0,-5) + lang : page + '.' + lang) + '.html', site);
}
try {
  const page = await browser.newPage({ reducedMotion:'reduce' });
  page.setDefaultTimeout(4000);
  page.on('pageerror', e => failures.add(page.url() + ' ' + (e.stack || e.message || String(e)).slice(0,350)));
  page.on('requestfailed', r => {
    if (!r.failure().errorText.includes('ABORTED')) failures.add(r.url().slice(0,150) + ' failed ' + r.resourceType() + ' ' + JSON.stringify(r.failure()));
  });
  const capture = async name => {
    if (screenshots) await page.screenshot({path:screenshots + '/' + name + '.png'});
  };
  if (screenshots && process.env.SITE_BEFORE) {
    for (const width of [1440,390]) {
      await page.setViewportSize({width,height:900});
      await page.goto(process.env.SITE_BEFORE);
      await capture('before-fr-' + width);
    }
    failures.clear();
  }
  for (const lang of locales) {
    for (const name of pages) {
      const current = address(name,lang);
      const response = await page.goto(current.href);
      try {
        assert.ok((await response.body()).equals(readFileSync(localPath(current))),current.href);
        await page.evaluate(() => document.fonts.ready);
        if (!name.includes('/')) assert.ok(await page.locator('footer .brand').count(), 'missing footer');
        assert.equal(await page.locator('html').getAttribute('lang'),lang === 'zh' ? 'zh-Hans' : lang);
        const preview = await page.evaluate(async base => {
          const meta = key => document.querySelector('meta[property="'+key+'"],meta[name="'+key+'"]')?.content;
          const image = new Image();
          const source = new URL(meta('og:image'));
          image.src = new URL(source.pathname.slice('/Kronn/'.length),base).href;
          await image.decode();
          return {
            url:source.href, width:image.naturalWidth, height:image.naturalHeight,
            same:meta('twitter:image')===source.href && meta('twitter:image:alt')===meta('og:image:alt') &&
              !!meta('og:image:alt') && meta('og:url')===document.querySelector('[rel=canonical]').href &&
              meta('og:title')===document.title && meta('twitter:title')===document.title &&
              !!meta('description') && meta('description')===meta('og:description') &&
              meta('description')===meta('twitter:description')
          };
        },site.href);
        assert.ok(preview.same && preview.width===1200 && preview.height===630, current.href);
        const topic=name==='media/brief'?'brief':name==='media/col/index'?'col':name;
        assert.equal(preview.url,'https://docroms.github.io/Kronn/share/'+topic+'-'+lang+'.jpg');
        previews.add(preview.url);
        assert.equal(await page.locator('.language option').count(),4);
        targets.set(current.pathname, await page.locator('[id]').evaluateAll(list => list.map(el=>el.id)));
        const links = await page.locator('a[href]').evaluateAll(list => list.map(a=>a.href));
        const allowed = pages.map(p=>address(p,lang).pathname);
        for (const href of links.filter(a=>a.startsWith(site.href))) {
          const url = new URL(href);
          assert.ok(existsSync(localPath(url)), href);
          if (url.hash) references.set(url.pathname+url.hash,current.pathname);
          if (url.pathname.endsWith('.html')) assert.ok(allowed.includes(url.pathname), href);
        }
        for (const width of [1440,1024,768,390,320]) {
          await page.setViewportSize({width,height:900});
          const extra = await page.evaluate(()=>document.documentElement.scrollWidth-innerWidth);
          if (extra>1) failures.add(current.pathname+' overflow '+width+' by '+extra);
          if (name==='index' && [1440,390].includes(width)) await capture('after-'+lang+'-'+width);
          if (width===320 && name==='index') {
            await page.click('#menu');
            assert.ok(await page.locator('#nav a[href*="fonctions"]').isVisible());
            await page.keyboard.press('Escape');
            assert.ok(await page.locator('#menu:focus').count());
          }
        }
        await page.setViewportSize({width:1440,height:900});
        if (name==='index') {
          const destinations=await page.evaluate(()=>[...galleries.values()].filter(g=>g.group).map(g=>g.href));
          for (const href of destinations) {
            const url = new URL(href, current);
            references.set(url.pathname+url.hash,current.pathname);
            assert.ok(allowed.includes(url.pathname), href);
          }
          const media = await page.evaluate(()=>[
            ...[...galleries.values()].flatMap(g=>g.slides.map(s=>s.src).filter(s=>s && !s.startsWith('data:'))),
            ...Object.values(films).flatMap(f=>[f.file+'.mp4',f.file+'.webm','media/'+f.poster])
          ]);
          for (const item of media) assert.ok(existsSync(localPath(new URL(item,site))),item);
          await page.click('.results-preview');
          const viewerLink = page.locator('.viewer a');
          assert.ok(await viewerLink.isVisible());
          assert.equal(new URL(await viewerLink.getAttribute('href'),current).pathname,address('media/col/index',lang).pathname);
          assert.match(await page.locator('.viewer .description strong').textContent(),/Claude Code · xhigh/);
          await page.keyboard.press('ArrowRight');
          assert.match(await page.locator('.viewer .description strong').textContent(),/Codex · max/);
          assert.match(await page.locator('.viewer a').getAttribute('href'),/#astra4$/);
          await page.keyboard.press('Escape');
          assert.ok(await page.locator('.results-preview:focus').count());
          for (const id of ['workflow','relais','prompt','local','jeux']) {
            await page.click('[aria-controls="scene-'+id+'"]');
            assert.equal(await page.locator('#scene-'+id).getAttribute('inert'),null);
          }
          await page.click('#tab-autocode');
          assert.match(await page.locator('#prompt-autocode').textContent(),/tool_manual\(\{tool: "workflow-architect"\}\)/);
          await page.click('[data-watch="veille"]');
          assert.equal(await page.locator('.cinema video source').count(),2);
          await page.keyboard.press('Escape');
          await page.click('#open-search');
          await page.fill('.finder input',lang==='zh'?'工作流':'Ollama');
          const count=await page.locator('.matches a').count();
          assert.ok(count>0 && count<33,'search results: '+count);
        } else if (name==='fonctions') {
          await page.click('#show-all');
          const all=await page.locator('#results [data-gallery]').count();
          assert.equal(all,await page.evaluate(()=>galleries.size));
          await page.fill('#search',lang==='zh'?'智能体':'Ollama');
          const found=await page.locator('#results [data-gallery]').count();
          assert.ok(found>0 && found<all, 'filtered features: '+found);
          await page.fill('#search','noresultstest123');
          assert.equal(await page.locator('#results [data-gallery]').count(),0);
          await page.click('#clear');
          assert.ok(await page.locator('#results [data-gallery]').count());
        } else if (name==='media/brief') {
          await page.click('#old');
          await page.click('#latest');
          await page.click('#read');
          assert.ok(await page.locator('dialog[open]').count());
        } else if (name==='media/col/index') {
          for (const [i,file] of ['photorealisme.txt','prompt.txt'].entries()) {
            const original=readFileSync(localPath(new URL(file,current)),'utf8').trim();
            assert.ok((await page.locator('pre').nth(i).textContent()).trim()===original, file);
          }
          for (const [id,effort] of [['opus4','xhigh'],['astra4','max']]) {
            const badge = page.locator('[data-game="' + id + '"] .effort');
            assert.ok(await badge.isVisible());
            assert.ok((await badge.textContent()).endsWith(effort));
          }
          assert.equal(await page.locator('[data-game="qwen4"] .effort').count(),0);
          await page.click('[data-game="qwen4"]');
          assert.equal(await page.locator('iframe').getAttribute('src'),'qwen4.html');
        } else if (name==='automatiser') {
          const next = locales[(locales.indexOf(lang)+1)%locales.length];
          await page.goto(current.href+'?test=echec#correction');
          await Promise.all([
            page.waitForURL(address(name,next).href+'?test=echec#correction'),
            page.selectOption('.language select',address(name,next).pathname.split('/').pop())
          ]);
          assert.equal(await page.locator('html').getAttribute('lang'),next==='zh'?'zh-Hans':next);
        }
      } catch (e) { failures.add(current.pathname+' '+e.message.slice(0,215)); }
    }
    console.log(lang+' checked, '+failures.size+' issues so far');
  }
  for (const [url,from] of references) {
    const [path,id] = url.split('#');
    if (!targets.get(path)?.includes(id)) failures.add(from+' links to missing '+url);
  }
  assert.equal(previews.size, pages.length*locales.length);
  console.log(references.size+' distinct fragment links checked');
} finally {
  await browser.close();
}
for (const error of failures) console.error(error);
if (failures.size) process.exitCode = 1;
