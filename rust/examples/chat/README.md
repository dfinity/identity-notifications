# Notification chat

A chat in channels that notifies through Internet Identity, built on this
library. It is deployed at
**<https://oizmi-wyaaa-aaaam-ajo5q-cai.icp.net>**: sign in there to try the
notifications end to end, from the consent screen to the push and to the
click that brings you back.

It is one canister that keeps the chat and serves its own certified
frontend, a member of this repository's Rust workspace that uses the library
by path.

## What it does

- **Sign in** signs in with Internet Identity over ICRC-25 and, as part of the
  same ceremony, asks whether this app may notify the user
  (`requestNotificationConsent`) and what they are called (`requestAttributes`
  for `name`). Allowing registers the browser for Web Push. The first sign-in
  puts the identity in the main channel. **Sign out** leaves every channel,
  which is what stops the notifications.
- **Channels.** There is a main channel, and anyone signed in can create a
  public channel, which anyone can join and leave; the main one can be left
  too. A channel is deleted, with its messages, 24 hours after it is created,
  and a message in the main channel 24 hours after it is sent; an hourly
  timer deletes them. A channel takes any number of members and keeps its
  newest 100 messages, of up to 500 characters each. There are at most 50 channels, with
  unique names of up to 32 characters. A channel that is deleted while it is
  open sends the page to the main channel.
- **Names.** A name Internet Identity hands over at sign-in is claimed for the
  identity; an identity without one (a passkey alone carries none) can claim
  one from the menu under its name, and either can change it later. Names are
  unique among the names claimed, compared without regard to case and to the
  control, bidirectional and zero-width characters that change nothing on
  screen: a second Alice becomes `Alice_1`, a third `Alice_2`. A claim looks
  names up in an index, and a counter per name says which suffix to try
  next, so it costs a few lookups however many Alices there are. Everywhere a name is shown,
  hovering over it shows the principal, and somebody without a name is shown
  as their principal's ends.
- **Send** stores the message and notifies the other members of the channel
  through the library, the 1000 most recently active of them at most, since each notification is a push Internet Identity sends
  out. The notification's title is the
  writer's name and the channel, its body is the message, and its link opens
  the channel. Its metadata carries the writer's principal and name, the
  channel and the message's number, from which the service worker draws the
  writer's avatar as the notification's icon and sends a reply. Every notification about a channel
  carries the same key, so each member has one notification per channel,
  which the newest message replaces, and it is worth delivering for a day.
- **Not notifying someone who is looking.** While the page is visible, has
  focus and had input in the last minute, it calls `looking_at` for the open
  channel every 30 seconds, and at once when it opens a channel or regains
  focus. A member who did so in the last 40 seconds is sent the notification
  of a message there with a `delay` of 30 seconds: their page marks the
  message read meanwhile, which dismisses the notification while it is held,
  so their other devices are only notified of what they did not read in time.
  A newer message replaces a held notification's content without postponing
  it, so a busy channel still notifies them within 30 seconds.
  The report interval trades update calls against how soon the canister knows
  someone is looking, hence the report at once on opening or focus. The
  window is that interval plus the time a call takes to land, with some
  slack; a longer one only holds more notifications after someone leaves. The
  delay is how long someone can look away before their other devices are
  notified, and is longer than the page takes to show a message and mark it
  read. Reading a channel to its end, with the
  page in focus, calls `mark_read` with the newest message read: the canister
  keeps that as the member's read position there and dismisses the
  notification unless a newer message came in. Read positions are message
  numbers, one more for each message in a channel, since several messages
  can share a time. Both record only for members of that channel.
- **Closing what was read.** The canister's dismissal keeps a notification
  from being shown again; it does not close one already on a screen. When the
  page marks a channel read, it closes this device's notifications for that
  channel up to the message read. Another device closes its own at its next
  wake-up.
- **Unread.** Messages from others since the read position are counted beside
  each channel, in the page title and on the installed app's icon
  (`navigator.setAppBadge`), the same on every device of the member. The
  service worker shows every notification the canister sends, and sets a dot
  on the icon for one it shows.
- **Notifications on this device.** The app shows its notifications from its
  own service worker (`frontend/sw.ts`, served as `/sw.js`), with the writer's
  avatar, the app's badge and a reply field: a reply is sent from the service
  worker as the signed-in user to the notification's channel, which it then
  marks read up to the message the notification showed and no further; where
  the reply cannot be sent, the app opens there with it in the composer.
  Clicking a notification shows its channel in an open tab of the app, in
  place and without a reload, so nothing typed there is lost, or opens one
  where none is. After
  sign-in, the notification settings, and a banner until it is dismissed,
  show a setup button: consent, then this device's subscription, then in an
  app installed from Safari that ICP Alerts also notifies, the link that
  keeps them to this app. Once set up, a switch turns them on or off for this
  app on this device. Where the browser has no Web Push, the switch is the
  account's consent instead.
- **Installable.** `frontend/public/manifest.webmanifest` and the icons beside
  it let users install the app, from the canister's own origin. The installed
  app uses the app's colours behind the system bars and on its launch screen
  (`frontend/public/splash/` holds iOS's, one per screen size), and on the
  desktop draws its header in the title bar.
- **Layout.** A wide window shows a rail (notifications, stats, and your
  account at its foot), the channels, the conversation and the people in the
  open channel, side by side; the rail and the people frame the channels
  and the conversation, which share one background. On a phone the conversation fills the
  screen: a horizontal swipe pushes it aside to show the rail and the
  channels underneath, and tapping the channel's title raises the people as
  a sheet. The "+" beside the channels opens a dialog to name a new one, a
  sheet on a phone, and the "⋯" in the channel's header holds Leave. Messages are grouped by sender and day; the list opens at the
  newest, follows new ones while you are at the end and otherwise keeps your
  place behind a "New messages" pill.
- **Notification stats** opens a panel that says what the canister is
  configured to send for and through, warns when this page or the Internet
  Identity it signs in with do not match, and shows the delivery funnel: how
  many notifications were queued, accepted by Internet Identity, shown by a
  browser, and acted on, plus what was dropped, deferred or paused and the backlog
  waiting to be sent, and how many errors the library counted. The
  canister's `notification_stats` returns the library's metrics as they are:
  hourly and per-funnel counts and errors by kind. Funnel names are the only
  text in them, and this app names no funnel. The
  library's recent errors, which hold recipients and what was sent, are not
  exposed.

## Service discoverability

The app follows the [service discoverability
skill](https://skills.internetcomputer.org/skills/service-discoverability/),
so an agent can find and use it:

- `/.well-known/ic-architecture` lists the canisters that make up the app:
  this one. The canister writes the file when it starts, with its own id, so
  no id is committed. Serving this file opts the app into ICP MCP and counts
  as the operator's acceptance of the [ICP MCP App Operator
  Terms](https://internetcomputer.org/icp-mcp/app-operator-terms/): whoever
  deploys it is agreeing on the operator's behalf. Removing the file (and
  deploying) stops new reads and calls.
- The Candid interface is in the canister's public `candid:service` metadata,
  which `build.sh` attaches; do not strip it.
- `get_api_doc` returns [`api_doc.md`](api_doc.md): what the types do not say,
  such as units, which calls need a signed caller, what cannot be undone, and
  how the notifications behave. Keep it true to the code; the terms require
  it to describe every method's effects honestly.
- `/.well-known/ii-derivation-origin` is not served: the app derives
  identities for the origin it is visited on, which is what its absence
  means. Its absence is a certified 404, as for any path the canister does
  not have, so a gateway passes it on as one rather than refusing an
  uncertified answer as a 503.
- The optional query layer (`schema` and `execute`) is not implemented: a
  channel is small enough to read whole.

To check a deployment:

```bash
curl -s https://<origin>/.well-known/ic-architecture | jq '.canisters[].id'
icp canister metadata notification_chat candid:service -e ic
icp canister call notification_chat get_api_doc '()' -e ic
```

## Layout

| Path              | What it is                                                                       |
| ----------------- | -------------------------------------------------------------------------------- |
| `src/lib.rs`      | The canister: its methods, the notification endpoints, and the frontend.         |
| `src/channels.rs` | The channels themselves, as plain state with unit tests.                         |
| `src/names.rs`    | The rule that keeps claimed names unique, with unit tests.                       |
| `api_doc.md`      | What `get_api_doc` returns: the interface's semantics, for an agent.             |
| `chat.did`        | The Candid interface, exported from the code (`BLESS=1 cargo test` rewrites it). |
| `frontend/`       | The page, its script, its service worker (`sw.ts`), a stylesheet.                |
| `vendor/`         | The `@icp-sdk/auth` build the page signs in with, as a tarball; see below.       |
| `build.sh`        | Builds the frontend into `dist/`, then the canister into `chat.wasm`.            |

## Building

Requirements: the Rust toolchain, [`ic-wasm`](https://github.com/dfinity/ic-wasm)
0.8.5, and the Node version in `.node-version`.

```bash
./build.sh
```

The canister embeds `dist/` at compile time, so the frontend has to be built
before any `cargo` command that compiles it, `cargo test -p chat-example`
included. CI does the same.

The page uses an unreleased `@icp-sdk/auth`, vendored as
`vendor/icp-sdk-auth-11.2.1.tgz` and named by `package.json` and
`package-lock.json`. It is built from
[dfinity/icp-js-auth](https://github.com/dfinity/icp-js-auth) at commit
`d0bc33fd8f249954b67b4b6ac1f8f40865d89e27`:

```bash
git checkout d0bc33fd8f249954b67b4b6ac1f8f40865d89e27   # in icp-js-auth
pnpm install
pnpm build
pnpm pack               # writes icp-sdk-auth-11.2.1.tgz
cp icp-sdk-auth-11.2.1.tgz <this directory>/vendor/
npm install             # here: records the tarball's integrity
```

Once that version is published, the dependency names it from npm and the
tarball goes.

Checks, from here:

```bash
npm run check          # tsc
npm run format-check   # prettier
cargo clippy -p chat-example --all-targets -- -D warnings
cargo test -p chat-example
```

## Deploying

The canister is configured through environment variables in `icp.yaml`. Two
are read by the notification library:

- `notification_sender`: the Internet Identity canister it sends through, and
  whose signed caller info it trusts when it serves a notification's content.
  The deployed app uses the staging deployment's, `fgte5-ciaaa-aaaad-aaatq-cai`.
- `notification_origin`: this app's own origin, exactly as the browser reaches
  it. It names the canister, so it is only known once the canister exists.

Two are the app's own, and name the Internet Identity the page and its
service worker sign in with:

- `PUBLIC_II_CANISTER_ID`: its canister, which mints the app's delegations.
- `PUBLIC_II_AUTHORIZE_URL`: where a sign-in is rendered, its frontend's URL
  plus `/authorize`.

The canister hands every `PUBLIC_` variable to the page as an asset canister
does: in the `ic_env` cookie on every page it serves, for every path, with
the network's root key, as part of the certified response. It names itself
there too, as `PUBLIC_CANISTER_ID:notification_chat`, as icp-cli does on a
deploy. The page reads the cookie with `safeGetCanisterEnv` from
`@icp-sdk/core/agent/canister-env` and records what it read for its service
worker, which cannot read cookies; nothing is set at build time. With
either variable unset, or without the cookie (the dev server), the page signs
in at mainnet's (`https://id.ai/authorize`, `rdmx6-jaaaa-aaaaa-aaadq-cai`).
A change to the variables reaches the page with the next upgrade, or within
the hour when the settings change on their own.

The checked-in `icp.yaml` sets `notification_origin` to the deployed app's
origin, which a deployment of your own is not. Empty it before the first
deploy, so that a first deployment to mainnet (`-e ic`) is two deploys:

```bash
# set notification_origin to "" in icp.yaml
icp deploy -e ic        # creates the canister; nothing is sent yet
icp canister status notification_chat -e ic --id-only
# put https://<id>.icp.net into notification_origin in icp.yaml
icp deploy -e ic
```

Until the origin is set, the stats panel says "No origin set, so nothing is
sent", and every send is counted and dropped. The canister serves `/.well-known/ii-notification-senders` naming
itself, which is how Internet Identity learns it may send for that origin.

### Pointing at another Internet Identity

The canister sends through the Internet Identity in `notification_sender`,
and the page signs in at the one `PUBLIC_II_CANISTER_ID` and
`PUBLIC_II_AUTHORIZE_URL` name. Both name the staging deployment at
`https://beta.id.ai`, as the deployed app does. They have to name the same
deployment, or consent given at one is unknown to the other; the stats panel
says so when they differ. To use another one, put its backend canister into
`notification_sender` and `PUBLIC_II_CANISTER_ID`, and its frontend's URL plus
`/authorize` into `PUBLIC_II_AUTHORIZE_URL`. Nothing is rebuilt: the page
reads them at runtime.

The instance must have notifications enabled, or sign-in works but every
consent request is refused.

## Local development

`icp network start` and `icp deploy` work as for any canister, and the page is
served at `http://<canister-id>.localhost:8000`. Nothing can be sent without an
Internet Identity to send through: one deployed on the same network, with
notifications enabled and an `http://` origin and a local push relay allowed.

`npm run dev` serves the frontend on <http://localhost:8082> and forwards `/api`
to the replica (`REPLICA_URL`, default `http://127.0.0.1:8000`); tell it which
canister with `?canisterId=<id>`. Without the canister's cookie, the page
fetches the replica's root key. That origin is not the canister's, so
Internet Identity treats it as a different app: use it for working on the page,
and the canister's own origin for notifications.
