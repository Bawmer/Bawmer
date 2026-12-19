# SecureShield Privacy Policy

**Effective date:** 17 December 2026 · **Applies to:** SecureShield for Windows, Linux and
Android, the browser extensions, the SecureShield VPN and the SecureShield account service.

> **Before publishing:** replace every `[…]` placeholder below with your own details. This text
> describes what the software actually does. It is not legal advice; have it reviewed for the
> countries you sell in.

## 1. Who is responsible

**[Company legal name]**, [street address, postcode, city, country]
("SecureShield", "we", "us"). Privacy contact: **[privacy@your-domain]**.
EU representative / data protection officer, if required: [name and contact].

## 2. Short version

* Scanning happens **on your device**. We do not upload your files, browsing history, DNS
  queries, messages, contacts or passwords.
* Your **account password never leaves your device**. Only a key derived from it is sent.
* Anti-theft locations, synced settings and vault data are **end-to-end encrypted**. We cannot
  read them.
* The **VPN keeps no logs** of traffic, websites, DNS queries, source IP addresses or connection
  times.
* Usage statistics are **off unless you switch them on**.
* We do **not sell** personal data and show **no ads**.

## 3. Data that stays on your device

The following is processed only on your device and never sent to us: scan results, detections
and quarantine; real-time protection, ransomware shield and firewall events; web shield and
e-mail shield decisions; the list of installed apps and their permissions (Android); Wi-Fi
security checks; SMS and chat link checks; call screening decisions (your contacts are read only
to never block someone you know); privacy dashboard data; cleaner and performance data; Secure
Browser and Bank Mode profiles; your password vault (unless you choose to sync it, see 4.6).
Local logs are kept for up to one year and removed when you uninstall the app.

## 4. Data we process on our servers

### 4.1 Account (optional)
You can use SecureShield without an account (Free tier). If you create one, we store your
**e-mail address**, a **hash of your password-derived key** (never the password), your two-factor
secret if you turn 2FA on, your language and the account creation date.
*Purpose:* sign-in, licence, devices. *Legal basis:* contract (Art. 6(1)(b) GDPR).
*Kept:* until you delete the account.

### 4.2 Devices and sessions
Device name, platform (Windows/Linux/Android) and the **day** it was last used (a date, not a
time). Session tokens are stored only as a hash. *Kept:* devices until removed or 180 days unused;
sessions 30 days (web-console sessions 1 hour).

### 4.3 Licence and payments
Plan (Free, Trial, Monthly, Yearly or Lifetime), status and paid-until date. Payments are handled
by **Paddle** (merchant of record) or **Stripe**. They collect your payment details and billing
address under their own privacy policies; we receive only a customer/subscription reference and
the payment status, never card numbers. *Legal basis:* contract; tax and accounting law for
invoices (kept by the payment provider). *Kept:* for the life of the account.

### 4.4 Cloud reputation (can be switched off)
For files the on-device engine rates clean or unknown, the app may send the file's **SHA-256
hash** (no name, path or content) to check it against our reputation list. We do not store your IP
address with the lookup. *Legal basis:* legitimate interest in detecting new malware (Art. 6(1)(f)).
Switch: Account page → "Cloud reputation lookups".

### 4.5 Breach monitor
To check whether an e-mail address appears in a known data breach, the app sends only the first
20 bits of a salted hash of the address (k-anonymity). The server answers with all matches for that
range and your device compares them locally; we never learn which address you checked.

### 4.6 Sync (optional)
Settings, exclusions, monitored e-mail addresses and, if you choose, your vault are encrypted on
your device with a key derived from your password (AES-256-GCM) before upload. We store only the
ciphertext and cannot decrypt it. *Kept:* until replaced or the account is deleted.

### 4.7 Anti-theft (Android, optional)
If you send a command from the web console (locate, lock, siren, wipe), the command is signed with a
key only your password can produce, and your phone checks it. A **location reply is encrypted on
the phone** with your sync key; the server stores only ciphertext. *Kept:* results 24 hours,
commands 7 days. The app needs background location only to answer a locate command you send.

### 4.8 VPN
To connect you we use your device's VPN key and your licence. **We do not log** the websites you
visit, your traffic, DNS queries, your source IP address, or when you connect or disconnect. Gateway
servers hold connection state in memory only while you are connected. Free plans may count data
volume per month to apply the free limit; that count is kept for at most two months.
**China mode** sends the same encrypted VPN traffic inside a TLS connection on port 443 and does
not collect anything further.
VPN gateways are run in the countries listed in the app by us or by hosting providers acting on our
instructions.

### 4.9 Usage statistics (off by default)
If you switch them on, the app sends a small set of anonymous events (for example "scan finished",
app version, platform) with a random install ID that changes every month. No IP address, file names,
URLs or account data are stored. *Legal basis:* consent (Art. 6(1)(a)), which you can withdraw at any
time in Settings. *Kept:* 90 days.

### 4.10 Updates
The apps download signed signature and web-filter updates once an hour from GitHub
(`raw.githubusercontent.com`, operated by GitHub, Inc.). Only your IP address and standard request data reach
GitHub; no account data, file or scan result is sent. GitHub may log these requests under its own
privacy statement. If you set your own update server, the apps download from it instead.

### 4.11 File samples
A file is uploaded for analysis **only** if you explicitly choose to submit that file.

### 4.12 Support
If you e-mail us, we use your message and address to answer you and delete them after 2 years.

## 5. Android permissions

| Permission | Used for |
|---|---|
| Query all packages | scanning installed apps for malware and risky permissions (on device) |
| Storage (optional, Android 8–10 only) | phone cleaning: finding leftover installers, unfinished downloads, temp files and thumbnail caches. Only file names, sizes and dates are read, on the device; nothing is uploaded |
| VPN service | the local web shield (DNS filter) and the SecureShield VPN |
| Notification access | checking links in SMS/chat notifications for phishing (on device) |
| Call screening, Contacts | blocking spam calls; contacts are never blocked and never uploaded |
| Location (incl. background), Nearby Wi-Fi | Wi-Fi security check; answering an anti-theft locate command |
| Device admin | remote lock and wipe that you trigger yourself |
| Notifications, foreground service, start at boot | protection alerts and keeping protection running |

## 6. Who receives data

* **Hosting providers** that run our servers and VPN gateways, as processors under contract.
* **GitHub** hosts the virus-definition updates (sees the IP address of each download, see 4.10).
* **Paddle / Stripe** for payments (independent controllers for payment data).
* Authorities only where we are legally required, and only data we actually hold (see above).

We do not sell or rent personal data and do not share it for advertising.

## 7. International transfers

Our account servers are located in **[country/region, e.g. the European Union]**. VPN traffic leaves
through the gateway location you choose. Where data is transferred outside the EEA/UK we use the
European Commission's Standard Contractual Clauses or an adequacy decision.

## 8. Security

TLS for all connections; Argon2id-derived keys; end-to-end encryption for sync and anti-theft data;
hashed session tokens; Ed25519-signed licences and updates; regular security audits.

## 9. Your rights

You can access, correct, export or delete your data, object to processing based on legitimate
interest, and withdraw consent at any time. You may complain to your data protection authority.

* **Delete your account:** in the Android app (Account → Delete account), on the desktop
  (`ssctl account delete --yes`), or on the web at **https://[your-domain]/console** (sign in →
  Delete account). Deletion is immediate. A renewing subscription must be cancelled first. Invoices
  remain with Paddle/Stripe as required by tax law; audit entries are kept for one year without your
  user ID.
* For any other request, write to **[privacy@your-domain]**. We answer within 30 days.

## 10. Children

SecureShield is not directed at children under 16, and we do not knowingly collect their data
without parental consent.

## 11. Changes

We will announce material changes in the app and update the effective date above.
