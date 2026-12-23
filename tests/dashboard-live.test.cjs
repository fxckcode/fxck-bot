const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { test } = require('node:test');
const { runInNewContext } = require('node:vm');

const htmPreact = require('../dashboard/vendor/standalone.umd.js');
const ui = readFileSync(join(__dirname, '../dashboard/js/ui.js'), 'utf8');

test('useApi catches up when a live change arrives during the first version request', { timeout: 3000 }, async () => {
  const requests = [], listeners = new Set();
  const live = {
    state: 'live', version: 0,
    subscribe(fn) { listeners.add(fn); return () => listeners.delete(fn); },
  };
  const window = { htmPreact, API: {
    live,
    request(method, url) {
      assert.equal(method, 'GET');
      assert.equal(url, '/api/version');
      return new Promise((resolve) => requests.push(resolve));
    },
  } };
  runInNewContext(ui, { window, setTimeout, clearTimeout });

  let observe;
  function Probe() {
    const version = live.version;
    const result = window.UI.useApi('/api/version');
    htmPreact.useEffect(() => observe?.(result, version));
    return null;
  }
  function nextRender(action, when = () => true) {
    return new Promise((resolve) => {
      observe = (result, version) => {
        if (when(result, version)) {
          observe = null;
          resolve(result);
        }
      };
      action();
    });
  }

  const root = {};
  try {
    await nextRender(() => htmPreact.render(htmPreact.h(Probe), root));
    assert.equal(requests.length, 1);
    const during = await nextRender(() => {
      live.version++;
      for (const notify of listeners) notify();
    }, (_, version) => version === 1);
    assert.equal(during.loading, true);
    assert.equal(requests.length, 1);

    await nextRender(() => requests[0]({ ok: true, data: { check_status: 'pending' } }),
      (result) => !result.loading);
    assert.equal(requests.length, 2, 'retry after the live event missed by the initial request');

    const final = await nextRender(() => requests[1]({ ok: true, data: { check_status: 'unavailable' } }));
    assert.equal(final.data.check_status, 'unavailable');
    assert.equal(requests.length, 2, 'do not retry without another live event');
  } finally {
    htmPreact.render(null, root);
  }
});
