// Kronn page runtime, version 1. Written by the export of an Artifact: do not edit.
// In Kronn this file is not read: Kronn gives the page its own window.kronn. Anywhere else this
// one answers, with no network: every operation is refused, and the page can say so.
(() => {
  'use strict';
  if (window.kronn) return;
  const message = 'This needs Kronn: open the page there. https://github.com/DocRoms/Kronn';
  const refused = async () => ({ ok: false, error: { code: 'kronn_unavailable', message } });
  const rejected = async () => { throw Object.assign(new Error(message), { code: 'kronn_unavailable' }); };
  const group = (names, known) => Object.freeze(Object.assign({ ...known }, ...names.map(name => ({ [name]: refused }))));
  window.kronn = Object.freeze({
    available: false,
    version: 1,
    data: group(['get', 'refresh'], { current: null }),
    runs: group(['list'], { current: null }),
    gates: group(['decide']),
    prefs: group(['get', 'set']),
    links: group(['open']),
    files: group(['get']),
    save: group(['get', 'set', 'clear']),
    on: () => () => {},
    file: rejected,
    state: Object.freeze({ load: rejected, save: rejected, clear: rejected }),
  });
  // The names of before window.kronn: a page that calls them goes on.
  const before = {
    KronnPageData: null,
    KronnRuns: [],
    KronnPagePref: () => false,
    KronnDecideGate: async runId => ({ ok: false, run_id: runId, status: null, error: message }),
  };
  Object.keys(before).forEach(name => { if (!(name in window)) window[name] = before[name]; });
  console.warn(message);

  // A button of Kronn does nothing here: it shows it, and says why.
  const hint = 'Kronn is needed for this';
  const close = element => {
    if (element.getAttribute('aria-disabled') === 'true') return;
    element.setAttribute('aria-disabled', 'true');
    if ('disabled' in element) element.disabled = true;
    if (!element.title) element.title = hint;
  };
  const look = root => {
    if (root.nodeType === 1 && root.matches('[data-kronn-action]')) close(root);
    if (root.querySelectorAll) root.querySelectorAll('[data-kronn-action]').forEach(close);
  };
  look(document);
  new MutationObserver(records => records.forEach(record => {
    if (record.type === 'attributes') look(record.target);
    else record.addedNodes.forEach(look);
  })).observe(document, { childList: true, subtree: true, attributes: true, attributeFilter: ['data-kronn-action'] });
  addEventListener('click', event => {
    const element = event.target instanceof Element ? event.target.closest('[data-kronn-action]') : null;
    if (element) event.preventDefault();
  }, true);
})();
