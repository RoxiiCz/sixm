# sixm-list: the server browser

Live at **https://sixm-servers.vercel.app** (Vercel project `sixm-servers`, Upstash Redis for the
listings). `sixm-server --list` and the game use it by default. Redeploy with `vercel deploy
--prod` from this folder. `.env.local` here holds the project's tokens: never commit or show it.

A website where sixm servers list themselves and players find and join them, plus the API both
use. The [server browser](https://sixm-servers.vercel.app/) stays at the site root.
The [landing page](https://sixm-servers.vercel.app/welcome.html) shows a live directory preview and covers installing SixM,
finding servers, hosting and Fluxer.

Plain files, no dependencies: `public/index.html` (the browser), `public/welcome.html`
(the landing page), `routes/heartbeat.js` and
`routes/servers.js` (Vercel functions, Web `Request`/`Response`), `lib/` (checks and storage).

## How it works

- A server started with `sixm-server --list <site> --name "..."` sends a heartbeat every 30 s:
  its name, description, tags, players, max players, port, protocol and certificate fingerprint,
  signed (Ed25519) with the server's own key (`sixm-server.key`). Only that key can change its
  listing. While Redis sync is paused, copies can display rows for 6 minutes from the original
  heartbeat instead of 3. On Vercel production, the first list GET per minute in this state
  tries the deployment's own public list (VERCEL_PROJECT_PRODUCTION_URL, 400 ms, 1 MiB).
  This is best effort: it may reach the same copy. Preview, local and unconfigured hosts
  do not fetch. Display hints confer no ownership and are discarded on successful sync.
  Normally a server is dropped 3 minutes after its last heartbeat, or at once when it stops
  (`gone`). A server sends up to 256 names. When the roster is shortened, `player_count`
  gives the total, bounded by the names shown and `max_players`. Without that field,
  clients count the names as before.
- A server is listed at the address its heartbeats come from, unless it gives
  `--public host[:port]` (a tunnel's address, such as playit.gg's).
- `GET /api/servers` returns the list (cached 5 s at the edge). The page reads it every 15 s.
- **Join** opens `sixm://join/<host:port>?fp=<fingerprint>`. With `sixm-server links install`
  done once (Windows, this user only), that runs `sixm-server open <link>`, which checks the link
  strictly and sends `mod sixm join <host:port> <fingerprint>` to the running game. **Copy** puts
  that command on the clipboard instead.
- The game checks the server's certificate against the listed fingerprint on every connection to
  it, so a listing can't send players to a server that stands in for another. A server keeps its
  certificate (`sixm-server.cert`) so the fingerprint stays the same across restarts.
- Limits: one heartbeat per server every 10 s (`HEARTBEAT_MIN_INTERVAL_SECS`), heartbeats timed
  within 5 minutes of the list's clock, a replayed heartbeat is refused; 32 KiB heartbeat body cap
  (`MAX_BODY_BYTES`), per-IP token-bucket rate limits (`HEARTBEAT_RATE_PER_MIN`, `HEARTBEAT_BURST`,
  `LIST_RATE_PER_MIN`, `LIST_BURST`), at most 20 active servers per IP (`MAX_SERVERS_PER_IP`) and
  2,000 globally (`MAX_SERVERS`); client IP is taken from Vercel's headers or the rightmost
  untrusted `X-Forwarded-For` hop (`TRUSTED_PROXY`); names up to 48 characters, descriptions up to
  300, 8 tags, 256 player names. All text a server sends is shown as text, never as markup.

## Fluxer sign-in

`POST /api/fluxer` finishes a game's Fluxer sign-in (`lib/fluxer.js`). The game signs in in the
player's browser (OAuth2 with PKCE, Fluxer sends the code back to `http://127.0.0.1:5368x/fluxer`
on the player's PC) and posts `{ code, verifier, redirect_uri, key, signature }`, signed with its
sixm key. The list swaps the code for a token with the application's secret, reads the account,
revokes the token at once, and answers `{ pass: { data, signature } }`: the account and the
game's key, signed with the list's pass key. Game servers check passes against that key's public
half (`larp_net::fluxer::ISSUER`) and need no secret. At most 6 sign-ins a minute per IP.
`GET /api/fluxer` says whether it is set up, and the pass key's public half.

Both secrets are only in the Vercel project's environment variables, never in a file here:

- `SIXM_FLUXER_CLIENT_SECRET`: the Fluxer application's secret (application
  1581318667008737280).
- `SIXM_FLUXER_PASS_KEY`: the pass key (Ed25519, PKCS#8 DER, base64). Its public half must be
  `ISSUER` in `crates/larp-net/src/fluxer.rs`; a new key means a new sixm release, and passes
  signed with the old one stop working.

The Fluxer application has the redirect URIs `http://127.0.0.1:53682/fluxer`,
`http://127.0.0.1:53683/fluxer` and `http://127.0.0.1:53684/fluxer` registered.

## Run it locally

```
node dev.js            # http://127.0.0.1:3000, listings in memory
npm test               # the API's tests
```

In the game: `mod sixm site http://127.0.0.1:3000`, `mod sixm servers`, `mod sixm join 1`.


The listings are answered from the function's memory (`api/[name].js` serves both `/api/servers` and
`/api/heartbeat`, so that they share it). Rate limits are per instance. Active listing and per-address
caps are enforced locally and again at the shared copy. Run the same limits on every instance.
A request triggers a copy at most once a minute, except that a goodbye copies immediately.
Each copy uses one EVAL with HGETALL and batched changes (internal commands also count).
Goodbyes stay for ten minutes. The hash holds at most MAX_SERVERS plus the larger of 2000 or
MAX_SERVERS records, including goodbyes; at capacity, new keys wait for expiry.

This is best effort while the database refuses requests: each instance uses its own memory and
waits 15 minutes before trying again. Different instances may show different lists. An instance
stopping before a copy can lose a heartbeat; the next normally comes in 30 seconds.

## Deploy to Vercel

1. Create a Vercel project from this folder (`apps/sixm-list` as the root directory), or run
   `vercel deploy` here. There is no build step: `public/` is served and `api/` becomes functions.
2. Add a database: in the project's **Storage** tab, add **Upstash for Redis** (free plan) and
   connect it to the project. It sets `KV_REST_API_URL` and `KV_REST_API_TOKEN` (or the
   `UPSTASH_REDIS_REST_*` pair); either works. Without it the list lives in memory, which Vercel
   doesn't share between requests, so listings come and go.
3. Redeploy, then check `https://<project>.vercel.app/api/servers` says `"store":"upstash"`.
4. Hosts list there with `sixm-server --list https://<project>.vercel.app ...`; players set
   `mod sixm site https://<project>.vercel.app` once.

## Hosting a public server (the way the first one runs)

1. Install the playit.gg agent (`winget install DevelopedMethods.playit`), claim it with
   `playit setup`, and make a free **UDP** tunnel ("Other software") to local port 30120.
2. `sixm-server --list --public <tunnel address:port> --name "..." --description "..." --tags a,b`.
   Players see the tunnel's address, not the host's.

## Not here yet

- Getting through home routers without port forwarding (UDP hole punching and a relay): that
  needs a machine that speaks UDP, not Vercel. Until then a host forwards UDP to their server's
  port, or uses a UDP tunnel such as playit.gg with `--public`.
- Ping in the browser (browsers can't send UDP); the game could measure it.
