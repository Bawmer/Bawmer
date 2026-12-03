// declarativeNetRequest rules. Static rulesets are generated at build time
// from the lists (build.mjs); dynamic and session rules are made at run time.

export const SUBRESOURCES = [
  'sub_frame', 'stylesheet', 'script', 'image', 'font', 'object', 'xmlhttprequest',
  'ping', 'media', 'websocket', 'other',
];

/** Rule ids: static rulesets use their own id space per ruleset. */
export const ID = {
  HTTPS_UPGRADE: 1,
  // session rules
  BLOCK_BASE: 1000, // redirects for hosts the service blocked (online mode)
  THREAT_BASE: 2000, // list redirects while offline (moz-extension origins are per install)
  PROCEED_BASE: 4000, // per-tab "proceed once" exceptions
};

const DNR_MAX_DOMAINS = 1000; // keep each rule small

function chunks(list, n) {
  const out = [];
  for (let i = 0; i < list.length; i += n) out.push(list.slice(i, i + n));
  return out;
}

/** Block rules for tracker or ad domains (third-party subresources only). */
export function blockRules(domains) {
  return ownedBlockRules(domains, []).rules;
}

/**
 * Block rules grouped by the company behind the domains, so a matched rule
 * id tells which tracker network was blocked (privacy report).
 * @param {string[]} domains
 * @param {{owner: string, domains: string[]}[]} owners
 * @returns {{rules: object[], owners: Record<string, string>}} rule id → owner
 */
export function ownedBlockRules(domains, owners) {
  const ownerOf = new Map();
  for (const o of owners) for (const d of o.domains) ownerOf.set(d, o.owner);
  const groups = new Map();
  for (const d of [...new Set(domains)].sort()) {
    const o = ownerOf.get(d) ?? 'Other';
    if (!groups.has(o)) groups.set(o, []);
    groups.get(o).push(d);
  }
  const rules = [];
  const map = {};
  for (const [owner, list] of [...groups].sort(([a], [b]) => a.localeCompare(b))) {
    for (const requestDomains of chunks(list, DNR_MAX_DOMAINS)) {
      const id = rules.length + 1;
      rules.push({
        id,
        priority: 1,
        action: { type: 'block' },
        condition: { requestDomains, resourceTypes: SUBRESOURCES, domainType: 'thirdParty' },
      });
      map[id] = owner;
    }
  }
  return { rules, owners: map };
}

/** Redirect pages on threat domains to the warning page (offline mode). */
export function threatRules(entries, warningPath = '/warning.html', firstId = ID.THREAT_BASE) {
  const byCat = new Map();
  for (const { domain, category } of entries) {
    if (!byCat.has(category)) byCat.set(category, []);
    byCat.get(category).push(domain);
  }
  const rules = [];
  for (const [category, domains] of [...byCat].sort()) {
    for (const requestDomains of chunks([...new Set(domains)].sort(), DNR_MAX_DOMAINS)) {
      rules.push(redirectRule(firstId + rules.length, requestDomains, category, warningPath));
    }
  }
  return rules;
}

/** One redirect rule; the original URL goes into the fragment. */
export function redirectRule(id, requestDomains, category, warningPath = '/warning.html', priority = 2) {
  return {
    id,
    priority,
    action: {
      type: 'redirect',
      redirect: { regexSubstitution: `${chromeUrl(warningPath)}#c=${category}&u=\\0` },
    },
    condition: { regexFilter: '^https?://.*', requestDomains, resourceTypes: ['main_frame', 'sub_frame'] },
  };
}

// The extension origin, set at start-up.
let base = 'EXTENSION_ORIGIN';
export function setExtensionOrigin(origin) {
  base = origin.replace(/\/$/, '');
}
function chromeUrl(path) {
  return `${base}${path}`;
}

/**
 * Upgrade top-level http:// navigations to https:// except for hosts that
 * failed over https (`exceptions`), IP addresses and single-label names.
 */
export function httpsUpgradeRule(exceptions = []) {
  const rule = {
    id: ID.HTTPS_UPGRADE,
    priority: 1,
    action: { type: 'upgradeScheme' },
    condition: {
      regexFilter: '^http://([a-z0-9-]+\\.)+[a-z][a-z0-9-]*(:[0-9]+)?(/.*)?$',
      resourceTypes: ['main_frame'],
    },
  };
  if (exceptions.length) rule.condition.excludedRequestDomains = exceptions.slice(0, 500);
  return rule;
}

/** Let one tab load one host despite a block (user chose "proceed"). */
export function proceedRule(id, tabId, host) {
  return {
    id,
    priority: 10,
    action: { type: 'allow' },
    condition: { requestDomains: [host], tabIds: [tabId], resourceTypes: ['main_frame', 'sub_frame'] },
  };
}
