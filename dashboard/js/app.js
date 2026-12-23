/* The frame around the screens: navigation, health, search and sign-in. */
(function () {
  const U = window.UI, P = window.PAGES, { html, useState, useEffect, useRef, GH, DOC, dur, plural, readRoute, href, go, useRoute, useLive, useNow, useApi, toast, Icon, Rel, Ext, Btn, Pop, Dialog, Toasts, Banner } = U;
  const { request, live, session, start, parsePr } = window.API;
  const NAV = [['/', 'Overview', 'house'], ['/activity', 'Activity', 'activity'], ['/prs', 'Pull requests', 'git-pull-request'], ['/errors', 'Errors', 'triangle-alert'], ['/agents', 'Agents', 'bot'], ['/settings', 'Settings', 'settings-2']];
  // Pages used once in a while are tabs inside Settings, so the menu stays short.
  const PAGES = [...NAV, ['/audit', 'Audit log', 'scroll-text'], ['/about', 'About', 'info']];
  const store = { get(k) { try { return localStorage.getItem(k); } catch { return null; } }, set(k, v) { try { localStorage.setItem(k, v); } catch { /* not saved */ } } };

  // ---- theme: follows the system until someone chooses
  const root = document.documentElement, systemLight = matchMedia('(prefers-color-scheme: light)');
  const theme = () => store.get('fxck-theme') || (systemLight.matches ? 'light' : 'dark');
  const applyTheme = () => { root.dataset.mode = theme(); };
  applyTheme(); systemLight.addEventListener('change', applyTheme);

  window.saveFile = (filename, text, type) => {
    const a = document.createElement('a'); a.href = URL.createObjectURL(new Blob([text], { type })); a.download = filename; document.body.append(a); a.click(); a.remove(); setTimeout(() => URL.revokeObjectURL(a.href), 1000); toast('File saved.', { tone: 'good' });
  };

  // ---- sign in
  function Login({ next }) {
    const [pw, setPw] = useState(''), [show, setShow] = useState(false), [error, setError] = useState(''), [until, setUntil] = useState(0), [busy, setBusy] = useState(false);
    const now = useNow(500), locked = until > now, input = useRef();
    useEffect(() => { input.current && input.current.focus(); }, []);
    const send = async (e) => {
      e.preventDefault(); if (locked || busy) return; setBusy(true);
      const r = await request('POST', '/api/login', { password: pw }); setBusy(false);
      if (r.ok) { dispatchEvent(new Event('fxck:session')); return; }
      if (r.error.code === 'locked') { setUntil(r.error.until); setError(''); } else setError(r.error.message);
      setPw(''); input.current.focus();
    };
    return html`<main class="login"><form class="glass" onSubmit=${send}>
      <img src=${window.BRAND.dark} class="only-dark" alt="fxck-bot" /><img src=${window.BRAND.light} class="only-light" alt="fxck-bot" /><h1>Sign in</h1><p class="muted">This panel shows private data from your repositories.</p>
      ${location.protocol === 'http:' && !/^(localhost|127\.|\[::1\])/.test(location.hostname) && html`<p class="inline-note"><${Icon} name="triangle-alert" cls="t-notice" /> You are not using HTTPS. Your password can be read on the way.</p>`}
      <label class="field"><span>Password</span><span class="with-end"><input id="login-password" name="password" ref=${input} type=${show ? 'text' : 'password'} autocomplete="current-password" value=${pw} disabled=${locked} aria-describedby="login-error" aria-invalid=${error ? 'true' : null} onInput=${(e) => setPw(e.target.value)} /><button type="button" class="bare" aria-label=${show ? 'Hide password' : 'Show password'} onClick=${() => setShow(!show)}><${Icon} name=${show ? 'eye-off' : 'eye'} /></button></span></label>
      <p id="login-error" class="fail-text" aria-live="assertive">${locked ? `Too many attempts. Try again in ${dur(until - now)}.` : error}</p>
      <button class="btn main wide" disabled=${locked || busy}>${busy ? 'Signing in' : 'Sign in'}</button></form></main>`;
  }

  // ---- search
  function Palette({ onClose }) {
    const [q, setQ] = useState(''), [res, setRes] = useState([]), [at, setAt] = useState(0), [done, setDone] = useState(false);
    useEffect(() => {
      let on = true; setDone(false);
      const pages = PAGES.filter(([, n]) => !q || n.toLowerCase().includes(q.toLowerCase())).map(([to, n, icon]) => ({ group: 'Pages', to: '#' + to, icon, text: n }));
      if (!q.trim()) { setRes(pages); setAt(0); return; }
      (async () => {
        const [a, p] = await Promise.all([request('GET', '/api/activity?limit=6&q=' + encodeURIComponent(q)), request('GET', '/api/prs')]);
        if (!on) return;
        const pr = parsePr(q), t = q.trim().toLowerCase().replace(/^#/, ''), prs = p.ok ? p.data.groups.flatMap((g) => g.items || []) : [];
        const hits = prs.filter((x) => (pr ? x.repo.toLowerCase() === pr.repo && x.n === pr.n : `${x.repo}#${x.n} ${x.title}`.toLowerCase().includes(t))).slice(0, 5);
        setRes([
          ...hits.map((x) => ({ group: 'Pull requests', to: href('/activity', { q: `${x.repo}#${x.n}` }), icon: 'git-pull-request', text: `${x.repo}#${x.n}`, more: x.title })),
          ...(a.ok ? a.data.items : []).map((r) => ({ group: 'Activity', to: (r.type === 'review' ? '#/activity/review/' : '#/activity/delivery/') + r.id, icon: r.type === 'review' ? 'bot' : 'webhook', text: `${r.repo}#${r.pr}`, more: `${U.resultText(r)}, ${U.ago(r.at)}` })),
          ...[...new Set(prs.map((x) => x.repo))].filter((r) => r.toLowerCase().includes(t)).map((r) => ({ group: 'Repositories', to: href('/activity', { repo: r }), icon: 'database', text: r })),
          ...pages]); setAt(0); setDone(true);
      })();
      return () => { on = false; };
    }, [q]);
    const open = (r) => { if (r) { location.hash = r.to; onClose(); } };
    const key = (e) => { if (e.key === 'ArrowDown') { e.preventDefault(); setAt((at + 1) % Math.max(1, res.length)); } if (e.key === 'ArrowUp') { e.preventDefault(); setAt((at - 1 + res.length) % Math.max(1, res.length)); } if (e.key === 'Enter') { e.preventDefault(); open(res[at]); } };
    let last = '';
    return html`<${Dialog} title="Search" cls="palette" onClose=${onClose}><label class="with-icon big"><${Icon} name="search" size=${18} /><span class="sr">Search</span><input autofocus role="combobox" aria-expanded="true" aria-controls="pal" aria-activedescendant=${'pal-' + at} value=${q} placeholder="Delivery ID, owner/repo#123 or a link" onInput=${(e) => setQ(e.target.value)} onKeyDown=${key} /></label>
      <ul id="pal" role="listbox" aria-label="Results">${res.map((r, i) => { const head = r.group !== last && (last = r.group); return html`${head && html`<li role="presentation" class="pal-head">${head}</li>`}<li role="option" id=${'pal-' + i} aria-selected=${String(i === at)} onMouseMove=${() => setAt(i)} onClick=${() => open(r)}><${Icon} name=${r.icon} /><strong>${r.text}</strong>${r.more && html`<span class="muted title">${r.more}</span>`}</li>`; })}${!res.length && done && html`<li class="muted pal-none">Nothing found for “${q}”.</li>`}</ul><//>`;
  }
  const KEYS = [['/ or Ctrl K', 'Search'], ['g then o, a, p, e', 'Go to overview, activity, pull requests or errors'], ['j, k', 'Next or previous row'], ['Enter', 'Open the row'], ['c', 'Copy the row’s ID'], ['p', 'Pause or resume live updates'], ['?', 'This list']];
  function Help({ onClose, on, setOn }) { return html`<${Dialog} title="Keyboard shortcuts" onClose=${onClose}><h2>Keyboard shortcuts</h2><dl class="keys">${KEYS.map(([k, t]) => html`<div><dt><kbd>${k}</kbd></dt><dd>${t}</dd></div>`)}</dl><div class="row between"><label class="check"><input type="checkbox" checked=${on} onChange=${(e) => setOn(e.target.checked)} />Use shortcuts</label><${Btn} onClick=${onClose}>Close<//></div><//>`; }

  // ---- top bar
  /* Says something only when the screen may be out of date. */
  function LiveNote() {
    const s = useLive(), now = useNow(500), left = Math.max(0, Math.ceil((s.retryAt - now) / 1000));
    if (s.state === 'live' || s.state === 'offline') return null; // offline has its own banner
    const [text, act] = { reconnecting: [`Reconnecting in ${left} s`, 'Try now'], paused: ['Updates paused', 'Resume'] }[s.state];
    return html`<p class=${'live-note ' + s.state} role="status"><span>${text}</span><button type="button" onClick=${() => (s.state === 'paused' ? live.toggle() : live.connect())}>${act}</button></p>`;
  }
  function Health({ h }) {
    const s = useLive(), blind = s.state === 'offline' || s.state === 'reconnecting';
    const st = !h || blind ? 'unknown' : h.status, [tone, icon, word] = U.STATUS[st];
    if (st === 'healthy' || !h || blind) return null;
    return html`<${Pop} label=${`Health: ${word}. See the details`} cls=${'health ' + tone} trigger=${html`<${Icon} name=${icon} /><span>${word}</span>`}>${h ? html`<p>${blind ? 'There is no live data. This is the last known state.' : h.reasons.length ? h.reasons.join(' ') : 'Everything is connected.'}</p><ul class="plain health-list">${h.dependencies.map((x) => html`<li><${Icon} name=${{ good: 'circle-check', notice: 'triangle-alert', bad: 'circle-x', off: 'circle-dashed' }[x.state]} cls=${'t-' + x.state} /><span>${x.name}</span><span class="muted">${x.label}</span></li>`)}</ul>` : html`<p>Asking the bot.</p>`}<//>`;
  }
  function Banners({ h, version }) {
    const s = useLive(), now = useNow(1000), [hide, setHide] = useState(false), out = [];
    if (s.state === 'offline') out.push(html`<${Banner} tone="bad" icon="wifi-off" action=${html`<${Btn} onClick=${() => live.connect()}>Reconnect<//>`}>Live data isn’t available. This is from ${dur(Math.max(1000, now - s.at))} ago.<//>`);
    if (h) {
      const d = Object.fromEntries(h.dependencies.map((x) => [x.key, x]));
      const guide = html`<${Ext} to=${DOC + 'docs/deployment.md'}>How to diagnose it<//>`;
      if (d.redis.state === 'bad') out.push(html`<${Banner} tone="bad" icon="octagon-x" action=${guide}>Redis is not answering, so new webhooks are refused${h.refused ? ` (${h.refused} so far)` : ''}. Check <code>docker compose ps</code>.<//>`);
      if (d.github.state === 'bad') out.push(html`<${Banner} tone="bad" icon="lock" action=${guide}>No summary can be posted. ${d.github.problem.text} ${d.github.problem.fix}<//>`);
      if (d.backend.state === 'bad') out.push(html`<${Banner} tone="bad" icon="lock" action=${html`<a href="#/errors">See the affected jobs</a>`}>Summaries fail. ${d.backend.problem.text} ${d.backend.problem.fix}<//>`);
      if (d.discord.label === 'Disconnected') out.push(html`<${Banner} tone="notice" icon="plug" action=${guide}>Discord is disconnected. Commands don’t work, but summaries do.<//>`);
      if (d.redis.state === 'notice') out.push(html`<${Banner} tone="notice" icon="database">There is no Redis: waiting jobs are lost when the bot restarts.<//>`);
      if (!h.history_is_stored) out.push(html`<${Banner} tone="notice" icon="database" action=${guide}>The history can’t be saved, so it is lost when the bot restarts. Check <code>DASHBOARD_DB_PATH</code>.<//>`);
    }
    if (version && version.latest && !hide) out.push(html`<${Banner} tone="info" icon="download" action=${html`<span class="row"><a href="#/about">See how to update</a><button type="button" class="bare" aria-label="Hide this notice" onClick=${() => setHide(true)}><${Icon} name="x" /></button></span>`}>Version ${version.latest} is out.<//>`);
    return html`<div class="banners">${out}</div>`;
  }

  // Tells screen readers that a job finished, once every ten seconds at most.
  function Announcer({ last }) {
    const [text, set] = useState(''), seen = useRef(), at = useRef(last); at.current = last;
    useEffect(() => { const t = setInterval(() => { if (seen.current && at.current > seen.current) set(`A job finished at ${U.clock(at.current)}`); seen.current = at.current || 1; }, 10000); return () => clearInterval(t); }, []);
    return html`<div class="sr" aria-live="polite">${text}</div>`;
  }

  function Page({ route }) {
    const p = route.path; let m;
    if ((m = p.match(/^\/activity\/delivery\/(.+)$/))) return html`<${P.Delivery} key=${p} id=${decodeURIComponent(m[1])} />`;
    if ((m = p.match(/^\/activity\/review\/(.+)$/))) return html`<${P.Review} key=${p} id=${decodeURIComponent(m[1])} />`;
    const C = { '/': P.Overview, '/activity': P.Activity, '/prs': P.Prs, '/errors': P.Errors, '/agents': P.Agents, '/settings': P.Settings, '/audit': P.Audit, '/about': P.About }[p] || P.Missing;
    return html`<${C} key=${p} params=${route.params} />`;
  }

  function Shell({ route }) {
    const h = useApi('/api/health'), err = useApi('/api/errors?tab=dead'), ver = useApi('/api/version');
    const [menu, setMenu] = useState(false), [find, setFind] = useState(false), [help, setHelp] = useState(false), [keys, setKeys] = useState(store.get('fxck-keys') !== 'off'), [, paint] = useState(0);
    const first = useRef(true), page = '/' + (route.path.split('/')[1] || ''), section = page === '/audit' || page === '/about' ? '/settings' : page;
    useEffect(() => { setMenu(false); if (first.current) { first.current = false; return; } scrollTo(0, 0); const t = setTimeout(() => { const el = document.querySelector('main h1'); if (el) el.focus({ preventScroll: true }); }, 60); return () => clearTimeout(t); }, [route.path]);
    useEffect(() => { const name = (PAGES.find(([p]) => p === page) || [, 'Not found'])[1]; document.title = `${name}, fxck-bot`; }, [page]);
    useEffect(() => { store.set('fxck-keys', keys ? 'on' : 'off'); }, [keys]);
    useEffect(() => {
      let g = 0;
      const on = (e) => {
        const k = e.key;
        if ((e.ctrlKey || e.metaKey) && k.toLowerCase() === 'k') { e.preventDefault(); setFind(true); return; }
        if (k === 'Escape') setMenu(false);
        if (!keys || e.ctrlKey || e.metaKey || e.altKey || document.querySelector('dialog[open]') || /^(INPUT|SELECT|TEXTAREA)$/.test(e.target.tagName)) return;
        if (Date.now() - g < 1200) { const to = { o: '/', a: '/activity', p: '/prs', e: '/errors' }[k]; g = 0; if (to) { e.preventDefault(); location.hash = to; return; } }
        const rows = [...document.querySelectorAll('tr[data-row]')], at = rows.findIndex((r) => r.contains(document.activeElement));
        const move = (n) => { const r = rows[Math.max(0, Math.min(rows.length - 1, n))]; if (r) { r.tabIndex = -1; r.focus(); r.scrollIntoView({ block: 'nearest' }); } };
        if (k === '/') { e.preventDefault(); setFind(true); } else if (k === '?') setHelp(true); else if (k === 'g') g = Date.now(); else if (k === 'p') live.toggle();
        else if (k === 'j') move(at + 1); else if (k === 'k') move(at < 0 ? 0 : at - 1);
        else if (k === 'Enter' && rows[at] && document.activeElement === rows[at]) location.hash = rows[at].dataset.href;
        else if (k === 'c' && rows[at]) { const b = rows[at].querySelector('[data-copy],.id'); if (b) b.click(); }
      };
      addEventListener('keydown', on); return () => removeEventListener('keydown', on);
    }, [keys]);
    const dead = err.data ? err.data.counts.dead : 0, health = h.data;
    const flip = () => { store.set('fxck-theme', theme() === 'dark' ? 'light' : 'dark'); applyTheme(); paint((n) => n + 1); };
    return html`<a class="skip" href="#content" onClick=${(e) => { e.preventDefault(); document.getElementById('content').focus(); }}>Skip to the content</a>
      <div class=${'shell' + (menu ? ' menu-open' : '')}>
        ${menu && html`<div class="scrim" onClick=${() => setMenu(false)}></div>`}
        <div class="sidebar glass"><a class="brand" href="#/" aria-label="fxck-bot, overview"><img src=${window.BRAND.dark} class="only-dark full" alt="" /><img src=${window.BRAND.light} class="only-light full" alt="" /><img src=${window.BRAND.markDark} class="only-dark tiny" alt="" /><img src=${window.BRAND.markLight} class="only-light tiny" alt="" /></a>
          <nav aria-label="Main">${NAV.map(([to, name, icon]) => html`<a href=${'#' + to} title=${name} aria-current=${to === section ? 'page' : null}><${Icon} name=${icon} size=${18} /><span>${name}</span>${to === '/errors' && dead > 0 && html`<b class="dot-count t-bad" aria-label=${`${dead} in dead-letter`}>${dead}</b>`}</a>`)}</nav>
          <div class="side-foot small"><button type="button" onClick=${() => setHelp(true)}>Keyboard shortcuts</button></div></div>
        <div class="body"><header class="topbar glass"><button type="button" class="bare burger" aria-label="Open the menu" aria-expanded=${String(menu)} onClick=${() => setMenu(!menu)}><${Icon} name="menu" size=${20} /></button>
          <button type="button" class="search-btn" onClick=${() => setFind(true)} aria-label="Search"><${Icon} name="search" /><span>Search</span></button>
          <${Health} h=${route.path === '/' ? null : health} /><${LiveNote} /><span class="gap"></span><button type="button" class="bare" aria-label=${theme() === 'dark' ? 'Use the light theme' : 'Use the dark theme'} onClick=${flip}><${Icon} name=${theme() === 'dark' ? 'sun' : 'moon'} size=${18} /></button>
          ${session.needed && html`<button type="button" class="bare" aria-label="Sign out" title="Sign out" onClick=${async () => { await request('POST', '/api/logout'); dispatchEvent(new Event('fxck:session')); }}><${Icon} name="log-out" size=${18} /></button>`}</header>
          <${Banners} h=${health} version=${ver.data} />
          <main id="content" tabindex="-1"><${Page} route=${route} /></main></div></div>
      ${find && html`<${Palette} onClose=${() => setFind(false)} />`}${help && html`<${Help} onClose=${() => setHelp(false)} on=${keys} setOn=${setKeys} />`}<${Announcer} last=${health && health.last_job_at} />`;
  }

  function App() {
    const route = useRoute(), [, paint] = useState(0);
    useEffect(() => { const on = () => paint((n) => n + 1); addEventListener('fxck:session', on); return () => removeEventListener('fxck:session', on); }, []);
    const locked = window.API.needsLogin();
    useEffect(() => { if (locked && route.path !== '/login') { const r = readRoute(), q = r.params.toString(); go('/login', { next: r.path + (q ? '?' + q : '') }, true); } if (!locked && route.path === '/login') { const n = route.params.get('next'); location.hash = n && n.startsWith('/') ? n : '/'; } }, [locked, route.path]);
    return html`<div class="backdrop" aria-hidden="true"></div>${locked ? html`<${Login} next=${route.params.get('next')} />` : route.path === '/login' ? null : html`<${Shell} route=${route} />`}<${Toasts} />`;
  }
  start().then(() => { document.getElementById('app').textContent = ''; window.htmPreact.render(html`<${App} />`, document.getElementById('app')); });
})();
