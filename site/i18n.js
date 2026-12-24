// French is the source language. Only translated pages need a message bundle.
const siteLanguage = document.documentElement.lang.split('-')[0];
const siteText = key => window.kronnMessages?.[key] ?? key;

// Keep links relative for GitHub Pages project paths and local previews.
function sitePage(href) {
  if (siteLanguage === 'fr') return href;
  return href.replace(/(^|\/)([a-z]+)\.html(?=#|$)/, (_, dir, name) =>
    dir + (name === 'index' ? '' : name + '.') + siteLanguage + '.html');
}

document.addEventListener('DOMContentLoaded', () => {
  const names = {fr:'Français', en:'English', es:'Español', 'zh-Hans':'简体中文'};
  const labels = {fr:'Langue', en:'Language', es:'Idioma', zh:'语言'};
  const picker = document.createElement('label');
  picker.className = 'language';
  const select = document.createElement('select');
  select.setAttribute('aria-label', labels[siteLanguage]);
  for (const [lang, name] of Object.entries(names)) {
    const alternate = document.querySelector('link[hreflang="' + lang + '"]');
    const filename = new URL(alternate.href).pathname.split('/').pop() || 'index.html';
    const option = new Option(name, filename, false, lang === document.documentElement.lang);
    option.lang = lang;
    select.add(option);
  }
  picker.append(siteLanguage === 'zh' ? '中文' : siteLanguage.toUpperCase(), select);
  select.addEventListener('change', () => {
    const destination = select.value + location.search + location.hash;
    select.selectedIndex = Object.keys(names).indexOf(document.documentElement.lang);
    location.assign(destination);
  });
  const tools = document.querySelector('.head .tools');
  if (tools) tools.prepend(picker);
  else document.querySelector('.game-nav, body > nav')?.append(picker);

  // Preserve links to sections of the former single-page site.
  if (document.body.dataset.page !== 'index') return;
  const previous = {
    'level-1':'agents.html', 'any-engine':'connexions.html', 'level-2':'#demos',
    'kronn-way':'automatiser.html', gallery:'#demos', manifesto:'#daily',
    'level-3':'fonctions.html', 'power-ups':'#equipe', 'level-4':'suivi.html',
    'level-5':'#infrastructure', 'level-6':'installer.html#choisir',
    'level-7':'fonctions.html', 'level-8':'#infrastructure'
  };
  const id = location.hash.slice(1);
  if (Object.hasOwn(previous, id)) location.replace(sitePage(previous[id]));
});
