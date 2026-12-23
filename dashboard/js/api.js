/* How the page talks to the bot: requests, the session and the live connection. */
(function () {
  const PATIENCE = 30000;
  const session = { needed: false, open: true };
  const changed = () => dispatchEvent(new Event('fxck:session'));

  const unreachable = { code: 'unreachable', message: 'The bot is not answering. It may be restarting.', correlation_id: 'none' };
  async function request(method, url, body) {
    try {
      const r = await fetch(url, {
        method, signal: AbortSignal.timeout(PATIENCE),
        ...(body ? { headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) } : {}),
      });
      const data = await r.json();
      if (r.status === 401 && data.error.code === 'no_session' && session.open) { session.open = false; live.stop(); changed(); }
      if (r.ok && url === '/api/login') { session.open = true; live.connect(); }
      if (r.ok && url === '/api/logout') { session.open = false; live.stop(); }
      return r.ok ? { status: r.status, ok: true, data } : { status: r.status, ok: false, error: data.error };
    } catch {
      return { status: 0, ok: false, error: unreachable };
    }
  }
  async function start() {
    const r = await request('GET', '/api/session');
    if (r.ok) { session.needed = r.data.login; session.open = r.data.open; }
    if (session.open) live.connect();
  }

  /* The bot says that something changed, and the page asks for what it shows.
   * When the connection drops it comes back after 1, 2, 5 and then 10 seconds. */
  const live = {
    state: 'live', version: 0, at: Date.now(), retryAt: 0, tries: 0, subs: new Set(), source: null, timer: 0,
    subscribe(fn) { this.subs.add(fn); return () => this.subs.delete(fn); },
    emit() { for (const fn of this.subs) fn(); },
    push() { this.state = 'live'; this.tries = 0; this.version++; this.at = Date.now(); this.emit(); },
    stop() { clearTimeout(this.timer); if (this.source) this.source.close(); this.source = null; },
    connect() {
      this.stop();
      if (!session.open || this.state === 'paused' || document.hidden) return;
      this.source = new EventSource('/api/stream');
      this.source.addEventListener('change', () => this.push());
      this.source.onerror = () => {
        this.stop(); this.tries++;
        const delay = [1, 2, 5, 10][Math.min(this.tries - 1, 3)] * 1000;
        this.state = this.tries > 3 ? 'offline' : 'reconnecting'; this.retryAt = Date.now() + delay; this.emit();
        this.timer = setTimeout(async () => { const r = await request('GET', '/api/version'); if (r.status !== 401) this.connect(); }, delay);
      };
    },
    toggle() { if (this.state === 'paused') { this.state = 'reconnecting'; this.retryAt = Date.now(); this.connect(); } else { this.stop(); this.state = 'paused'; } this.emit(); },
  };
  // A tab nobody sees keeps no connection open.
  document.addEventListener('visibilitychange', () => { if (document.hidden) live.stop(); else live.connect(); });

  function parsePr(q) {
    const m = q.trim().match(/^(?:https?:\/\/[^/]+\/)?([\w.-]+\/[\w.-]+)(?:#|\/pull\/)(\d+)/);
    return m ? { repo: m[1].toLowerCase(), n: +m[2] } : null;
  }
  window.API = { request, live, session, start, needsLogin: () => session.needed && !session.open, parsePr };
})();
