# VPN locations and China mode

SecureShield knows **49 VPN locations** in 5 regions (`crates/ss-vpn/src/locations.rs`).
The catalogue is metadata only: a location appears in the apps once a gateway for it
is **published in the signed VPN directory** (below). Without published gateways the
apps show the three demo gateways.

## Catalogue

| Id | Country | City | Region | Plan | China mode |
|---|---|---|---|---|---|
| `de-fra` | Germany | Frankfurt | Europe | Free |  |
| `nl-ams` | Netherlands | Amsterdam | Europe | Premium |  |
| `gb-lon` | United Kingdom | London | Europe | Premium |  |
| `fr-par` | France | Paris | Europe | Premium |  |
| `ch-zrh` | Switzerland | Zurich | Europe | Premium |  |
| `se-sto` | Sweden | Stockholm | Europe | Premium |  |
| `es-mad` | Spain | Madrid | Europe | Premium |  |
| `it-mil` | Italy | Milan | Europe | Premium |  |
| `pl-waw` | Poland | Warsaw | Europe | Premium |  |
| `at-vie` | Austria | Vienna | Europe | Premium |  |
| `ie-dub` | Ireland | Dublin | Europe | Premium |  |
| `no-osl` | Norway | Oslo | Europe | Premium |  |
| `fi-hel` | Finland | Helsinki | Europe | Premium |  |
| `ro-buh` | Romania | Bucharest | Europe | Premium |  |
| `us-nyc` | United States | New York | North America | Premium |  |
| `us-lax` | United States | Los Angeles | North America | Premium | route #6 |
| `us-sjc` | United States | San Jose | North America | Premium | route #7 |
| `us-mia` | United States | Miami | North America | Premium |  |
| `us-chi` | United States | Chicago | North America | Premium |  |
| `ca-tor` | Canada | Toronto | North America | Premium |  |
| `ca-van` | Canada | Vancouver | North America | Premium | route #8 |
| `mx-mex` | Mexico | Mexico City | North America | Premium |  |
| `br-sao` | Brazil | São Paulo | South America | Premium |  |
| `ar-bue` | Argentina | Buenos Aires | South America | Premium |  |
| `cl-scl` | Chile | Santiago | South America | Premium |  |
| `hk-hkg` | Hong Kong | Hong Kong | Asia-Pacific | Premium | route #1 |
| `tw-tpe` | Taiwan | Taipei | Asia-Pacific | Premium | route #2 |
| `jp-tyo` | Japan | Tokyo | Asia-Pacific | Premium | route #3 |
| `kr-sel` | South Korea | Seoul | Asia-Pacific | Premium | route #4 |
| `sg-sin` | Singapore | Singapore | Asia-Pacific | Premium | route #5 |
| `jp-osa` | Japan | Osaka | Asia-Pacific | Premium | route #9 |
| `mo-mfm` | Macau | Macau | Asia-Pacific | Premium | route #10 |
| `au-syd` | Australia | Sydney | Asia-Pacific | Premium |  |
| `nz-akl` | New Zealand | Auckland | Asia-Pacific | Premium |  |
| `in-bom` | India | Mumbai | Asia-Pacific | Premium |  |
| `th-bkk` | Thailand | Bangkok | Asia-Pacific | Premium |  |
| `my-kul` | Malaysia | Kuala Lumpur | Asia-Pacific | Premium |  |
| `vn-sgn` | Vietnam | Ho Chi Minh City | Asia-Pacific | Premium |  |
| `ph-mnl` | Philippines | Manila | Asia-Pacific | Premium |  |
| `id-jkt` | Indonesia | Jakarta | Asia-Pacific | Premium |  |
| `ae-dxb` | United Arab Emirates | Dubai | Middle East & Africa | Premium |  |
| `il-tlv` | Israel | Tel Aviv | Middle East & Africa | Premium |  |
| `tr-ist` | Turkey | Istanbul | Middle East & Africa | Premium |  |
| `za-jnb` | South Africa | Johannesburg | Middle East & Africa | Premium |  |
| `eg-cai` | Egypt | Cairo | Middle East & Africa | Premium |  |
| `ng-los` | Nigeria | Lagos | Middle East & Africa | Premium |  |
| `cn-sha` | China | Shanghai | Asia-Pacific | Premium | mainland exit (licence needed) |
| `cn-bjs` | China | Beijing | Asia-Pacific | Premium | mainland exit (licence needed) |
| `cn-szx` | China | Shenzhen | Asia-Pacific | Premium | mainland exit (licence needed) |

`ssctl vpn locations` prints the same list.

## Running a gateway

One server per location (any Linux VPS with a public IPv4 address):

```sh
ss-gateway --genkey          # once: prints "secret …" and "public …"
echo "<secret value>" > gw.key && chmod 600 gw.key   # keep it secret
ss-gateway --key-file gw.key --id hk-hkg-1 --subnet 100.101.0.0/16 --port 51820 \
  --bind 0.0.0.0 --nat eth0 --upstream-dns 1.1.1.1:53 \
  --stealth-port 443 --tls-cert /etc/letsencrypt/live/hk1.vpn.example.com/fullchain.pem \
                     --tls-key  /etc/letsencrypt/live/hk1.vpn.example.com/privkey.pem
```

* UDP `51820` is the normal WireGuard endpoint.
* TCP `443` is the **stealth relay** used by China mode. With a real certificate for
  the host name the relay looks like an ordinary HTTPS site; anything that does not
  present a valid SecureShield token gets an nginx-style `404` page.
  Without `--tls-cert` a self-signed certificate is generated and its SHA-256 is printed
  (`stealth relay on … pin …`); put that value in `stealth.pin`.
* Open both ports in the provider firewall. `--nat` needs `NET_ADMIN` and IP forwarding
  (`sysctl net.ipv4.ip_forward=1`).

## Publishing the directory

The account server signs and serves the gateway list at `GET /v1/vpn/directory`.
Signed-in clients fetch it with every licence check (at most every 6 h) and accept it
only with a valid signature from the pinned licence key, so a hijacked server or
network cannot inject gateways.

1. Write the list as a JSON array (example: `backend/vpn/directory.example.json`):

   ```json
   {
     "id": "hk-hkg-1", "name": "Hong Kong", "country": "HK", "city": "Hong Kong",
     "location": "hk-hkg",
     "endpoint": "hk1.vpn.example.com:51820",
     "public_key": "<the public value from --genkey>",
     "subnet": "100.101.0.0/16",
     "premium": true,
     "stealth": { "endpoint": "hk1.vpn.example.com:443", "sni": "hk1.vpn.example.com", "pin": "<optional sha256 hex>" }
   }
   ```

   `location` must be a catalogue id; `stealth` is required for a gateway to be used by
   China mode. Give every gateway its own `/16` subnet.
2. Set `SS_VPN_DIRECTORY_FILE=/path/to/directory.json` in `backend/.env` (the compose
   file mounts it and sets `SS_API_VPN_DIRECTORY`) and restart `api`. The file's
   modification time is the version: clients ignore a list older than the one they have.
3. A single machine can also be added by hand: `ssctl vpn gateway add … --location hk-hkg
   --stealth-endpoint hk1.vpn.example.com:443`.

## China mode

For users **inside mainland China**, where WireGuard over UDP is blocked.

| | |
|---|---|
| Switch | desktop VPN page, Android VPN screen, `ssctl vpn china on` |
| Transport | WireGuard packets inside TLS 1.3 to TCP 443, behind an HTTP upgrade; padded short packets; optional certificate pin |
| Routes | stealth gateways only, in China-route order: Hong Kong → Taiwan → Tokyo → Seoul → Singapore → Los Angeles → San Jose → Vancouver → Osaka → Macau |
| Fail-over | if a gateway cannot be reached or the connection drops, the next one is tried automatically |
| Full tunnel | split tunnelling is off and the kill switch is forced on while China mode is on |
| Mainland exits | never used by China mode |

Limits: TCP-over-TCP is slower than UDP on lossy links, and a determined censor can
still detect or throttle the relay (see risk register R-84/R-85). China mode is a
best-effort tool, not a guarantee.

## Mainland-China exit locations (`cn-sha`, `cn-bjs`, `cn-szx`)

These give users **abroad** a Chinese IP address. Running a VPN or cross-border
network service in mainland China legally requires an MIIT value-added telecom
licence (or a licensed local partner that operates the servers) and ICP filing for
the host. **Do not publish these gateways until such a partner is in place**; the
catalogue entries exist so they can be switched on by adding them to the directory.
Check the current law with a lawyer before offering them.
