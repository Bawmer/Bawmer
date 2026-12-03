/** Attachments to remove: the engine found a threat, or a disguised type. */
export function dangerousParts(mail, attachments) {
  const bad = new Set(mail.attachments.filter((a) => a.threat || a.risky).map((a) => a.name));
  return attachments.filter((a) => bad.has(a.name)).map((a) => a.partName);
}
