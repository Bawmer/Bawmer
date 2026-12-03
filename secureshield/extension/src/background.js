// SecureShield Web Shield — background (service worker in Chrome/Edge,
// event page in Firefox).
//
// * Page verdicts: every top-level navigation is checked (SecureShield app
//   through native messaging when it runs, bundled lists + heuristics when
//   it does not). Blocked or suspicious pages are replaced by warning.html.
// * Request rules (declarativeNetRequest): tracker and ad blocking, HTTPS
//   upgrade with automatic fallback, offline redirects for listed threats.
// * Download protection: downloads from blocked addresses are cancelled.
// * Anti-fingerprinting: a page-world script registered on demand.
// * Password autofill: the popup lists the vault's logins for the current
//   site (titles and user names only); a click releases that one login for
//   the tab's address and fills the form. Nothing is filled automatically.

import { fillForm } from './lib/autofill.js';
import { NativeLink } from './lib/native.js';
import { indexLists, offlineVerdict } from './lib/policy.js';
import {
  httpsUpgradeRule, ID, proceedRule, redirectRule, setExtensionOrigin, threatRules,
} from './lib/rules.js';
import { parseTarget } from './lib/url.js';

const api = globalThis.browser ?? globalThis.chrome;
const dnr = api.declarativeNetRequest;

export const DEFAULT_SETTINGS = {
  enabled: true,
  trackers: true,
  ads: false,
  httpsUpgrade: true,
  antiFingerprint: true,
  downloads: true,
  trusted: [], // hosts the user trusts in this browser
};

const CACHE_MS = 5 * 60 * 1000;
const MAX_BLOCK_RULES = 500;
const FALLBACK_ERRORS = /ERR_(CONNECTION_REFUSED|CONNECTION_RESET|CONNECTION_CLOSED|SSL|CERT|TIMED_OUT|EMPTY_RESPONSE|ADDRESS_UNREACHABLE)|NS_ERROR_(CONNECTION_REFUSED|NET_RESET|NET_TIMEOUT|GENERATE_FAILURE)|SSL_ERROR|SEC_ERROR/;

let settings = { ...DEFAULT_SETTINGS };
let index = indexLists({});
let threatEntries = [];
const cache = new Map();
const tabState = new Map(); // tabId -> {url, verdict}
const recentHttp = new Map(); // host -> time an http:// navigation started
const blockedHosts = []; // session block rules (online), oldest first

const link = new NativeLink(api.runtime, { onState: () => void applyMode() });
// For diagnostics and the end-to-end test.
globalThis.__ssOnline = () => link.online;

// --- Tracker report: blocked requests per day and tracker network ---------
// Static rulesets are grouped by company (build.mjs → rules/owners.json);
// getMatchedRules tells which rules fired. Only counts are kept (31 days in
// the browser) and reported to the app as deltas; no page addresses.
let ruleOwners = null;
const bump = (o, day, owner, n = 1) => {
  o[day] ??= {};
  o[day][owner] = (o[day][owner] ?? 0) + n;
};
const today = (t = Date.now()) => new Date(t).toISOString().slice(0, 10);

export async function collectTrackers() {
  if (!dnr.getMatchedRules) return null;
  ruleOwners ??= await fetch(api.runtime.getURL('rules/owners.json')).then((r) => r.json()).catch(() => ({}));
  const st = await api.storage.local.get(['trackerSince', 'trackerStats', 'trackerPending']);
  const since = st.trackerSince ?? Date.now() - 5 * 60 * 1000;
  const stats = st.trackerStats ?? {};
  const pending = st.trackerPending ?? {};
  const r = await dnr.getMatchedRules({ minTimeStamp: since }).catch(() => null);
  let next = since;
  for (const m of r?.rulesMatchedInfo ?? []) {
    const { rulesetId, ruleId } = m.rule;
    if (rulesetId !== 'trackers' && rulesetId !== 'ads') continue;
    next = Math.max(next, m.timeStamp + 1);
    const owner = ruleOwners[rulesetId]?.[ruleId] ?? 'Other';
    bump(stats, today(m.timeStamp), owner);
    bump(pending, today(m.timeStamp), owner);
  }
  const oldest = today(Date.now() - 31 * 86400000);
  for (const d of Object.keys(stats)) if (d < oldest) delete stats[d];
  const yesterday = today(Date.now() - 86400000);
  for (const [day, counts] of Object.entries(pending)) {
    if (day < yesterday) {
      delete pending[day]; // the app only takes today and yesterday
      continue;
    }
    if (!link.online) continue;
    const res = await link
      .request({ type: 'trackers', day, counts: Object.entries(counts).map(([owner, count]) => ({ owner, count })) })
      .catch(() => null);
    if (res?.ok) delete pending[day];
  }
  await api.storage.local.set({ trackerSince: next, trackerStats: stats, trackerPending: pending });
  return stats;
}
globalThis.__ssCollectTrackers = collectTrackers;

function trackerSummary(stats) {
  const sum = (days) => {
    const by = {};
    for (const d of days) for (const [o, n] of Object.entries(stats[d] ?? {})) by[o] = (by[o] ?? 0) + n;
    return by;
  };
  const t = sum([today()]);
  const month = sum(Object.keys(stats));
  const top = Object.entries(month).sort((a, b) => b[1] - a[1]).slice(0, 5);
  return {
    today: Object.values(t).reduce((a, b) => a + b, 0),
    month: Object.values(month).reduce((a, b) => a + b, 0),
    top,
  };
}

// ---------------------------------------------------------------------------
// Settings and rules
// ---------------------------------------------------------------------------

async function loadSettings() {
  const { settings: s } = await api.storage.local.get('settings');
  settings = { ...DEFAULT_SETTINGS, ...(s ?? {}) };
}

async function saveSettings(patch) {
  settings = { ...settings, ...patch };
  await api.storage.local.set({ settings });
  cache.clear();
  await applyRules();
}

async function applyRules() {
  const enable = [], disable = [];
  (settings.enabled && settings.trackers ? enable : disable).push('trackers');
  (settings.enabled && settings.ads ? enable : disable).push('ads');
  await dnr.updateEnabledRulesets({ enableRulesetIds: enable, disableRulesetIds: disable });
  const { httpsExceptions = [] } = await api.storage.local.get('httpsExceptions');
  await dnr.updateDynamicRules({
    removeRuleIds: [ID.HTTPS_UPGRADE],
    addRules: settings.enabled && settings.httpsUpgrade ? [httpsUpgradeRule(httpsExceptions)] : [],
  });
  await applyAntiFingerprint();
  await applyMode();
}

async function applyAntiFingerprint() {
  const want = settings.enabled && settings.antiFingerprint;
  const existing = await api.scripting.getRegisteredContentScripts({ ids: ['antifp'] });
  if (want && !existing.length) {
    await api.scripting.registerContentScripts([{
      id: 'antifp',
      js: ['content/antifp.js'],
      matches: ['<all_urls>'],
      runAt: 'document_start',
      allFrames: true,
      world: 'MAIN',
      persistAcrossSessions: true,
    }]).catch(() => {});
  } else if (!want && existing.length) {
    await api.scripting.unregisterContentScripts({ ids: ['antifp'] }).catch(() => {});
  }
}

/** Offline: list redirects as session rules. Online: the service decides. */
async function applyMode() {
  const current = await dnr.getSessionRules();
  const threatIds = current
    .filter((r) => r.id >= ID.THREAT_BASE && r.id < ID.PROCEED_BASE)
    .map((r) => r.id);
  const offline = settings.enabled && !link.online;
  await dnr.updateSessionRules({
    removeRuleIds: threatIds,
    addRules: offline ? threatRules(threatEntries) : [],
  });
  updateTitle();
}

function updateTitle() {
  const info = link.info;
  const title = !settings.enabled
    ? api.i18n.getMessage('titleOff')
    : link.online
      ? api.i18n.getMessage('titleOnline', [String(info?.blocked_24h ?? 0)])
      : api.i18n.getMessage('titleOffline');
  api.action.setTitle({ title }).catch(() => {});
}

// ---------------------------------------------------------------------------
// Verdicts
// ---------------------------------------------------------------------------

/** Verdict for a URL: service first, bundled lists when offline. */
export async function check(url) {
  const t = parseTarget(url);
  if (!t || !settings.enabled) return null;
  const key = `${t.scheme}:${t.host}${t.path}`;
  const hit = cache.get(key);
  if (hit && Date.now() - hit.ts < CACHE_MS) return hit.v;
  let v = null;
  if (settings.trusted.some((d) => t.host === d || t.host.endsWith(`.${d}`))) {
    v = { action: 'allow', category: null, source: 'user_allow', reason: 'trusted in this browser', host: t.host };
  } else if (link.online) {
    const r = await link.request({ type: 'check', url }).catch(() => null);
    if (r?.ok && r.verdict) v = { ...r.verdict, via: 'app' };
  }
  v ??= offlineVerdict(index, url, { trusted: settings.trusted });
  if (v && !v.via) v.via = 'offline';
  if (cache.size > 2000) cache.delete(cache.keys().next().value);
  cache.set(key, { v, ts: Date.now() });
  return v;
}

function report(url, action) {
  if (link.online) link.request({ type: 'report', url, action }).catch(() => {});
}

export function warningUrl(v, url) {
  const p = new URLSearchParams({ c: v.category ?? '', a: v.action, r: v.reason ?? '', s: v.via ?? '' });
  return `${api.runtime.getURL('warning.html')}#${p}&u=${encodeURIComponent(url)}`;
}

async function proceeding(tabId, host) {
  const { proceed = {} } = await api.storage.session.get('proceed');
  return (proceed[tabId] ?? []).includes(host);
}

let proceedCounter = 0;
async function allowProceed(tabId, host) {
  const { proceed = {} } = await api.storage.session.get('proceed');
  proceed[tabId] = [...new Set([...(proceed[tabId] ?? []), host])];
  await api.storage.session.set({ proceed });
  const id = ID.PROCEED_BASE + (proceedCounter++ % 900);
  await dnr.updateSessionRules({ removeRuleIds: [id], addRules: [proceedRule(id, tabId, host)] });
}

/** After a service block, block reloads synchronously too. */
let blockCounter = 0;
async function rememberBlock(host, category) {
  if (blockedHosts.includes(host)) return;
  blockedHosts.push(host);
  if (blockedHosts.length > MAX_BLOCK_RULES) blockedHosts.shift();
  const id = ID.BLOCK_BASE + (blockCounter++ % MAX_BLOCK_RULES);
  await dnr
    .updateSessionRules({ removeRuleIds: [id], addRules: [redirectRule(id, [host], category)] })
    .catch(() => {});
}

function setBadge(tabId, v) {
  const [text, color] = !v || v.action === 'allow' ? ['', '#3b82f6']
    : v.action === 'warn' ? ['!', '#f59e0b'] : ['✕', '#ef4444'];
  api.action.setBadgeText({ tabId, text }).catch(() => {});
  api.action.setBadgeBackgroundColor({ tabId, color }).catch(() => {});
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

async function onBeforeNavigate(d) {
  if (d.frameId !== 0 || !/^https?:/i.test(d.url)) return;
  const t = parseTarget(d.url);
  if (!t) return;
  if (d.url.startsWith('http:')) recentHttp.set(t.host, Date.now());
  if (await proceeding(d.tabId, t.host)) return;
  const v = await check(d.url);
  tabState.set(d.tabId, { url: d.url, verdict: v });
  setBadge(d.tabId, v);
  if (v && v.action !== 'allow') {
    report(d.url, v.action);
    if (v.action === 'block' && link.online && v.category) void rememberBlock(t.host, v.category);
    await api.tabs.update(d.tabId, { url: warningUrl(v, d.url) }).catch(() => {});
  }
}

/** HTTPS upgrade failed: remember the host and go back to http://. */
async function onErrorOccurred(d) {
  if (d.frameId !== 0 || !d.url.startsWith('https:') || !FALLBACK_ERRORS.test(d.error ?? '')) return;
  const t = parseTarget(d.url);
  const started = t && recentHttp.get(t.host);
  if (!started || Date.now() - started > 30000) return;
  recentHttp.delete(t.host);
  const { httpsExceptions = [] } = await api.storage.local.get('httpsExceptions');
  if (!httpsExceptions.includes(t.host)) {
    httpsExceptions.push(t.host);
    await api.storage.local.set({ httpsExceptions: httpsExceptions.slice(-500) });
    await applyRules();
  }
  await api.tabs.update(d.tabId, { url: d.url.replace(/^https:/, 'http:') }).catch(() => {});
}

async function onDownload(item) {
  if (!settings.enabled || !settings.downloads) return;
  const url = item.finalUrl || item.url;
  if (!/^https?:/i.test(url)) return;
  const v = await check(url);
  const ref = item.referrer && (await check(item.referrer));
  const bad = [v, ref].find((x) => x && x.action === 'block' && x.category !== 'trackers' && x.category !== 'ads');
  if (!bad) return;
  await api.downloads.cancel(item.id).catch(() => {});
  // A small file may already be complete when the verdict arrives: then the
  // file itself has to go, not just the list entry (audit B-07).
  const [now] = await api.downloads.search({ id: item.id }).catch(() => []);
  if (now?.state === 'complete' && now.exists !== false) await api.downloads.removeFile(item.id).catch(() => {});
  await api.downloads.erase({ id: item.id }).catch(() => {});
  report(url, 'block');
  api.notifications?.create(`dl-${item.id}`, {
    type: 'basic',
    iconUrl: api.runtime.getURL('icons/128.png'),
    title: api.i18n.getMessage('downloadBlockedTitle'),
    message: api.i18n.getMessage('downloadBlocked', [bad.host, bad.reason]),
  });
}

/** The tab the popup acts on: the active one, or an explicit id (tests). */
async function vaultTab(msg) {
  if (Number.isInteger(msg.tabId)) return api.tabs.get(msg.tabId).catch(() => null);
  const [tab] = await api.tabs.query({ active: true, currentWindow: true });
  return tab;
}

async function onMessage(msg, sender) {
  const ownPage = sender.url?.startsWith(api.runtime.getURL(''));
  if (!ownPage) return undefined; // only our popup and warning page talk to us
  switch (msg?.type) {
    case 'popup': {
      const [tab] = await api.tabs.query({ active: true, currentWindow: true });
      const st = tab ? tabState.get(tab.id) : null;
      let verdict = st?.url === tab?.url ? st?.verdict : null;
      if (!verdict && tab?.url && /^https?:/.test(tab.url)) verdict = await check(tab.url);
      await link.refresh().catch(() => {});
      return { settings, online: link.online, info: link.info, verdict, url: tab?.url ?? '' };
    }
    case 'vaultFind': {
      const tab = await vaultTab(msg);
      if (!tab?.url || !/^https?:/.test(tab.url)) return { state: 'nosite', items: [] };
      if (!link.online) await link.connect().catch(() => {});
      if (!link.online) return { state: 'offline', items: [] };
      const st = await link.request({ type: 'vault_status' }).catch(() => null);
      if (!st?.ok) return { state: st?.code ?? 'unavailable', items: [] };
      if (!st.vault.exists) return { state: 'no_vault', items: [] };
      if (!st.vault.unlocked) return { state: 'locked', items: [] };
      const r = await link.request({ type: 'vault_find', url: tab.url }).catch(() => null);
      if (!r?.ok) return { state: r?.code ?? 'unavailable', items: [] };
      return {
        state: 'unlocked',
        items: (r.vault ?? []).map((e) => ({ id: String(e.id), title: String(e.title), username: String(e.username) })),
      };
    }
    case 'vaultFill': {
      const tab = await vaultTab(msg);
      if (!tab?.url || !/^https?:/.test(tab.url) || typeof msg.entry !== 'string') return { ok: false, error: 'nosite' };
      const r = await link.request({ type: 'vault_fill', entry: msg.entry, url: tab.url }).catch(() => null);
      if (!r?.ok) return { ok: false, error: r?.code ?? 'unavailable' };
      const { username = '', password = '', totp = null } = r.vault ?? {};
      const [res] = await api.scripting.executeScript({
        target: { tabId: tab.id, frameIds: [0] },
        func: fillForm,
        args: [username, password, totp, new URL(tab.url).origin],
      });
      const out = res?.result ?? { error: 'nofields' };
      return out.filled ? { ok: true, filled: out.filled } : { ok: false, error: out.error };
    }
    case 'trackers': {
      const stats = (await collectTrackers()) ?? {};
      return trackerSummary(stats);
    }
    case 'vaultShow':
      await link.request({ type: 'vault_show' }).catch(() => null);
      return { ok: true };
    case 'settings':
      await saveSettings(msg.patch ?? {});
      return { settings };
    case 'trust': {
      const host = parseTarget(msg.url ?? '')?.host;
      if (host && !settings.trusted.includes(host)) await saveSettings({ trusted: [...settings.trusted, host] });
      return { settings };
    }
    case 'explain':
      return check(msg.url ?? '');
    case 'proceed': {
      const tabId = sender.tab?.id;
      const host = parseTarget(msg.url ?? '')?.host;
      if (tabId === undefined || !host || !/^https?:/i.test(msg.url)) return { ok: false };
      // Only the top-level warning page, and for dangerous sites only after
      // the "I understand the risk" confirmation (audit B-01).
      if (sender.frameId !== 0 || !sender.url?.startsWith(api.runtime.getURL('warning.html'))) return { ok: false };
      const v = await check(msg.url);
      if (v?.action === 'block' && msg.confirmed !== true) return { ok: false };
      await allowProceed(tabId, host);
      report(msg.url, 'proceed');
      await api.tabs.update(tabId, { url: msg.url });
      return { ok: true };
    }
    case 'leave': {
      const tabId = sender.tab?.id;
      if (tabId !== undefined && sender.frameId === 0) {
        await api.tabs.goBack(tabId).catch(() => api.tabs.update(tabId, { url: 'about:blank' }));
      }
      return { ok: true };
    }
    default:
      return undefined;
  }
}

// ---------------------------------------------------------------------------
// Start-up (runs on every service-worker start)
// ---------------------------------------------------------------------------

async function init() {
  setExtensionOrigin(api.runtime.getURL(''));
  const lists = await fetch(api.runtime.getURL('lists.json')).then((r) => r.json()).catch(() => ({}));
  index = indexLists(lists);
  threatEntries = (lists.domains ?? []).filter((d) => ['malware', 'phishing', 'c2'].includes(d.category));
  await loadSettings();
  await link.connect();
  await applyRules();
}

if (api?.runtime?.id) {
  const ready = init();
  const after = (fn) => (...args) => ready.then(() => fn(...args));
  api.webNavigation.onBeforeNavigate.addListener(after(onBeforeNavigate));
  api.webNavigation.onErrorOccurred.addListener(after(onErrorOccurred));
  api.downloads?.onCreated.addListener(after(onDownload));
  api.tabs.onRemoved.addListener((tabId) => tabState.delete(tabId));
  api.runtime.onMessage.addListener((msg, sender, sendResponse) => {
    ready.then(() => onMessage(msg, sender)).then(sendResponse, () => sendResponse(undefined));
    return true;
  });
  // Reconnect to the app now and then (it may have been started later).
  api.alarms?.create('reconnect', { periodInMinutes: 1 });
  api.alarms?.onAlarm.addListener(() => void ready.then(() => link.refresh()).then(() => collectTrackers()));
}
