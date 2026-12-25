const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { resolve } = require('node:path');
const test = require('node:test');
const { createContext, runInContext } = require('node:vm');
const preact = require('../dashboard/vendor/standalone.umd.js');

const valid = { repo: 'owner/example.repo', pr: 42 };
const invalid = [
  { repo: 'unknown', pr: 0 },
  { ...valid, repo: 'unknown' },
  { ...valid, repo: '' },
  { ...valid, repo: 'owner/repo/extra' },
  { ...valid, pr: 0 },
  { ...valid, pr: -1 },
  { ...valid, pr: 1.5 },
  { ...valid, pr: '42' },
  { ...valid, pr: undefined },
];
const webhookError = {
  text: 'The bot could not understand the webhook.',
  fix: 'Send it again from the app’s Recent deliveries on GitHub.',
};
const delivery = (fields) => ({
  id: 'delivery-id', type: 'webhook', status: 'failed', error: webhookError,
  duplicates: [], attempts: [], retries: [], round: 1, ...fields,
});

async function dashboard(data = {}) {
  let app;
  const window = {
    API: { start: () => Promise.resolve(), needsLogin: () => true },
    BRAND: {}, ICONS: {},
    htmPreact: {
      ...preact,
      useState: (value) => [typeof value === 'function' ? value() : value, () => {}],
      useEffect: () => {},
      useRef: (current) => ({ current }),
      render: (vnode) => { app = vnode; },
    },
  };
  const context = createContext({
    window, URLSearchParams, location: { protocol: 'https:', hash: '#/login' },
    document: { documentElement: { dataset: {} }, getElementById: () => ({}) },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
  });
  for (const script of ['ui.js', 'pages.js', 'app.js']) {
    if (script === 'pages.js') {
      window.UI.useApi = (url) => ({ data: data[url] });
      window.UI.useLive = () => ({});
    }
    runInContext(readFileSync(resolve(__dirname, '../dashboard/js', script), 'utf8'), context, { filename: script });
  }
  await Promise.resolve();
  return { pages: window.PAGES, app };
}

function* render(node) {
  if (Array.isArray(node)) {
    for (const child of node) yield* render(child);
  } else if (typeof node?.type === 'function') {
    yield* render(node.type(node.props));
  } else if (node != null && typeof node !== 'boolean') {
    yield node;
    yield* render(node.props?.children);
  }
}

function githubLinks(tree) {
  return [...render(tree)].filter((node) => node.type === 'a' && node.props.target === '_blank')
    .map((node) => node.props.href);
}

test('Activity only links deliveries with a usable GitHub pull request', async () => {
  const items = [valid, ...invalid].map((fields, index) => delivery({ ...fields, id: String(index) }));
  const { pages } = await dashboard({ '/api/activity?': { any: true, items } });
  const activity = pages.Activity({ params: new URLSearchParams() });
  assert.deepEqual(githubLinks(activity), ['https://github.com/owner/example.repo/pull/42']);
  assert.ok([...render(activity)].some((node) => node.type === 'a' && node.props.href === '#/activity/delivery/1'));
});

test('Triage issues link to issues in activity and delivery details', async () => {
  const issue = delivery({ ...valid, event: 'triage:issues', status: 'skipped', reason: 'announced on Discord' });
  const { pages } = await dashboard({
    '/api/activity?': { any: true, items: [issue] },
    '/api/deliveries/delivery-id': issue,
  });
  const expected = ['https://github.com/owner/example.repo/issues/42'];
  const activity = pages.Activity({ params: new URLSearchParams() });
  assert.ok([...render(activity)].some((node) => node.type === 'th' && node.props.children === 'Issue or PR'));
  assert.deepEqual(githubLinks(activity), expected);
  const detail = pages.Delivery({ id: 'delivery-id' });
  assert.deepEqual(githubLinks(detail), expected);
  assert.ok([...render(detail)].includes('See the issue'));
});

test('Delivery Detail only links a usable GitHub pull request', async () => {
  for (const fields of [valid, ...invalid]) {
    const { pages } = await dashboard({ '/api/deliveries/delivery-id': delivery(fields) });
    assert.deepEqual(githubLinks(pages.Delivery({ id: 'delivery-id' })),
      fields === valid ? ['https://github.com/owner/example.repo/pull/42'] : []);
  }
});

test('Stopped ends the reason with one period, including when the error is absent', async () => {
  for (const error of [webhookError, { ...webhookError, text: webhookError.text + '..' }, null]) {
    const { pages } = await dashboard({ '/api/deliveries/delivery-id': delivery({ ...invalid[0], error }) });
    const expected = error ? webhookError.text + ' ' + webhookError.fix
      : 'Lost when the bot stopped. Push again to the pull request to get a summary.';
    const text = [...render(pages.Delivery({ id: 'delivery-id' }))].filter((node) => typeof node === 'string').join('');
    assert.ok(text.includes(expected), text);
  }
});

test('Delivery Detail links pull requests owned by a managed user', async () => {
  const { pages } = await dashboard({
    '/api/deliveries/delivery-id': delivery({ ...valid, repo: 'owner_emu/example.repo' }),
  });
  assert.deepEqual(githubLinks(pages.Delivery({ id: 'delivery-id' })),
    ['https://github.com/owner_emu/example.repo/pull/42']);
});

test('Sign in renders an identified password field with autofill metadata', async () => {
  const { app } = await dashboard();
  const password = [...render(app)].find((node) => node.type === 'input' && node.props.type === 'password');
  assert.ok(password);
  assert.equal(password.props.id, 'login-password');
  assert.equal(password.props.name, 'password');
  assert.equal(password.props.autocomplete, 'current-password');
});
