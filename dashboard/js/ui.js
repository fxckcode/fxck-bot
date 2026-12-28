/* Shared pieces: routing, data loading, status vocabulary and components.
 * Text always goes through the view library as text, never as HTML, so pull
 * request titles stay inert. */
(function () {
  const { html, useState, useEffect, useRef, useMemo, useCallback } = window.htmPreact;
  const { request, live } = window.API;
  const GH = 'https://github.com/fxckcode/fxck-bot';
  const DOC = GH + '/blob/main/';

  // ---- formatting
  const pad = (n) => String(n).padStart(2, '0');
  function dur(ms) {
    if (ms == null) return '–';
    const s = Math.max(0, Math.round(ms / 1000));
    if (ms < 950) return Math.max(1, Math.round(ms / 10) * 10) + ' ms';
    if (s < 60) return s + ' s';
    const m = Math.floor(s / 60);
    if (m < 60) return s % 60 ? `${m} min ${s % 60} s` : `${m} min`;
    const h = Math.floor(m / 60);
    if (h < 24) return m % 60 ? `${h} h ${m % 60} min` : `${h} h`;
    return h % 24 ? `${Math.floor(h / 24)} d ${h % 24} h` : `${Math.floor(h / 24)} d`;
  }
  function ago(at, now = Date.now()) {
    const s = Math.round((now - at) / 1000);
    if (s < 5) return 'just now';
    if (s < 60) return s + ' s ago';
    if (s < 3600) return Math.floor(s / 60) + ' min ago';
    if (s < 86400) return Math.floor(s / 3600) + ' h ago';
    return Math.floor(s / 86400) + ' d ago';
  }
  const full = (at) => new Date(at).toLocaleString('en', { dateStyle: 'medium', timeStyle: 'medium' });
  const clock = (at) => { const d = new Date(at); return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`; };
  const plural = (n, one, many) => `${n} ${n === 1 ? one : many || one + 's'}`;

  // ---- routing. Filters live in the address, so a view can be shared.
  function readRoute() {
    const [path, query] = location.hash.replace(/^#/, '').split('?');
    return { path: path && path !== '/' ? path.replace(/\/$/, '') : '/', params: new URLSearchParams(query || '') };
  }
  function href(path, params) {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(params || {})) if (v !== '' && v != null && v !== false) q.set(k, v);
    const text = q.toString(); return '#' + path + (text ? '?' + text : '');
  }
  const go = (path, params, replace) => { const to = href(path, params); if (replace) { history.replaceState(null, '', to); dispatchEvent(new HashChangeEvent('hashchange')); } else location.hash = to; };
  function useRoute() {
    const [route, set] = useState(readRoute);
    useEffect(() => { const on = () => set(readRoute()); addEventListener('hashchange', on); return () => removeEventListener('hashchange', on); }, []);
    return route;
  }

  // ---- live data
  function useStore(store) {
    const [, bump] = useState(0);
    useEffect(() => store.subscribe(() => bump((n) => n + 1)), [store]);
    return store;
  }
  const useLive = () => useStore(live);
  function useNow(ms = 30000) {
    const [now, set] = useState(Date.now());
    useEffect(() => { const t = setInterval(() => set(Date.now()), ms); return () => clearInterval(t); }, [ms]);
    return now;
  }
  /* Loads a route, then keeps it fresh while the live connection is up.
   * When it drops, the last data stays on screen. */
  function useApi(url, { follow = true, keep = false } = {}) {
    const stream = useLive();
    const [state, set] = useState({ url, loading: true });
    const run = useRef(0), busy = useRef(false), again = useRef(false);
    const requestedVersion = useRef(stream.version);
    const load = useCallback(async (quiet) => {
      const mine = ++run.current;
      requestedVersion.current = stream.version;
      if (!quiet) set((old) => (keep && old.data ? { ...old, url, loading: true, error: null } : { url, loading: true }));
      const r = await request('GET', url);
      if (mine !== run.current) return;
      if (r.ok) set({ url, data: r.data, at: Date.now(), loading: false });
      else if (r.status === 401) return; // the sign-in page takes over
      else set((old) => (quiet && old.data ? old : { url, error: r.error, status: r.status, loading: false }));
    }, [url]);
    useEffect(() => { load(false); }, [url]);
    useEffect(() => {
      if (!follow || stream.state !== 'live' || state.loading || stream.version === requestedVersion.current) return;
      if (busy.current) { again.current = true; return; }
      busy.current = true; load(true);
      const t = setTimeout(() => { busy.current = false; if (again.current) { again.current = false; load(true); } }, 500);
      return () => { clearTimeout(t); busy.current = false; };
    }, [stream.version, state.loading]);
    // Until the new page starts loading, the state is still the old page's.
    const own = state.url === url || (keep && state.data) ? state : { url, loading: true };
    return { ...own, reload: () => load(false), refresh: () => load(true) };
  }

  // ---- toasts and copy
  const toasts = { list: [], subs: new Set(), subscribe(fn) { this.subs.add(fn); return () => this.subs.delete(fn); }, emit() { for (const f of this.subs) f(); }, drop(id) { this.list = this.list.filter((t) => t.id !== id); this.emit(); } };
  function toast(text, { tone = 'info', link, label } = {}) { toasts.list = [...toasts.list.slice(-2), { id: Math.random(), text, tone, link, label }]; toasts.emit(); }
  async function copy(text, what = 'Copied') {
    try { await navigator.clipboard.writeText(text); } catch {
      const t = document.createElement('textarea'); t.value = text; t.style.cssText = 'position:fixed;opacity:0'; document.body.append(t); t.select();
      let done = false; try { done = document.execCommand('copy'); } catch { /* blocked */ } t.remove();
      if (!done) return toast('Your browser did not allow copying.', { tone: 'bad' });
    }
    toast(what, { tone: 'good' });
  }

  // ---- icons
  const SVG = { xmlns: 'http://www.w3.org/2000/svg', viewBox: '0 0 24 24', fill: 'none', stroke: 'currentColor', 'stroke-width': 2, 'stroke-linecap': 'round', 'stroke-linejoin': 'round' };
  function Icon({ name, size = 16, label, cls = '' }) {
    return html`<svg ...${SVG} class=${'ic ' + cls} width=${size} height=${size} aria-hidden=${label ? null : 'true'} role=${label ? 'img' : null} aria-label=${label}>${(window.ICONS[name] || []).map(([Tag, attrs]) => html`<${Tag} ...${attrs} />`)}</svg>`;
  }

  // ---- one vocabulary for every state: icon, words and tone, never colour alone
  const STATUS = {
    healthy: ['good', 'circle-check', 'Healthy'], degraded: ['notice', 'triangle-alert', 'Degraded'], down: ['bad', 'octagon-x', 'Down'], unknown: ['off', 'circle-help', 'Unknown'],
    queued: ['info', 'clock', 'Queued'], processing: ['info', 'loader', 'Processing', true], retrying: ['notice', 'rotate-ccw', 'Retrying'], posted: ['good', 'circle-check', 'Posted'], skipped: ['off', 'skip-forward', 'Skipped'], failed: ['warning', 'circle-alert', 'Failed'], dead: ['bad', 'skull', 'Dead-letter'], duplicate: ['off', 'copy', 'Duplicate, ignored'],
    review_ok: ['good', 'circle-check', 'No problems'], review_failed: ['bad', 'circle-x', 'Review failed'], critical: ['bad', 'octagon-x', 'critical'], major: ['warning', 'triangle-alert', 'major'], minor: ['notice', 'circle-alert', 'minor'],
    ci_passing: ['good', 'circle-check', 'CI passing'], ci_failing: ['bad', 'circle-x', 'CI failing'], ci_pending: ['notice', 'clock', 'CI pending'], ci_unknown: ['off', 'circle-help', 'CI unknown'],
  };
  function Badge({ s, tone, icon, children, spin, title }) {
    const [t, i, text, sp] = STATUS[s] || [];
    return html`<span class=${'badge ' + (tone || t || 'off')} title=${title}><${Icon} name=${icon || i} size=${14} cls=${spin || sp ? 'spin' : ''} /><span>${children || text}</span></span>`;
  }
  const doing = (st) => ({ reading: 'reading the pull request', reviewing: 'looking for problems', checking: `trying to refute ${plural(st.n || 0, 'finding')}`, publishing: 'publishing on GitHub' }[st.key]);
  const worst = (c) => (c.critical ? 'critical' : c.major ? 'major' : c.minor ? 'minor' : null);
  const countText = (c) => ['critical', 'major', 'minor'].filter((k) => c[k]).map((k) => `${c[k]} ${k}`).join(', ');
  function RowBadge({ row, now }) {
    if (row.type === 'review') {
      if (row.status === 'running') return html`<${Badge} s="processing">Reviewing<//>`;
      if (row.status === 'failed') return html`<${Badge} s="review_failed" />`;
      const w = worst(row.counts); return w ? html`<${Badge} s=${w}>${row.counts[w]} ${w}<//>` : html`<${Badge} s="review_ok" />`;
    }
    if (row.status === 'retrying') { const left = row.next_retry_at ? Math.max(0, row.next_retry_at - (now || Date.now())) : 0; return html`<${Badge} s="retrying">Retry ${row.attempt + 1}/${row.max} in ${dur(left < 950 ? 0 : left)}<//>`; }
    return html`<${Badge} s=${row.status} />`;
  }
  const REASONS = { 'sender is not a User': 'Sent by a bot, not a person', 'action not handled': 'Only opened, reopened and new commits are summarized' };
  function resultText(row) {
    if (row.type === 'review') {
      if (row.status === 'running') return `${row.agent} is ${doing(row.stage)}`;
      if (row.status === 'failed') return row.error.text;
      return (countText(row.counts) || 'No problems found') + (row.discarded ? `. ${row.discarded} discarded without proof` : '');
    }
    switch (row.status) {
      case 'queued': return 'Waiting for its turn';
      case 'processing': return 'Working on the summary';
      case 'retrying': case 'dead': return row.error ? row.error.text : '';
      case 'failed': return row.error ? row.error.text : 'Lost when the bot stopped';
      case 'skipped': return REASONS[row.reason] || row.reason;
      case 'posted': return `Summary ${row.created ? 'posted' : 'updated'}` + (row.labels.length ? `, ${plural(row.labels.length, 'label')}` : ', no labels');
    }
    return '';
  }

  // ---- small components
  const Rel = ({ at }) => { useNow(); return at ? html`<time datetime=${new Date(at).toISOString()} title=${full(at)}>${ago(at)}</time>` : html`<span>Never</span>`; };
  function prUrl(repo, n, event) {
    if (typeof repo !== 'string' || !/^[\w-]+\/(?!\.{1,2}$)[\w.-]+$/.test(repo) || !Number.isSafeInteger(n) || n < 1) return null;
    return `https://github.com/${repo}/${event === 'triage:issues' ? 'issues' : 'pull'}/${n}`;
  }
  function Ext({ to, children, cls = '', label }) {
    if (!to) return null;
    const stop = (e) => e.stopPropagation();
    return html`<a class=${'ext ' + cls} href=${to} target="_blank" rel="noopener noreferrer" onClick=${stop} aria-label=${label}>${children}<${Icon} name="external-link" size=${14} label=${label ? null : 'Opens GitHub'} /></a>`;
  }
  function Id({ value, short = true }) {
    const text = short && value.length > 14 ? value.slice(0, 4) + '…' + value.slice(-4) : value;
    return html`<button type="button" class="id" title=${value} aria-label=${'Copy ID ' + value} onClick=${(e) => { e.stopPropagation(); copy(value, 'ID copied'); }}><span>${text}</span><${Icon} name="copy" size=${13} /></button>`;
  }
  const Btn = ({ kind = '', icon, children, ...rest }) => html`<button type="button" class=${'btn ' + kind} ...${rest}>${icon && html`<${Icon} name=${icon} />`}${children}</button>`;
  const Skeleton = ({ rows = 6, tall }) => {
    const [slow, set] = useState(false);
    useEffect(() => { const t = setTimeout(() => set(true), 10000); return () => clearTimeout(t); }, []);
    return html`<div class="skel" role="status" aria-label="Loading">${slow && html`<p class="muted">This is taking longer than usual.</p>`}${Array.from({ length: rows }, (_, i) => html`<div class=${tall ? 'tall' : ''} style=${`--w:${[62, 84, 48, 73, 56, 90][i % 6]}%`}></div>`)}</div>`;
  };
  const Mark = ({ tone = 'quiet' }) => html`<svg class=${'mark ' + tone} viewBox="0 0 112 112" width="72" height="72" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><g transform="translate(-8 -9)" stroke-width="7"><path d="M42 49v17c0 10 8 18 18 18h3l-4 15 20-16c5-3 7-9 7-17V49" /><circle cx="42" cy="40" r="9" /><circle cx="86" cy="40" r="9" /><path class="dash" d="M55 64h11m7 0h1" stroke-width="5" /></g></svg>`;
  const Empty = ({ title, children, tone }) => html`<div class="empty"><${Mark} tone=${tone} /><h3>${title}</h3><div class="muted">${children}</div></div>`;
  const Failed = ({ error, retry }) => html`<div class="empty" role="alert"><${Icon} name="circle-alert" size=${32} cls="t-bad" /><h3>${error.message}</h3><p class="muted">Try again. If it keeps happening, look for this ID in the bot’s logs.</p><div class="row center"><${Btn} kind="main" icon="refresh-cw" onClick=${retry}>Try again<//><${Id} value=${error.correlation_id} short=${false} /></div></div>`;
  function Load({ q, rows, tall, children }) {
    if (q.error) return html`<${Failed} error=${q.error} retry=${q.reload} />`;
    if (!q.data) return html`<${Skeleton} rows=${rows} tall=${tall} />`;
    return children(q.data);
  }
  function Pop({ label, trigger, cls = '', children }) {
    const [open, set] = useState(false); const box = useRef(), btn = useRef();
    useEffect(() => {
      if (!open) return;
      const out = (e) => { if (!box.current.contains(e.target)) set(false); };
      const key = (e) => { if (e.key === 'Escape') { set(false); btn.current.focus(); } };
      addEventListener('pointerdown', out); addEventListener('keydown', key);
      return () => { removeEventListener('pointerdown', out); removeEventListener('keydown', key); };
    }, [open]);
    return html`<div class="pop" ref=${box}><button type="button" ref=${btn} class=${cls} aria-expanded=${String(open)} aria-label=${label} onClick=${() => set(!open)}>${trigger}</button>${open && html`<div class="pop-box glass">${typeof children === 'function' ? children(() => set(false)) : children}</div>`}</div>`;
  }
  /* The browser's own dialog: it traps focus, closes with Esc and gives focus back. */
  function Dialog({ title, onClose, cls = '', children }) {
    const ref = useRef();
    useEffect(() => { const d = ref.current; d.showModal(); return () => d.close(); }, []);
    return html`<dialog ref=${ref} class=${'glass ' + cls} aria-label=${title} onCancel=${(e) => { e.preventDefault(); onClose(); }} onClick=${(e) => { if (e.target === ref.current) onClose(); }}><div class="dialog-in">${children}</div></dialog>`;
  }
  function Toasts() {
    const { list } = useStore(toasts);
    return html`<div class="toasts" aria-live="polite" role="status">${list.map((t) => html`<${Toast} key=${t.id} t=${t} />`)}</div>`;
  }
  function Toast({ t }) {
    const [hold, set] = useState(false);
    useEffect(() => { if (hold) return; const x = setTimeout(() => toasts.drop(t.id), 5000); return () => clearTimeout(x); }, [hold]);
    const icon = { good: 'circle-check', bad: 'circle-alert', info: 'info' }[t.tone];
    return html`<div class="toast glass" onMouseEnter=${() => set(true)} onMouseLeave=${() => set(false)} onFocusIn=${() => set(true)} onFocusOut=${() => set(false)}><${Icon} name=${icon} size=${18} cls=${'t-' + t.tone} /><span>${t.text}${t.link && html` <a href=${t.link}>${t.label}</a>`}</span><button type="button" class="bare" aria-label="Close" onClick=${() => toasts.drop(t.id)}><${Icon} name="x" /></button></div>`;
  }
  const Tabs = ({ items, current, label }) => html`<nav class="tabs" aria-label=${label}>${items.map(([key, text, to, count]) => html`<a href=${to} aria-current=${key === current ? 'page' : null}>${text}${count != null && html`<b>${count}</b>`}</a>`)}</nav>`;
  const Banner = ({ tone, icon, children, action }) => html`<div class=${'banner ' + tone} role=${tone === 'bad' ? 'alert' : 'status'}><${Icon} name=${icon} size=${18} /><p>${children}</p>${action}</div>`;
  /* A whole row opens its detail; the link inside still works for new tabs. */
  const rowProps = (to) => ({ 'data-row': '', 'data-href': to, onClick: (e) => { if (!e.target.closest('a,button') && !String(getSelection())) location.hash = to; } });
  const PrCell = ({ row, to }) => html`<a class="pr" href=${to}><span class="mono">${row.repo}#${row.pr}</span></a><span class="title" title=${row.title}>${row.title}</span>`;

  const STAGE_LABEL = { reading: 'Read the pull request', reviewing: 'Look for problems', checking: 'Try to refute findings', publishing: 'Publish on GitHub' };
  function Stepper({ stages, status, limit, compact }) {
    const now = useNow(status === 'running' ? 1000 : 30000);
    return html`<ol class=${'stepper' + (compact ? ' compact' : '')}>${Object.keys(STAGE_LABEL).map((key) => {
      const st = stages.find((x) => x.key === key), state = !st ? 'todo' : st.failed ? 'bad' : st.finished_at ? 'done' : 'now';
      const spent = st && (st.finished_at || now) - st.started_at, near = state === 'now' && spent > 150000;
      return html`<li class=${state}><span class="node">${state === 'done' ? html`<${Icon} name="check" size=${12} />` : state === 'bad' ? html`<${Icon} name="x" size=${12} />` : ''}</span><span class="step-text"><strong>${key === 'checking' && st && st.n ? `Try to refute ${plural(st.n, 'finding')}` : STAGE_LABEL[key]}</strong>${st && html`<span class=${near ? 't-notice' : 'muted'}>${dur(spent)}${near ? `, close to the ${dur(limit)} limit` : ''}</span>`}<span class="sr">${{ todo: 'not started', done: 'done', now: 'in progress', bad: 'failed' }[state]}</span></span></li>`;
    })}</ol>`;
  }

  window.UI = { html, useState, useEffect, useRef, useMemo, useCallback, GH, DOC, dur, ago, full, clock, plural, readRoute, href, go, useRoute, useLive, useStore, useNow, useApi, toast, copy, Icon, Badge, RowBadge, STATUS, doing, worst, countText, resultText, REASONS, Rel, prUrl, Ext, Id, Btn, Skeleton, Mark, Empty, Failed, Load, Pop, Dialog, Toasts, Tabs, Banner, rowProps, PrCell, Stepper };
})();
