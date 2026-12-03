// Fills a login form. Runs in the page (chrome.scripting.executeScript
// serialises the function, so it must be self-contained). Only fills when
// the page is still on the origin the credentials were released for (the
// tab may have navigated since), only into visible fields of the top frame,
// and never submits.

/**
 * @param {string} username
 * @param {string} password
 * @param {string|null} totp
 * @param {string} origin expected `location.origin`
 * @returns {{filled: string[]}|{error: string}}
 */
export function fillForm(username, password, totp, origin) {
  if (window.top !== window) return { error: 'frame' };
  if (location.origin !== origin) return { error: 'origin' };
  const visible = (el) => {
    if (el.disabled || el.readOnly) return false;
    const r = el.getBoundingClientRect();
    const s = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none';
  };
  const set = (el, value) => {
    const proto = Object.getPrototypeOf(el);
    const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
    el.focus();
    if (setter) setter.call(el, value);
    else el.value = value;
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };
  const filled = [];
  const inputs = [...document.querySelectorAll('input')].filter(visible);
  const pw = inputs.find((i) => i.type === 'password' && i.autocomplete !== 'new-password')
    ?? inputs.find((i) => i.type === 'password');
  const userLike = (i) =>
    ['text', 'email', 'tel', ''].includes(i.type) &&
    (/user|login|mail|account|name|id/i.test(`${i.name} ${i.id} ${i.autocomplete} ${i.placeholder}`) || i.type === 'email');
  let user = null;
  if (pw) {
    // The nearest user-name-like field before the password field (same form if any).
    const scope = pw.form ? [...pw.form.querySelectorAll('input')].filter(visible) : inputs;
    const before = scope.slice(0, scope.indexOf(pw)).reverse();
    user = before.find(userLike) ?? before.find((i) => ['text', 'email'].includes(i.type)) ?? null;
  } else {
    // Two-step logins: user name page first.
    user = inputs.find((i) => i.autocomplete === 'username') ?? inputs.find(userLike) ?? null;
  }
  if (user && username) {
    set(user, username);
    filled.push('username');
  }
  if (pw && password) {
    set(pw, password);
    filled.push('password');
  }
  const otp = inputs.find((i) => i.autocomplete === 'one-time-code');
  if (otp && totp && !pw) {
    set(otp, totp);
    filled.push('totp');
  }
  return filled.length ? { filled } : { error: 'nofields' };
}
