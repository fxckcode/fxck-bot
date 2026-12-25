/* The screens. Each one asks the API for its data and draws every state it can be in. */
(function () {
  const U = window.UI, { html, useState, useEffect, useRef, useMemo, GH, DOC, dur, full, clock, plural, href, go, useNow, useLive, useApi, toast, copy, Icon, Badge, RowBadge, doing, resultText, REASONS, Rel, prUrl, Ext, Id, Btn, Empty, Load, Dialog, Tabs, rowProps, PrCell, Stepper } = U;
  const { request } = window.API;
  const detail = (r) => (r.type === 'review' ? '#/activity/review/' : '#/activity/delivery/') + r.id;
  const Head = ({ title, children, crumbs }) => html`<header class="page-head">${crumbs && html`<nav class="crumbs" aria-label="Breadcrumb">${crumbs}</nav>`}<div class="row between"><h1 tabindex="-1">${title}</h1>${children && html`<div class="row">${children}</div>`}</div></header>`;
  const SettingsTabs = ({ current }) => html`<${Tabs} label="Settings pages" current=${current} items=${[['settings', 'Configuration', '#/settings'], ['audit', 'Audit log', '#/audit'], ['about', 'About', '#/about']]} />`;
  const NoDiscord = ({ children }) => html`<${Empty} title="Discord is not connected"><p>${children || html`Reviews start with <code>/review</code> in Discord. It is optional.`}</p><p><${Ext} to=${GH + '#connect-discord-optional'}>Read how to connect it<//></p><//>`;

  // ================================================================ Overview
  function Overview() {
    const h = useApi('/api/health'), q = useApi('/api/queue'), run = useApi('/api/reviews/running'), act = useApi('/api/activity?limit=10'), err = useApi('/api/errors?tab=dead');
    const live = useLive();
    const now = useNow(1000), stale = live.state === 'offline' || live.state === 'reconnecting';
    const dead = err.data ? err.data.items : [], [ask, setAsk] = useState(null);
    return html`<${Head} title="Overview" />
      <section class="hero" aria-label="Health"><${Load} q=${h} rows=${2}>${(d) => {
        const s = stale ? 'unknown' : d.status, [tone, icon, word] = U.STATUS[s], up = Math.max(0, now - d.started_at);
        return html`<p class="hero-line"><${Icon} name=${icon} size=${20} cls=${'t-' + tone} /><strong class="hero-word">${word}</strong><span class="muted">${stale ? html`Last known: ${U.STATUS[d.status][2].toLowerCase()}, <${Rel} at=${d.now} />` : d.reasons.join(' ')}</span></p>
        <dl class="facts"><div><dt>Last webhook</dt><dd><${Rel} at=${d.last_webhook_at} /></dd></div><div><dt>Last finished job</dt><dd><${Rel} at=${d.last_job_at} /></dd></div><div><dt>Up for</dt><dd>${dur(up < 60000 ? up : Math.floor(up / 60000) * 60000)}</dd></div></dl>`;
      }}<//></section>
      <div class="over"><div class="stack-l">
        ${dead.length > 0 && html`<section class="card flush" aria-labelledby="e-h"><div class="card-head"><h2 id="e-h">${plural(dead.length, 'job')} gave up</h2>${dead.length > 3 && html`<a href="#/errors">See all ${dead.length}</a>`}</div><ul class="plain errs">${dead.slice(0, 3).map((r) => html`<li key=${r.id}><span class="err-pr"><a class="mono" href=${detail(r)}>${r.repo}#${r.pr}</a><span class="muted title">${r.title}</span></span><span class="err-why">${r.error.text}<span class="muted small block"><${Rel} at=${r.finished_at} /></span></span><${Btn} onClick=${() => setAsk(r)} aria-label=${`Retry ${r.repo}#${r.pr}`}>Retry<//></li>`)}</ul></section>`}
        <section class="card" aria-labelledby="r-h"><div class="card-head"><h2 id="r-h">Reviews in progress</h2>${run.data && html`<span class="muted">${run.data.items.length} of ${run.data.limit}</span>`}</div><${Load} q=${run} rows=${3}>${(d) => d.items.length ? html`<div class="runs">${d.items.map((r) => html`<article key=${r.id}><div class="row between"><div class="run-title"><a href=${detail(r)} class="mono">${r.repo}#${r.pr}</a><span class="title">${r.title}</span></div><span class="muted"><strong class="strong">${r.agent}</strong> for ${dur(now - r.started_at)}</span></div><${LiveStepper} id=${r.id} /></article>`)}</div>` : d.discord === 'off' ? html`<${NoDiscord} />` : html`<p class="muted">None. Start one with <code>/review</code> in Discord.</p>`}<//></section>
        <section class="card flush" aria-labelledby="a-h"><div class="card-head"><h2 id="a-h">Recent activity</h2><a href="#/activity">See all</a></div><${Load} q=${act}>${(d) => d.items.length ? html`<${ActivityTable} rows=${d.items} brief />` : html`<${FirstWebhook} />`}<//></section>
      </div>
      <div class="rail">
        <section class="card" aria-labelledby="q-h"><h2 id="q-h">Queue</h2><${Load} q=${q} rows=${4}>${(d) => html`${!d.available && html`<p class="muted">Redis is not answering, so nobody knows what is waiting.</p>`}
          <div class="counts">${[['Waiting', d.queue, '#/activity?status=running'], ['Working', d.processing, '#/activity?status=running', ' of ' + d.limit], ['Retrying', d.delayed, '#/errors?tab=delayed'], ['Dead-letter', d.dead, '#/errors']].map(([l, n, to, of]) => html`<a href=${to}><span>${l}</span><span class=${'num' + (l === 'Dead-letter' && n ? ' t-bad' : '')}>${n == null ? '?' : n}${of && html`<small>${of}</small>`}</span></a>`)}</div>
          <${Chart} hours=${d.hours} />`}<//></section>
        ${h.data && html`<section class="card" aria-labelledby="c-h"><h2 id="c-h">Connections</h2><ul class="deps">${h.data.dependencies.map((x) => html`<li title=${'Checked ' + U.ago(h.data.checked_at, now)}><span>${x.name}</span><span class="dep">${x.state !== 'good' && html`<${Icon} name=${{ notice: 'triangle-alert', bad: 'circle-x', off: 'circle-dashed' }[x.state]} cls=${'t-' + x.state} />`}${x.label}</span><span class="muted small">${x.detail}</span></li>`)}</ul></section>`}
      </div></div>${ask && html`<${RetryDialog} rows=${[ask]} onClose=${() => setAsk(null)} />`}`;
  }
  const FirstWebhook = () => html`<${Empty} title="No webhooks yet">Open a test pull request in a repository where the app is installed.<//>`;
  function LiveStepper({ id }) { const v = useApi('/api/reviews/' + id); return v.data ? html`<${Stepper} compact stages=${v.data.stages} status=${v.data.status} limit=${v.data.step_limit_ms} />` : html`<${U.Skeleton} rows=${1} />`; }
  function Chart({ hours }) {
    const max = Math.max(4, ...hours.map((h) => h.done + h.failed)), done = hours.reduce((a, h) => a + h.done, 0), failed = hours.reduce((a, h) => a + h.failed, 0);
    return html`<figure class="chart"><div class="bars" role="img" aria-label=${`Last 24 hours: ${done} finished, ${failed} gave up.`}>${hours.map((h) => html`<span title=${`${new Date(h.from).getHours()}:00 to ${new Date(h.from + 36e5).getHours()}:00. ${h.done} finished, ${h.failed} gave up`}><i class="f" style=${`height:${(h.failed / max) * 100}%`}></i><i style=${`height:${(h.done / max) * 100}%`}></i></span>`)}</div><figcaption class="small"><span><b class="key"></b>${done} finished</span><span><b class="key f"></b>${failed} gave up</span><span class="muted">Last 24 hours</span></figcaption></figure>`;
  }

  // ================================================================ Activity
  function ActivityTable({ rows, brief }) {
    const ticking = rows.some((r) => r.status === 'retrying' || r.status === 'running'), now = useNow(ticking ? 1000 : 30000);
    return html`<table class=${'table' + (brief ? ' brief' : '')}><thead><tr><th scope="col" class="c-status">Status</th><th scope="col">Pull request</th>${!brief && html`<th scope="col" class="c-type">Type</th>`}<th scope="col">Result</th>${!brief && html`<th scope="col" class="c-num hide-m">Tries</th><th scope="col" class="c-time hide-m">Took</th>`}<th scope="col" class="c-when">When</th>${!brief && html`<th scope="col" class="c-act"><span class="sr">Actions</span></th>`}</tr></thead>
      <tbody>${rows.map((r) => html`<tr key=${r.id} ...${rowProps(detail(r))}><td><${RowBadge} row=${r} now=${now} /></td><th scope="row"><${PrCell} row=${r} to=${detail(r)} /></th>${!brief && html`<td class="muted">${r.type === 'review' ? html`review, <span class="mono">${r.agent}</span>` : html`webhook, <span class="mono">${r.action}</span>`}</td>`}<td class="c-result">${resultText(r)}</td>${!brief && html`<td class="num-cell hide-m">${r.type === 'webhook' && r.attempt && r.status !== 'skipped' ? `${r.attempt}/${r.max}` : '–'}</td><td class="num-cell hide-m">${r.finished_at ? dur(r.finished_at - r.started_at) : r.status === 'running' ? dur(now - r.started_at) : '–'}</td>`}<td class="muted c-w"><${Rel} at=${r.at} /></td>${!brief && html`<td class="acts"><${Ext} to=${prUrl(r.repo, r.pr, r.event)} label=${`Open ${r.repo}#${r.pr} on GitHub`} /><button type="button" class="bare" data-copy aria-label=${'Copy ID ' + r.id} title="Copy ID" onClick=${() => copy(r.id, 'ID copied')}><${Icon} name="copy" /></button></td>`}</tr>`)}</tbody></table>`;
  }
  const RESULTS = [['posted', 'Posted'], ['skipped', 'Skipped'], ['running', 'In progress'], ['retrying', 'Retrying'], ['failed', 'Failed'], ['dead', 'Dead-letter'], ['review_ok', 'Review: no problems'], ['review_findings', 'Review: with findings'], ['review_failed', 'Review: failed']];
  const Select = ({ label, value, onChange, options, all }) => html`<label class="field"><span>${label}</span><select value=${value || ''} onChange=${(e) => onChange(e.target.value)}><option value="">${all}</option>${options.map(([v, t]) => html`<option value=${v} selected=${v === value}>${t}</option>`)}</select></label>`;
  const SearchField = ({ value, onChange, placeholder, label }) => {
    const [text, set] = useState(value || ''); const t = useRef();
    useEffect(() => { set(value || ''); }, [value]);
    return html`<label class="field search"><span>${label}</span><span class="with-icon"><${Icon} name="search" /><input type="search" value=${text} placeholder=${placeholder} onInput=${(e) => { const v = e.target.value; set(v); clearTimeout(t.current); t.current = setTimeout(() => onChange(v), 250); }} /></span></label>`;
  };
  function Filters({ count, onClear, children }) {
    const [open, set] = useState(false);
    return html`<div class=${'filters' + (open ? ' open' : '')}><${Btn} cls icon="sliders-horizontal" aria-expanded=${String(open)} onClick=${() => set(!open)}>Filters${count ? ` (${count})` : ''}<//><div class="filter-row">${children}${count > 0 && html`<${Btn} kind="quiet" icon="x" onClick=${onClear}>Clear filters<//>`}</div></div>`;
  }
  function Activity({ params }) {
    const names = ['type', 'status', 'repo', 'agent', 'range', 'from', 'to', 'q'], f = Object.fromEntries(names.map((k) => [k, params.get(k) || '']));
    const page = +params.get('page') || 1, count = names.filter((k) => f[k] && !(k === 'to' && f.from)).length;
    const [scrolled, setScrolled] = useState(false), [frozen, setFrozen] = useState(null);
    useEffect(() => { const on = () => setScrolled(scrollY > 140); addEventListener('scroll', on, { passive: true }); return () => removeEventListener('scroll', on); }, []);
    const held = scrolled || count > 0 || page > 1;
    // The days are the ones of whoever is looking, so they become exact times here.
    const { from, to, ...rest } = f, time = (day, end) => (day ? new Date(day + (end ? 'T23:59:59.999' : 'T00:00')).getTime() : '');
    const query = new URLSearchParams(Object.entries({ ...rest, since: time(from), until: time(to, true), page: page > 1 ? page : '' }).filter(([, v]) => v));
    if (held && frozen) query.set('as_of', frozen);
    const q = useApi('/api/activity?' + query, { keep: true });
    // New rows never push the table while someone is reading it.
    useEffect(() => { if (held && !frozen && q.data) setFrozen(q.data.now); if (!held && frozen) setFrozen(null); }, [held, q.data]);
    const set = (k, v) => { setFrozen(null); go('/activity', { ...f, [k]: v, ...(k === 'range' ? { from: '', to: '' } : {}), ...(k === 'from' || k === 'to' ? { range: '' } : {}) }, true); };
    const [custom, setCustom] = useState(!!(f.from || f.to)), lv = useLive();
    const save = async (kind) => {
      const all = await request('GET', '/api/activity?' + new URLSearchParams([...query, ['limit', 5000], ['page', 1]]));
      if (!all.ok) return toast(all.error.message, { tone: 'bad' });
      // Titles stay out: in private repositories they can be sensitive.
      const rows = all.data.items.map((r) => ({ id: r.id, type: r.type, repo: r.repo, pull_request: r.pr, action: r.action || '', agent: r.agent || '', status: r.status, result: resultText(r), at: new Date(r.at).toISOString() }));
      const cell = (v) => { const t = String(v); return '"' + (/^[=+\-@]/.test(t) ? "'" + t : t).replace(/"/g, '""') + '"'; };
      const text = kind === 'json' ? JSON.stringify(rows, null, 2) : [Object.keys(rows[0] || { id: '' }).join(','), ...rows.map((r) => Object.values(r).map(cell).join(','))].join('\r\n');
      window.saveFile('fxck-bot-activity.' + kind, text, kind === 'json' ? 'application/json' : 'text/csv');
    };
    const d = q.data;
    return html`<${Head} title="Activity"><${Btn} onClick=${() => window.API.live.toggle()}>${lv.state === 'paused' ? 'Resume updates' : 'Pause updates'}<//><${U.Pop} cls="btn" trigger=${html`<${Icon} name="download" />Export`}>${(close) => html`<div class="menu"><p class="muted small">What you see now, without titles.</p><button type="button" onClick=${() => { save('csv'); close(); }}>Save as CSV</button><button type="button" onClick=${() => { save('json'); close(); }}>Save as JSON</button></div>`}<//><//>
      <${Filters} count=${count} onClear=${() => { setFrozen(null); setCustom(false); go('/activity', {}, true); }}>
        <${SearchField} label="Search" value=${f.q} onChange=${(v) => set('q', v)} placeholder="Delivery ID or owner/repo#123" />
        <${Select} label="Type" all="All types" value=${f.type} onChange=${(v) => set('type', v)} options=${[['webhook', 'Webhooks'], ['review', 'Reviews']]} />
        <${Select} label="Result" all="All results" value=${f.status} onChange=${(v) => set('status', v)} options=${RESULTS} />
        <${Select} label="Repository" all="All repositories" value=${f.repo} onChange=${(v) => set('repo', v)} options=${((d && d.repos) || []).map((r) => [r, r])} />
        <${Select} label="Agent" all="All agents" value=${f.agent} onChange=${(v) => set('agent', v)} options=${((d && d.agents) || []).map((a) => [a, a])} />
        <${Select} label="When" all="Any time" value=${custom ? 'custom' : f.range} onChange=${(v) => { setCustom(v === 'custom'); if (v !== 'custom') { setFrozen(null); go('/activity', { ...f, range: v, from: '', to: '' }, true); } }} options=${[['1h', 'Last hour'], ['24h', 'Last 24 hours'], ['7d', 'Last 7 days'], ['30d', 'Last 30 days'], ['custom', 'Choose dates']]} />
        ${custom && html`<label class="field"><span>From</span><input type="date" value=${f.from} onChange=${(e) => set('from', e.target.value)} /></label><label class="field"><span>To</span><input type="date" value=${f.to} onChange=${(e) => set('to', e.target.value)} /></label>`}
      <//>
      ${d && d.newer > 0 && html`<div class="newer"><button type="button" class="pill-btn" onClick=${() => { setFrozen(null); if (page > 1) go('/activity', f, true); scrollTo({ top: 0, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' }); }}><${Icon} name="arrow-up" />${d.newer} new, show</button></div>`}
      <section class=${'card flush' + (q.loading && d ? ' busy' : '')} aria-label="Activity"><${Load} q=${q} rows=${12}>${(x) => !x.any ? html`<${FirstWebhook} />` : !x.items.length ? html`<${Empty} title="Nothing matches these filters"><${Btn} onClick=${() => { setCustom(false); go('/activity', {}, true); }}>Clear filters<//><//>` : html`<${ActivityTable} rows=${x.items} /><footer class="table-foot"><span class="muted">${x.total} in total. History is kept for ${x.retention_days} days.</span><span class="row"><a class="btn" aria-disabled=${x.page < 2 ? 'true' : null} href=${x.page < 2 ? null : href('/activity', { ...f, page: x.page - 1 > 1 ? x.page - 1 : '' })}>Previous</a><span>Page ${x.page} of ${x.pages}</span><a class="btn" aria-disabled=${x.page >= x.pages ? 'true' : null} href=${x.page >= x.pages ? null : href('/activity', { ...f, page: x.page + 1 })}>Next</a></span></footer>`}<//></section>`;
  }

  // ================================================================ Delivery trace
  const STEP = { token: 'Get an installation token', fetch: 'Read the pull request and its diff', backend: 'Write the summary', publish: 'Post it on GitHub' };
  const Node = ({ state = 'done', title, at, ms, children }) => html`<li class=${'node-row ' + state}><span class="node">${state === 'bad' ? html`<${Icon} name="x" size=${12} />` : state === 'done' ? html`<${Icon} name="check" size=${12} />` : ''}</span><div class="node-body"><div class="row between"><strong>${title}</strong><span class="muted mono small">${at && html`<time datetime=${new Date(at).toISOString()} title=${full(at)}>${clock(at)}</time>`}${ms != null && html`, ${dur(ms)}`}</span></div>${children}</div></li>`;
  function Attempt({ a, max, open, now }) {
    const state = a.error ? 'bad' : a.finished_at ? 'done' : 'now';
    return html`<li class=${'node-row ' + state}><span class="node">${state === 'bad' ? html`<${Icon} name="x" size=${12} />` : state === 'done' ? html`<${Icon} name="check" size=${12} />` : ''}</span><details class="node-body" open=${open}><summary><span class="row between"><strong>Attempt ${a.n} of ${max}</strong><span class="muted mono small">${clock(a.started_at)}, ${dur((a.finished_at || now) - a.started_at)}</span></span></summary>
      ${a.steps.length > 0 && html`<ul class="steps">${a.steps.map((s) => html`<li><${Icon} name=${s.failed ? 'circle-x' : s.ms == null ? 'loader' : 'check'} cls=${s.failed ? 't-bad' : s.ms == null ? 'spin t-info' : 't-good'} /><span>${STEP[s.key]}${s.key === 'fetch' && a.cut && s.ms != null && html` <span class="muted">The diff was cut at 60,000 bytes.</span>`}</span><span class="muted mono small">${dur(s.ms == null ? now - s.at : s.ms)}</span></li>`)}</ul>`}
      ${a.error && html`<p class="fail-text">${a.error.text}</p>`}${a.next_retry_at && html`<p class="muted">${a.next_retry_at > now ? html`Next try in ${dur(a.next_retry_at - now)}.` : html`Tried again after ${dur(a.next_retry_at - a.finished_at)}.`}</p>`}</details></li>`;
  }
  function Delivery({ id }) {
    const q = useApi('/api/deliveries/' + encodeURIComponent(id)); const busy = q.data && !['posted', 'skipped', 'dead', 'failed'].includes(q.data.status); const now = useNow(busy ? 1000 : 30000);
    const [ask, setAsk] = useState(false);
    if (q.status === 404) return html`<${NotKept} text=${q.error.message} />`;
    return html`<${Load} q=${q} rows=${8}>${(d) => {
      const rounds = Array.from({ length: d.round }, (_, i) => i + 1), pull = prUrl(d.repo, d.pr, d.event);
      return html`<${Head} crumbs=${html`<a href="#/activity">Activity</a><${Icon} name="chevron-right" size=${14} /><span>Delivery ${d.id.slice(0, 4)}…</span>`} title=${`${d.repo}#${d.pr}`}><${RowBadge} row=${d} now=${now} /><//>
      <p class="sub">${d.title}</p>
      <div class="split"><section class="card" aria-labelledby="t-h"><h2 id="t-h">What happened</h2><ol class="timeline">
        <${Node} title="Received" at=${d.received_at}><p class="muted">The signature is valid. GitHub got a 202.</p><//>
        ${d.duplicates.map((at) => html`<${Node} title="Received again" at=${at} state="off"><p><${Badge} s="duplicate" /></p><//>`)}
        <${Node} title="Queued" at=${d.received_at + 12}><p class="muted">First time this delivery is seen.</p><//>
        ${rounds.map((r) => { const list = d.attempts.filter((a) => a.round === r), by = d.retries.find((x) => x.round === r); return html`${by && html`<${Node} title=${`Retried by ${by.by}`} at=${by.at}><p class="muted">The attempts start again from one.</p><//>`}${d.status === 'skipped' ? null : list.map((a, i) => html`<${Attempt} key=${r + '-' + a.n} a=${a} max=${d.max} now=${now} open=${r === d.round && i === list.length - 1} />`)}${list.length > 0 && list[list.length - 1].error && list[list.length - 1].finished_at && !list[list.length - 1].next_retry_at && (r < d.round || d.status === 'dead') && html`<${Node} state="bad" title="Moved to the dead-letter list" at=${list[list.length - 1].finished_at}><p class="muted">It used its ${d.max} attempts. Nothing was posted.</p><//>`}`; })}
        ${d.status === 'queued' && html`<${Node} state="now" title="Waiting for its turn" />`}
        ${d.status === 'failed' && html`<${Node} state="bad" title="Stopped" at=${d.finished_at}><p class="muted">${resultText(d).replace(/\.+$/, '')}. ${d.error ? d.error.fix : 'Push again to the pull request to get a summary.'}</p><//>`}
        ${d.status === 'skipped' && html`<${Node} state="off" title="Skipped" at=${d.finished_at}><p class="muted">${REASONS[d.reason] || d.reason}.</p><//>`}
        ${d.status === 'posted' && html`<${Node} title=${d.created ? 'Summary posted' : 'Summary updated'} at=${d.finished_at}><div class="chips">${d.labels.length ? d.labels.map((l) => html`<span class="chip">${l}</span>`) : html`<span class="muted">No label matched.</span>`}</div><//>`}
      </ol></section>
      <aside class="card side" aria-label="Details"><dl class="kv"><div><dt>Delivery ID</dt><dd><${Id} value=${d.id} /></dd></div><div><dt>Event</dt><dd class="mono">${d.event}, ${d.action}</dd></div><div><dt>Sent by</dt><dd>${d.sender}</dd></div><div><dt>Received</dt><dd><${Rel} at=${d.received_at} /></dd></div><div><dt>Total time</dt><dd>${d.finished_at ? dur(d.finished_at - d.received_at) : dur(now - d.received_at)}</dd></div></dl>
        ${pull && html`<div class="stack"><${Ext} to=${pull}>${d.event === 'triage:issues' ? 'See the issue' : 'See the pull request'}<//></div>`}
        ${d.status === 'dead' && html`<div class="stack"><p>${d.error.fix}</p><${Btn} kind="main" icon="rotate-ccw" onClick=${() => setAsk(true)}>Retry<//></div>`}
        <p class="muted small">The payload, the diff and the model’s answer are never shown here.</p></aside></div>
      ${ask && html`<${RetryDialog} rows=${[d]} onClose=${() => setAsk(false)} />`}`;
    }}<//>`;
  }
  const NotKept = ({ text }) => html`<${Empty} title="No record found"><p>${text}</p><p><a class="btn" href="#/activity">Back to activity</a></p><//>`;

  // ================================================================ Review trace
  function Review({ id }) {
    const q = useApi('/api/reviews/' + encodeURIComponent(id)), now = useNow(1000);
    if (q.status === 404) return html`<${NotKept} text=${q.error.message} />`;
    return html`<${Load} q=${q} rows=${8}>${(v) => html`<${Head} crumbs=${html`<a href="#/activity">Activity</a><${Icon} name="chevron-right" size=${14} /><span>Review</span>`} title=${`Review of ${v.repo}#${v.pr}`}><${RowBadge} row=${v} /><//><p class="sub">${v.title}</p>
      <div class="split"><div class="stack-l"><section class="card" aria-labelledby="s-h"><h2 id="s-h">Steps</h2><${Stepper} stages=${v.stages} status=${v.status} limit=${v.step_limit_ms} /></section>
        ${v.status === 'done' && html`<section class="card" aria-labelledby="f-h"><h2 id="f-h">Result</h2><div class="sev">${['critical', 'major', 'minor'].map((k) => html`<div><${Icon} name=${U.STATUS[k][1]} size=${20} cls=${v.counts[k] ? 't-' + U.STATUS[k][0] : 't-off'} /><span class="num">${v.counts[k]}</span><span class="muted">${k}</span></div>`)}<div><${Icon} name="circle-dashed" size=${20} cls="t-off" /><span class="num">${v.discarded}</span><span class="muted">discarded without proof</span></div></div>
          ${v.findings.length ? html`<ul class="plain finds">${v.findings.map((f) => html`<li><${Badge} s=${f.severity} /><span><strong>${f.title}</strong><span class="mono muted small">${f.path}${f.line ? ':' + f.line : ''}</span></span></li>`)}</ul>` : html`<p class="muted">The agent found nothing it could prove.</p>`}</section>`}
        ${v.status === 'failed' && html`<section class="card" role="alert"><h2>Why it stopped</h2><p>${v.error.text}</p><p class="muted">${v.error.fix}</p></section>`}</div>
      <aside class="card side" aria-label="Details"><dl class="kv"><div><dt>Agent</dt><dd class="mono">${v.agent}</dd></div><div><dt>Asked by</dt><dd>Discord user <span class="mono">${v.by}</span></dd></div><div><dt>Started</dt><dd><${Rel} at=${v.started_at} /></dd></div><div><dt>Total time</dt><dd>${dur((v.finished_at || now) - v.started_at)}</dd></div></dl><div class="stack">${v.url && html`<${Ext} to=${v.url}>Open the review on GitHub<//>`}<${Ext} to=${prUrl(v.repo, v.pr)}>See the pull request<//></div><p class="muted small">Findings are suggestions. The evidence stays on GitHub.</p></aside></div>`}<//>`;
  }

  // ================================================================ Pull requests
  const CI_HELP = 'No checks ran, or the app can’t read them. It needs read-only access to Checks and Commit statuses.';
  function PrReview({ r }) {
    if (r.state === 'running') return html`<a href=${'#/activity/review/' + r.id}><${Badge} s="processing">${r.agent} is ${doing(r.stage)}<//></a>`;
    if (r.state === 'none') return html`<${Badge} tone="off" icon="circle-dashed">Not reviewed<//>`;
    const Link = ({ children }) => (r.id ? html`<a href=${'#/activity/review/' + r.id}>${children}</a>` : html`<${Ext} to=${r.url}>${children}<//>`);
    return html`<${Link}>${r.state === 'current' ? html`<${Badge} tone="good" icon="circle-check">Reviewed <${Rel} at=${r.at} /><//>` : html`<${Badge} tone="notice" icon="refresh-cw">Reviewed, new commits since<//>`}<//>`;
  }
  function Prs({ params }) {
    const f = Object.fromEntries(['q', 'ci', 'review', 'drafts', 'sort'].map((k) => [k, params.get(k) || '']));
    const q = useApi('/api/prs', { follow: false, keep: true }), live = useLive();
    // Not pushed by the bot: GitHub is asked on demand and once a minute.
    useEffect(() => { const t = setInterval(() => { if (live.state === 'live' && !document.hidden) q.refresh(); }, 60000); return () => clearInterval(t); }, [live.state]);
    const set = (k, v) => go('/prs', { ...f, [k]: v }, true), count = ['q', 'ci', 'review', 'drafts'].filter((k) => f[k]).length;
    const show = (p) => (!f.q || (p.title + ' ' + p.author + ' #' + p.n).toLowerCase().includes(f.q.toLowerCase())) && (!f.ci || p.ci === f.ci) && (!f.review || p.review.state === f.review) && (!f.drafts || !p.draft);
    const err = q.error;
    return html`<${Head} title="Open pull requests">${q.data && html`<span class="muted">Asked GitHub <${Rel} at=${q.data.checked_at} /></span>`}<${Btn} icon="refresh-cw" onClick=${q.reload} disabled=${q.loading}>Refresh<//><//>
      <${Filters} count=${count} onClear=${() => go('/prs', { sort: f.sort }, true)}><${SearchField} label="Search" placeholder="Title or author" value=${f.q} onChange=${(v) => set('q', v)} /><${Select} label="CI" all="Any CI state" value=${f.ci} onChange=${(v) => set('ci', v)} options=${[['passing', 'Passing'], ['failing', 'Failing'], ['pending', 'Pending'], ['unknown', 'Unknown']]} /><${Select} label="Review" all="Any review state" value=${f.review} onChange=${(v) => set('review', v)} options=${[['current', 'Reviewed'], ['outdated', 'New commits since'], ['none', 'Not reviewed'], ['running', 'In progress']]} /><${Select} label="Order" all="Oldest first" value=${f.sort} onChange=${(v) => set('sort', v)} options=${[['new', 'Newest first']]} /><label class="check"><input type="checkbox" checked=${!!f.drafts} onChange=${(e) => set('drafts', e.target.checked ? 'hide' : '')} />Hide drafts</label><//>
      ${err && err.code === 'github_rate' ? html`<section class="card"><${Empty} title="GitHub limited the requests"><p>Try again in a few minutes. Webhooks and summaries keep working.</p><p><${Btn} onClick=${q.reload}>Try again<//></p><//></section>` : html`<${Load} q=${q} rows=${10}>${(d) => {
        if (!d.installed) return html`<section class="card"><${Empty} title="The GitHub App is not installed anywhere"><p>Install it on a repository to see its pull requests.</p><p><${Ext} to=${GH + '#install-the-app-on-pilot-repositories'}>Read how to install it<//></p><//></section>`;
        if (!d.groups.length) return html`<section class="card"><${Empty} title="No open pull requests">None in the repositories where the app is installed.<//></section>`;
        const groups = d.groups.map((g) => ({ ...g, shown: g.items.filter(show).sort((a, b) => (f.sort === 'new' ? b.created_at - a.created_at : a.created_at - b.created_at)) })).filter((g) => g.shown.length || !count);
        if (!groups.length && count) return html`<section class="card"><${Empty} title="Nothing matches these filters"><${Btn} onClick=${() => go('/prs', {}, true)}>Clear filters<//><//></section>`;
        return html`<div class="stack-l">${d.failed > 0 && html`<section class="card row between"><span class="row"><${Icon} name="triangle-alert" cls="t-notice" size=${18} /><span>${plural(d.failed, 'account')} could not be read, so some repositories are missing.</span></span><${Btn} icon="refresh-cw" onClick=${q.reload}>Try again<//></section>`}${groups.map((g) => html`<details class="card flush group" open key=${g.repo}><summary><${Icon} name="chevron-right" cls="chev" /><h2 class="mono">${g.repo}</h2><span class="muted">${g.total} open</span><span class="push"><${Ext} to=${`https://github.com/${g.repo}/pulls`}>See on GitHub<//></span></summary>
          <table class="table prs"><thead><tr><th scope="col">Pull request</th><th scope="col" class="c-author hide-m">Author</th><th scope="col" class="c-ci">CI</th><th scope="col" class="c-review">Review</th><th scope="col" class="c-when">Opened</th></tr></thead><tbody>${g.shown.map((p) => html`<tr key=${p.n} data-row data-href=${href('/activity', { q: `${p.repo}#${p.n}` })}><th scope="row"><span class="pr-line"><${Ext} to=${prUrl(p.repo, p.n)} cls="mono">#${p.n}<//>${p.draft && html`<span class="chip">Draft</span>`}</span><span class="title" title=${p.title}>${p.title}</span></th><td class="muted hide-m">${p.author}</td><td><${Badge} s=${'ci_' + p.ci} title=${p.ci === 'unknown' ? CI_HELP : null} /></td><td><${PrReview} r=${p.review} /></td><td class="muted c-w"><${Rel} at=${p.created_at} /></td></tr>`)}</tbody></table>
          ${g.total > g.items.length && html`<p class="table-foot muted">Showing the ${g.items.length} oldest of ${g.total}.</p>`}</details>`)}</div>
          ${d.groups.some((g) => g.items.some((p) => p.ci === 'unknown')) && html`<p class="muted foot-note"><${Icon} name="circle-help" /> CI unknown: ${CI_HELP.charAt(0).toLowerCase() + CI_HELP.slice(1)}</p>`}`;
      }}<//>`}`;
  }

  // ================================================================ Errors
  function RetryDialog({ rows, onClose }) {
    const [busy, set] = useState(false), one = rows.length === 1 ? rows[0] : null;
    const send = async () => {
      set(true); let good = 0, last;
      for (const r of rows) { const x = await request('POST', `/api/deliveries/${r.id}/retry`); if (x.ok) good++; else last = x; }
      onClose();
      if (good) toast(good === 1 ? 'Retry queued.' : `${good} retries queued.`, { tone: 'good', link: one ? '#/activity/delivery/' + one.id : '#/activity?status=running,retrying', label: 'Follow it' });
      if (last) toast(last.error.message, { tone: last.status === 409 ? 'info' : 'bad' });
    };
    return html`<${Dialog} title="Retry" onClose=${onClose}><h2>${one ? `Retry ${one.repo}#${one.pr}?` : `Retry ${rows.length} jobs?`}</h2><ul><li>${one ? html`Delivery <span class="mono">${one.id.slice(0, 8)}</span> will be processed again, with three new attempts.` : 'Each delivery will be processed again, with three new attempts.'}</li><li>It uses the pull request as it is now, not as it was.</li><li>It can spend model quota.</li><li>Your retry is written to the audit log.</li></ul><div class="row end"><${Btn} onClick=${onClose}>Cancel<//><${Btn} kind="main" icon="rotate-ccw" disabled=${busy} onClick=${send}>${busy ? 'Queuing' : 'Retry'}<//></div><//>`;
  }
  const EVENT = { redis_down: ['bad', 'database'], redis_up: ['good', 'database'], discord_down: ['notice', 'wifi-off'], discord_up: ['good', 'plug'], auth_error: ['bad', 'lock'], auth_ok: ['good', 'lock'], started: ['off', 'zap'] };
  function Errors({ params }) {
    const tab = ['delayed', 'reviews', 'system'].includes(params.get('tab')) ? params.get('tab') : 'dead';
    const q = useApi('/api/errors?tab=' + tab), now = useNow(1000), [ask, setAsk] = useState(null), c = q.data ? q.data.counts : {};
    const groups = useMemo(() => { const m = {}; if (q.data && tab === 'dead') for (const r of q.data.items) (m[r.error.kind] = m[r.error.kind] || { ...r.error, rows: [] }).rows.push(r); return Object.values(m).sort((a, b) => b.rows.length - a.rows.length); }, [q.data, tab]);
    return html`<${Head} title="Errors" /><${Tabs} label="Kinds of error" current=${tab} items=${[['dead', 'Dead-letter', '#/errors', c.dead], ['delayed', 'Retrying', '#/errors?tab=delayed', c.delayed], ['reviews', 'Failed reviews', '#/errors?tab=reviews', c.reviews], ['system', 'System events', '#/errors?tab=system', c.system]]} />
      <${Load} q=${q} rows=${6}>${(d) => {
        if (tab === 'system') return html`<section class="card flush">${d.items.length ? html`<ul class="plain events">${d.items.map((e) => html`<li><${Icon} name=${(EVENT[e.kind] || EVENT.started)[1]} size=${18} cls=${'t-' + (EVENT[e.kind] || EVENT.started)[0]} /><span>${e.text}</span><span class="muted"><${Rel} at=${e.at} /></span></li>`)}</ul>` : html`<${Empty} title="Nothing to report">No connection has dropped.<//>`}</section>`;
        if (!d.items.length) return html`<section class="card"><${Empty} tone="proud" title=${tab === 'delayed' ? 'Nothing is waiting to retry' : tab === 'reviews' ? 'No failed reviews' : 'No errors'}>${tab === 'dead' ? 'Everything was processed.' : 'Good.'}<//></section>`;
        if (tab === 'reviews') return html`<section class="card flush"><${ActivityTable} rows=${d.items} /></section>`;
        if (tab === 'delayed') return html`<section class="card flush"><table class="table"><thead><tr><th scope="col">Pull request</th><th scope="col">Cause</th><th scope="col" class="c-num">Tries</th><th scope="col" class="c-when">Next try</th></tr></thead><tbody>${d.items.map((r) => html`<tr key=${r.id} ...${rowProps(detail(r))}><th scope="row"><${PrCell} row=${r} to=${detail(r)} /></th><td>${r.error.text}</td><td class="num-cell">${r.attempt}/${r.max}</td><td class="strong num-cell">in ${dur(Math.max(0, r.next_retry_at - now) < 950 ? 0 : r.next_retry_at - now)}</td></tr>`)}</tbody></table></section>`;
        return html`<div class="stack-l">${!d.can_retry && html`<p class="inline-note"><${Icon} name="info" /> Redis is not answering, so nothing can be retried yet. These jobs are not lost.</p>`}${groups.map((g) => html`<section class="card flush" key=${g.kind}><div class="card-head"><div><h2>${plural(g.rows.length, 'job')} stopped by: ${g.cause}</h2><p class="muted">${g.fix}</p></div>${g.rows.length > 1 && html`<${Btn} icon="rotate-ccw" onClick=${() => setAsk(g.rows.slice(0, 10))}>Retry all ${Math.min(10, g.rows.length)}<//>`}</div>
          <table class="table dead"><thead><tr><th scope="col">Pull request</th><th scope="col" class="c-id hide-m">Delivery</th><th scope="col" class="c-num hide-m">Tries</th><th scope="col" class="c-when">First try</th><th scope="col" class="c-when hide-m">Last try</th><th scope="col" class="c-retry"><span class="sr">Actions</span></th></tr></thead><tbody>${g.rows.map((r) => html`<tr key=${r.id} ...${rowProps(detail(r))}><th scope="row"><${PrCell} row=${r} to=${detail(r)} /></th><td class="hide-m"><${Id} value=${r.id} /></td><td class="num-cell hide-m">${r.attempt}/${r.max}</td><td class="muted c-w"><${Rel} at=${r.first_attempt_at} /></td><td class="muted hide-m"><${Rel} at=${r.last_attempt_at} /></td><td class="acts"><${Btn} icon="rotate-ccw" onClick=${() => setAsk([r])}>Retry<//></td></tr>`)}</tbody></table></section>`)}</div>`;
      }}<//>${ask && html`<${RetryDialog} rows=${ask} onClose=${() => setAsk(null)} />`}`;
  }

  // ================================================================ Agents
  const STOPPED = { quota: 'Quota exhausted', agent_auth: 'Needs to sign in', agent_timeout: 'Timed out', agent_missing: 'Not installed', empty_diff: 'Nothing to review' };
  function Agents() {
    const q = useApi('/api/agents');
    const stat = (s) => html`<dd>${s.ok + s.failed ? html`${s.ok} done, ${s.failed} failed, ${dur(s.avg_ms)} on average` : 'Nothing yet'}</dd>`;
    return html`<${Head} title="Agents" /><${Load} q=${q} rows=${8}>${(d) => html`<section class="card" aria-labelledby="sm-h"><div class="card-head"><h2 id="sm-h">Automatic summaries</h2><span class="chip mono">${d.summaries.backend}</span></div><dl class="kv wide"><div><dt>${d.summaries.backend === 'api' ? 'Model' : 'Agent'}</dt><dd class="mono">${d.summaries.name}</dd></div><div><dt>${d.summaries.backend === 'api' ? 'API address' : 'Command'}</dt><dd class="mono">${d.summaries.backend === 'api' ? d.summaries.api_url : d.summaries.command}</dd></div><div><dt>Last 24 hours</dt>${stat(d.summaries.day)}</div><div><dt>Last 7 days</dt>${stat(d.summaries.week)}</div></dl></section>
      <h2 class="section">Agents for <code>/review</code></h2>${d.discord === 'off' && html`<p class="inline-note"><${Icon} name="info" /> Discord is turned off, so nobody can start a review with them.</p>`}
      <section class="card flush"><table class="table agents"><thead><tr><th scope="col">Agent</th><th scope="col">Last review</th><th scope="col">Last 7 days</th><th scope="col" class="hide-m">Findings, 7 days</th></tr></thead><tbody>${!d.review.length && html`<tr><td colspan="4" class="muted">None. Set them with <code>REVIEW_AGENTS</code>.</td></tr>`}${d.review.map((a) => html`<tr key=${a.name}><th scope="row"><strong class="mono">${a.name}</strong><details class="cmd"><summary>Command</summary><code>${a.command}</code></details></th><td>${a.last ? html`<a href=${'#/activity/review/' + a.last.id}><${Badge} tone=${a.last.error ? 'bad' : 'good'} icon=${a.last.error ? 'circle-x' : 'circle-check'}>${a.last.error ? STOPPED[a.last.error.kind] || 'Stopped' : 'Finished'}<//></a><span class="muted small block"><${Rel} at=${a.last.at} /></span>` : html`<span class="muted">Never used</span>`}</td><td>${plural(a.week.count, 'review')}<span class="muted small block">${a.week.avg_ms ? dur(a.week.avg_ms) + ' on average' : ''}</span></td><td class="hide-m"><${Spread} c=${a.counts} /></td></tr>`)}</tbody></table></section>
      <p class="inline-note"><${Icon} name="lock" /> <span>Run agents in isolation, away from the bot’s keys. <${Ext} to=${GH + '#use-a-local-agent-over-acp'}>Read the guide<//></span></p>`}<//>`;
  }
  function Spread({ c }) {
    const total = c.critical + c.major + c.minor; if (!total) return html`<span class="muted">None</span>`;
    return html`<div class="spread"><div aria-hidden="true">${['critical', 'major', 'minor'].map((k) => c[k] > 0 && html`<i class=${'b-' + U.STATUS[k][0]} style=${`flex:${c[k]}`}></i>`)}</div><span class="small">${U.countText(c)}</span></div>`;
  }

  // ================================================================ Settings
  const CHANGE = { fixed: ['Fixed', 'It is part of the bot and can’t be changed here.'], restart: ['Needs a restart', 'Change it in the bot’s environment, then restart the bot.'] };
  function Settings() {
    const q = useApi('/api/settings');
    const text = (d) => d.sections.map((s) => `## ${s.title}\n` + s.rows.map((r) => `${r.env || r.name}: ${r.redacted ? (r.configured ? '[set]' : '[not set]') : r.value}`).join('\n')).join('\n\n');
    return html`<${Head} title="Settings">${q.data && html`<${Btn} icon="copy" onClick=${() => copy(text(q.data), 'Settings copied, without secrets')}>Copy without secrets<//>`}<//><${SettingsTabs} current="settings" /><p class="sub after-tabs">What the bot is running with. You can’t change it here: edit <code>.env</code> and restart the bot. <${Ext} to=${DOC + 'docs/deployment.md'}>How to rotate credentials<//></p>
      <${Load} q=${q} rows=${12}>${(d) => html`<div class="stack-l">${d.sections.map((s) => html`<section class="card flush set" aria-label=${s.title}><h2>${s.title}</h2><dl>${s.rows.map((r) => html`<div><dt>${r.name}${r.env && html`<code>${r.env}</code>`}</dt><dd>${r.redacted ? html`<span class=${r.configured ? 'secret' : 'secret unset'}><${Icon} name=${r.configured ? 'lock' : 'circle-dashed'} />${r.configured ? 'Set, hidden' : 'Not set'}</span>` : r.details ? html`<details><summary>${r.value}</summary><ul class="plain mono">${r.details.map((x) => html`<li>${x}</li>`)}</ul></details>` : html`<span class="mono">${r.value}</span>`}${r.note && html`<span class="muted small block">${r.note}</span>`}</dd><dd class="tag"><span class="chip" title=${CHANGE[r.change][1]}>${CHANGE[r.change][0]}</span></dd></div>`)}</dl></section>`)}</div>`}<//>`;
  }

  // ================================================================ Audit
  const ACTION = { retry: 'Retried a job', login: 'Signed in', login_failed: 'Failed to sign in', logout: 'Signed out' };
  const RESULT = { ok: ['good', 'circle-check', 'Done'], queued: ['good', 'circle-check', 'Queued'], refused: ['bad', 'circle-x', 'Refused'], already_running: ['off', 'info', 'Already running'], failed: ['bad', 'circle-x', 'Failed'] };
  function Audit({ params }) {
    const f = Object.fromEntries(['operator', 'action', 'range'].map((k) => [k, params.get(k) || ''])), count = Object.values(f).filter(Boolean).length;
    const q = useApi('/api/audit?' + new URLSearchParams(Object.entries(f).filter(([, v]) => v)), { keep: true }), set = (k, v) => go('/audit', { ...f, [k]: v }, true);
    return html`<${Head} title="Settings" /><${SettingsTabs} current="audit" /><p class="sub after-tabs">Who did what from this dashboard. Entries can’t be edited and are kept for 180 days.</p>
      <${Filters} count=${count} onClear=${() => go('/audit', {}, true)}><${Select} label="Operator" all="Everyone" value=${f.operator} onChange=${(v) => set('operator', v)} options=${[['local', 'local'], ['operator', 'operator'], ['unknown', 'unknown']]} /><${Select} label="Action" all="All actions" value=${f.action} onChange=${(v) => set('action', v)} options=${Object.entries(ACTION)} /><${Select} label="When" all="Any time" value=${f.range} onChange=${(v) => set('range', v)} options=${[['24h', 'Last 24 hours'], ['7d', 'Last 7 days'], ['30d', 'Last 30 days']]} /><//>
      <section class="card flush"><${Load} q=${q} rows=${5}>${(d) => d.items.length ? html`<table class="table"><thead><tr><th scope="col">Action</th><th scope="col">Operator</th><th scope="col">Delivery</th><th scope="col">Result</th><th scope="col" class="hide-m">From</th><th scope="col" class="c-when">When</th></tr></thead><tbody>${d.items.map((a) => html`<tr><th scope="row">${ACTION[a.action]}</th><td class="mono">${a.operator}</td><td>${a.target ? html`<a class="mono" href=${'#/activity/delivery/' + a.target}>${a.target.slice(0, 8)}</a>` : '–'}</td><td><${Badge} tone=${RESULT[a.result][0]} icon=${RESULT[a.result][1]}>${RESULT[a.result][2]}<//></td><td class="mono muted hide-m">${a.ip}</td><td class="muted c-w"><${Rel} at=${a.at} /></td></tr>`)}</tbody></table>` : d.any ? html`<${Empty} title="Nothing matches these filters"><${Btn} onClick=${() => go('/audit', {}, true)}>Clear filters<//><//>` : html`<${Empty} title="Nothing here yet">Retries and sign-ins will show up here.<//>`}<//></section>`;
  }

  // ================================================================ About
  const VERSION_CHECK_MESSAGES = {
    pending: 'Checking GitHub for updates…',
    unavailable: 'Couldn’t check GitHub for updates.',
    up_to_date: 'You have the latest version.',
  };
  function About() {
    const q = useApi('/api/version');
    return html`<${Head} title="Settings" /><${SettingsTabs} current="about" /><${Load} q=${q} rows=${4}>${(d) => html`<section class="card about"><img src=${window.BRAND.dark} class="only-dark" alt="fxck-bot" /><img src=${window.BRAND.light} class="only-light" alt="fxck-bot" /><dl class="kv"><div><dt>Version</dt><dd>${d.current}</dd></div><div><dt>Build</dt><dd>${d.build}</dd></div><div><dt>License</dt><dd>MIT</dd></div></dl>
      ${d.check_status === 'update_available' ? html`<div class="update"><h2>Version ${d.latest} is out</h2><p class="muted">The bot never updates itself. Read the notes, then run:</p><div class="code"><code>docker compose pull && docker compose up -d</code><button type="button" class="bare" aria-label="Copy command" onClick=${() => copy('docker compose pull && docker compose up -d', 'Command copied')}><${Icon} name="copy" /></button></div><p><${Ext} to=${GH + '/releases'}>Read the release notes<//></p></div>` : html`<p class="muted">${d.check_status === 'disabled' ? html`The bot isn’t checking for updates. Turn it on with <code>DASHBOARD_UPDATE_CHECK</code>.` : VERSION_CHECK_MESSAGES[d.check_status]}</p>`}
      <div class="links"><${Ext} to=${GH}>Source code<//><${Ext} to=${DOC + 'CHANGELOG.md'}>Changelog<//><${Ext} to=${DOC + 'docs/deployment.md'}>Deployment guide<//><${Ext} to=${DOC + 'SECURITY.md'}>Security policy<//><${Ext} to=${DOC + 'SUPPORT.md'}>Get help<//></div>
      <p class="muted small">Typefaces: Figtree, Quicksand and JetBrains Mono, under the SIL Open Font License. Icons: Lucide, under the ISC License.</p></section>`}<//>`;
  }
  const Missing = () => html`<${Empty} title="This page doesn’t exist"><p><a class="btn main" href="#/">Go to the overview</a></p><//>`;

  window.PAGES = { Overview, Activity, Delivery, Review, Prs, Errors, Agents, Settings, Audit, About, Missing };
})();
