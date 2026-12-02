// The whole frontend: a sign-in button that also asks Internet Identity
// whether this app may notify and what the user is called, the channels and
// the open one read every few seconds and drawn as a chat, a box to type in, a
// menu to claim a name in, the people in the channel beside it, and a panel
// with the notification library's delivery stats.

import {
  AuthClient,
  NotificationsUnsupportedError,
  type PushNotificationData,
  type SameDeviceLinkStatus,
} from "@icp-sdk/auth/client";
import {
  AgentError,
  HttpFetchErrorCode,
  type Identity,
} from "@icp-sdk/core/agent";
import { IDL } from "@icp-sdk/core/candid";
import { Principal } from "@icp-sdk/core/principal";
import {
  actorFor as actorOf,
  authClientOptions,
  channelAt,
  channelPath,
  type ChannelId,
  type ChannelSummary,
  ChannelSummaryType,
  type ChannelView,
  ChannelViewType,
  type ChatService,
  type Counts,
  type Member,
  type Message,
  type NotificationConfig,
  type NotificationStats,
  DRAFT_PARAM,
  type OpenChannelRequest,
  configFromCookie,
  CONFIG_CACHE,
  CONFIG_KEY,
  MAINNET_II_CANISTER_ID,
  MAIN,
} from "./canister";
import {
  hueOf,
  initialsOf as initialsOfName,
  SCHEME_CACHE,
  SCHEME_KEY,
  short,
} from "./avatar";

/** What the canister configures the page with, in the cookie it serves it with. */
const appConfig = configFromCookie();

const actorFor = (identity?: Identity): Promise<ChatService> =>
  actorOf(appConfig, identity);

// ===== The name Internet Identity may hand over =====

type Icrc3Value =
  | { Nat: bigint }
  | { Int: bigint }
  | { Blob: Uint8Array }
  | { Text: string }
  | { Array: Icrc3Value[] }
  | { Map: [string, Icrc3Value][] };

/** What the signed attributes are encoded as. */
const Icrc3ValueIdl = IDL.Rec();
Icrc3ValueIdl.fill(
  IDL.Variant({
    Nat: IDL.Nat,
    Int: IDL.Int,
    Blob: IDL.Vec(IDL.Nat8),
    Text: IDL.Text,
    Array: IDL.Vec(Icrc3ValueIdl),
    Map: IDL.Vec(IDL.Tuple(IDL.Text, Icrc3ValueIdl)),
  }),
);

/**
 * The name in a signed attribute bundle, or none. The bundle is a map: the
 * name sits under `name`, or under a scoped key such as
 * `openid:<issuer>:name`, beside `implicit:*` entries about the bundle itself.
 * Its signature is not checked: a name is what somebody wants to be called,
 * and the app treats one Internet Identity handed over no differently from
 * one typed in.
 */
const nameAmong = (data: Uint8Array): string | undefined => {
  const [bundle] = IDL.decode([Icrc3ValueIdl], data) as unknown as [Icrc3Value];
  if (!("Map" in bundle)) return undefined;
  for (const [key, value] of bundle.Map) {
    const isName =
      key === "name" || (key.endsWith(":name") && !key.startsWith("implicit:"));
    if (isName && "Text" in value && value.Text.trim() !== "") {
      return value.Text.trim();
    }
  }
  return undefined;
};

// ===== The page =====

const element = <T extends HTMLElement>(id: string): T => {
  const found = document.getElementById(id);
  if (found === null) throw new Error(`no #${id}`);
  return found as T;
};

const appEl = element<HTMLDivElement>("app");
const chatEl = element<HTMLElement>("chat");
const authBtn = element<HTMLButtonElement>("auth");
const accountBtn = element<HTMLButtonElement>("account");
const meAvatarEl = element<HTMLSpanElement>("me-avatar");
const meEl = element<HTMLSpanElement>("me");
const menuEl = element<HTMLDivElement>("account-menu");
const menuAvatarEl = element<HTMLSpanElement>("menu-avatar");
const menuNameEl = element<HTMLParagraphElement>("menu-name");
const menuPrincipalEl = element<HTMLParagraphElement>("menu-principal");
const claimEl = element<HTMLFormElement>("claim");
const nameEl = element<HTMLInputElement>("name");
const claimBtn = element<HTMLButtonElement>("claim-btn");
const peopleSummaryEl = element<HTMLSpanElement>("people-summary");
const peopleOpenBtn = element<HTMLButtonElement>("people-open");
const scrollerEl = element<HTMLDivElement>("scroller");
const messagesEl = element<HTMLDivElement>("messages");
const jumpBtn = element<HTMLButtonElement>("jump");
const noticeEl = element<HTMLDivElement>("notice");
const statusEl = element<HTMLParagraphElement>("status");
const statusDismissBtn = element<HTMLButtonElement>("status-dismiss");
const composeEl = element<HTMLFormElement>("compose");
const textEl = element<HTMLTextAreaElement>("text");
const counterEl = element<HTMLSpanElement>("counter");
const sendBtn = element<HTMLButtonElement>("send");
const peopleEl = element<HTMLElement>("people");
const peopleCountEl = element<HTMLSpanElement>("people-count");
const peopleCloseBtn = element<HTMLButtonElement>("people-close");
const scrimEl = element<HTMLDivElement>("scrim");
const membersEl = element<HTMLUListElement>("members");
const statsEl = element<HTMLDivElement>("stats");
const announcerEl = element<HTMLParagraphElement>("announcer");
const offerEl = element<HTMLDivElement>("offer");
const offerTextEl = element<HTMLParagraphElement>("offer-text");
const offerBtn = element<HTMLButtonElement>("offer-btn");
const offerDismissBtn = element<HTMLButtonElement>("offer-dismiss");
const notifyEl = element<HTMLElement>("notify");
const notifyHintEl = element<HTMLParagraphElement>("notify-hint");
const notifyToggle = element<HTMLButtonElement>("notify-toggle");
const notifySetupBtn = element<HTMLButtonElement>("notify-setup");
const installBtn = element<HTMLButtonElement>("install");
const installHelpEl = element<HTMLDivElement>("install-help");
const installStepsEl = element<HTMLOListElement>("install-steps");
const roomNameEl = element<HTMLSpanElement>("room-name");
const channelsEl = element<HTMLElement>("channels");
const channelsOpenBtn = element<HTMLButtonElement>("channels-open");
const channelsDot = element<HTMLSpanElement>("channels-dot");
const channelListEl = element<HTMLElement>("channel-list");
const createOpenBtn = element<HTMLButtonElement>("create-open");
const createEl = element<HTMLFormElement>("create");
const channelNameEl = element<HTMLInputElement>("channel-name");
const createBtn = element<HTMLButtonElement>("create-btn");
const createDialog = element<HTMLDialogElement>("create-dialog");
const createErrorEl = element<HTMLParagraphElement>("create-error");
const createCancelBtn = element<HTMLButtonElement>("create-cancel");
const nameCountEl = element<HTMLSpanElement>("name-count");
const joinChannelTitleEl = element<HTMLParagraphElement>("join-channel-title");
const joinBtn = element<HTMLButtonElement>("join-btn");
const leaveBtn = element<HTMLButtonElement>("leave");
const channelMenuBtn = element<HTMLButtonElement>("channel-menu-btn");
const channelMenu = element<HTMLDivElement>("channel-menu");

/** The size of the sign-in popup: Internet Identity's own screens fit it. */
const SIGN_IN_POPUP = { width: 600, height: 820 };

/**
 * In an installed app, opens Internet Identity as a popup centred on its
 * window, instead of a tab that the app's window would hide. Browsers that
 * only open tabs, as on phones, ignore it.
 */
const centredPopupFeatures = (): string => {
  const { width, height } = SIGN_IN_POPUP;
  const left = Math.round(window.screenX + (window.outerWidth - width) / 2);
  const top = Math.round(window.screenY + (window.outerHeight - height) / 2);
  return `popup,width=${width},height=${height},left=${left},top=${top}`;
};

const inBrowserTab = () => window.matchMedia("(display-mode: browser)").matches;

const clientOptions = () =>
  inBrowserTab()
    ? authClientOptions(appConfig)
    : {
        ...authClientOptions(appConfig),
        windowOpenerFeatures: centredPopupFeatures(),
      };

let client = new AuthClient(clientOptions());

/**
 * Before a click that opens Internet Identity in an installed app: a client
 * built now centres the popup on where the window is now. Clients share the
 * sign-in, so swapping one loses nothing.
 */
const recentre = () => {
  if (inBrowserTab()) return;
  client.dispose();
  client = new AuthClient(clientOptions());
  client.subscribe(render);
};

/** How often the channels are read: nothing tells the page somebody else wrote. */
const POLL_MS = 3_000;
/**
 * How often a focused page tells the canister the member is looking at the
 * open channel, which then holds their notifications there for a while. Under
 * the canister's 40 seconds; opening a channel and regaining focus report at
 * once.
 */
const LOOKING_MS = 30_000;
/** How recent the last input must be for the member to count as present. */
const PRESENT_MS = 60_000;
/** The longest message the canister keeps, in characters. */
const MAX_TEXT = 500;
/** The most channels there can be; creating another waits for one to go. */
const MAX_CHANNELS = 50;
/** From this length on, the composer counts characters. */
const COUNT_FROM = 400;
/** Messages from one sender this close together share a group. */
const GROUP_GAP_NS = 5n * 60n * 1_000_000_000n;
/** How near the end of the list still counts as reading the newest. */
const NEAR_END_PX = 96;

/**
 * Where the channels and the people stop being panels the chat makes way for
 * and sit on either side of it.
 */
const wide = window.matchMedia("(min-width: 60rem)");
const finePointer = window.matchMedia("(pointer: fine)");
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

/** Whether this identity is in the open channel, as the last read of it said. */
let joined = false;
let busy = false;
/** What the sign-in button says while `busy`. */
let busyLabel = "…";
/** A claim in flight. */
let claiming = false;
/** A channel creation, join or leave in flight. */
let changing = false;
/** Who is called what, by principal, as the last read of a channel said. */
let names = new Map<string, string>();
/** The channel the page shows, from its path. */
let current: ChannelId = channelAt(location.pathname);
/** Every channel as last read: none until the first read answers. */
let channelList: ChannelSummary[] | undefined;
/** The channels read so far, by id, so switching back draws at once. */
const views = new Map<ChannelId, ChannelView>();
/** The open channel as last read: none until a read of it answers. */
let view: ChannelView | undefined;
/** The channel as it was last drawn, so an unchanged one is left alone. */
let shownView = "";
/** The channel list as it was last drawn. */
let shownList = "";
/** Whether the messages have been drawn, rather than the skeleton. */
let loaded = false;
/** The messages on screen, by key, so the ones that arrive since stand out. */
let shownKeys = new Set<string>();
/** Whether the list is scrolled to its end, where new messages keep it. */
let pinned = true;

/**
 * A message this page sent, shown until its channel has it. One is sent at a
 * time; one that failed stays, to be sent again or deleted.
 */
interface Outgoing {
  id: number;
  channel: ChannelId;
  text: string;

  state: "sending" | "sent" | "failed";
  /** When it was written, by this computer's clock. */
  at: bigint;
  /** The newest message in the channel when it went out: its copy is not older. */
  after: bigint | undefined;
}

let outgoing: Outgoing[] = [];
let outgoingIds = 0;

const sending = (): boolean =>
  outgoing.some((item) => item.state === "sending");

const me = (): Principal | undefined => client.getPrincipal();

const nameOf = (principal: Principal): string =>
  names.get(principal.toText()) ?? short(principal);

const dateOf = (nanos: bigint): Date => new Date(Number(nanos / 1_000_000n));

const timeOf = (nanos: bigint): string => dateOf(nanos).toLocaleTimeString();

/** A time of day as messages show it: hours and minutes. */
const clockOf = (nanos: bigint): string =>
  dateOf(nanos).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

const dayKey = (date: Date): string =>
  `${date.getFullYear()}-${date.getMonth()}-${date.getDate()}`;

/** "Today", "Yesterday", a weekday within the week, or else the date. */
const dayLabel = (date: Date): string => {
  const today = new Date();
  const midnight = (day: Date) =>
    new Date(day.getFullYear(), day.getMonth(), day.getDate()).getTime();
  const daysAgo = Math.round((midnight(today) - midnight(date)) / 86_400_000);
  if (daysAgo === 0) return "Today";
  if (daysAgo === 1) return "Yesterday";
  if (daysAgo > 1 && daysAgo < 7) {
    return date.toLocaleDateString([], { weekday: "long" });
  }
  return date.toLocaleDateString([], {
    weekday: "short",
    day: "numeric",
    month: "long",
    year: date.getFullYear() === today.getFullYear() ? undefined : "numeric",
  });
};

const joinedLabel = (nanos: bigint): string => {
  const day = dayLabel(dateOf(nanos));
  if (day === "Today") return `Joined at ${clockOf(nanos)}`;
  return `Joined ${day === "Yesterday" ? "yesterday" : day}`;
};

const timeElement = (nanos: bigint): HTMLTimeElement => {
  const date = dateOf(nanos);
  const time = document.createElement("time");
  time.dateTime = date.toISOString();
  time.title = date.toLocaleString([], {
    dateStyle: "full",
    timeStyle: "medium",
  });
  time.textContent = clockOf(nanos);
  return time;
};

/** Said instead of a failed call's error while the device has no network. */
const OFFLINE = "You're offline.";

const describe = (error: unknown): string => {
  const unreachable =
    error instanceof AgentError && error.code instanceof HttpFetchErrorCode;
  if (unreachable || !navigator.onLine) return OFFLINE;
  const message = error instanceof Error ? error.message : String(error);
  // A refusal is a trap whose message is meant to be read, inside the
  // agent's account of the call.
  const refusal = /ic0\.trap` with message: '([^']+)'/.exec(message)?.[1];
  return refusal === undefined
    ? message
    : `${refusal.charAt(0).toUpperCase()}${refusal.slice(1)}.`;
};

/** Read out by screen readers, which do not watch the list itself. */
const announce = (text: string) => {
  announcerEl.textContent = text;
};

const showStatus = (text: string) => {
  if (text !== "" && text !== statusEl.textContent) announce(text);
  statusEl.textContent = text;
  noticeEl.hidden = text === "";
};

// ===== Avatars and icons =====

/** A hue from the principal, so somebody keeps their colour everywhere. */
const initialsOf = (principal: Principal): string =>
  initialsOfName(principal, names.get(principal.toText()));

const paintAvatar = (avatar: HTMLElement, principal: Principal) => {
  avatar.style.setProperty("--hue", String(hueOf(principal)));
  avatar.textContent = initialsOf(principal);
};

/** An avatar; a small one, as in the header's stack, has room for one letter. */
const avatarOf = (principal: Principal, small = false): HTMLSpanElement => {
  const avatar = document.createElement("span");
  avatar.className = "avatar";
  avatar.setAttribute("aria-hidden", "true");
  paintAvatar(avatar, principal);
  if (small) avatar.textContent = Array.from(avatar.textContent ?? "")[0] ?? "";
  return avatar;
};

const ICONS = {
  copy: '<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/>',
  check: '<path d="M5 12.5l4.5 4.5L19 7.5"/>',
  alert: '<circle cx="12" cy="12" r="9"/><path d="M12 7.5v5.5M12 16.5v.01"/>',
  chat: '<path d="M5 4h14a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-7l-5 4v-4H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z"/>',
  chevron: '<path d="m9 6 6 6-6 6"/>',
} as const;

const icon = (name: keyof typeof ICONS): SVGSVGElement => {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", "icon");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  svg.innerHTML = ICONS[name];
  return svg;
};

const copyButton = (text: string, label: string): HTMLButtonElement => {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "icon-btn";
  button.title = label;
  button.setAttribute("aria-label", label);
  button.append(icon("copy"));
  button.addEventListener("click", () => {
    Promise.resolve()
      .then(() => navigator.clipboard.writeText(text))
      .then(
        () => {
          button.replaceChildren(icon("check"));
          button.setAttribute("aria-label", "Copied");
          announce("Copied");
          window.setTimeout(() => {
            button.replaceChildren(icon("copy"));
            button.setAttribute("aria-label", label);
          }, 1500);
        },
        () => showStatus("The browser did not allow copying."),
      );
  });
  return button;
};

/** A centred note in the message list: empty, or unreachable. */
const stateBox = (
  symbol: keyof typeof ICONS,
  title: string,
  text: string,
): HTMLElement => {
  const box = document.createElement("div");
  box.className = "state";
  const badge = document.createElement("div");
  badge.className = "state-icon";
  badge.append(icon(symbol));
  const heading = document.createElement("h2");
  heading.textContent = title;
  const body = document.createElement("p");
  body.textContent = text;
  box.append(badge, heading, body);
  return box;
};

// ===== Taps =====

/** Further than this, in pixels, a finger is no longer tapping. */
const TAP_SLOP = 10;
/** Longer than this, in milliseconds, a press is no longer a tap. */
const TAP_MS = 600;
/** When a touch tap last acted, to ignore the click that may follow it. */
let touchTapAt = -Infinity;

/**
 * Calls `act` when `element` is tapped: on its click from a mouse or the
 * keyboard, and on the lift of a finger that went down on it and barely
 * moved. Chrome gives the first tap after a swipe its pointer events but no
 * click (that tap only stops the swipe's fling), so a touch does not wait
 * for one; the click that does follow a touch tap is cancelled, and ignored.
 */
const onTap = (element: HTMLElement, act: () => void) => {
  let down: { pointer: number; x: number; y: number; at: number } | undefined;
  element.addEventListener("pointerdown", (event) => {
    down =
      event.pointerType === "mouse"
        ? undefined
        : {
            pointer: event.pointerId,
            x: event.clientX,
            y: event.clientY,
            at: event.timeStamp,
          };
  });
  element.addEventListener("pointercancel", () => {
    down = undefined;
  });
  element.addEventListener("pointerup", (event) => {
    const start = down;
    down = undefined;
    if (
      start === undefined ||
      event.pointerId !== start.pointer ||
      Math.hypot(event.clientX - start.x, event.clientY - start.y) > TAP_SLOP ||
      event.timeStamp - start.at > TAP_MS
    ) {
      return;
    }
    touchTapAt = event.timeStamp;
    act();
  });
  element.addEventListener("click", (event) => {
    event.preventDefault();
    if (event.timeStamp - touchTapAt < TAP_MS) return;
    act();
  });
};

// ===== The header, the account menu and the composer =====

const menuOpen = (): boolean => {
  try {
    return menuEl.matches(":popover-open");
  } catch {
    return false;
  }
};

const closeMenu = () => {
  if (menuOpen()) menuEl.hidePopover();
};

/** Appends the elements not already in `parent`; moving a focused one would lose its focus. */
const moveInto = (parent: HTMLElement, ...children: HTMLElement[]) => {
  for (const child of children) {
    if (child.parentElement !== parent) parent.append(child);
  }
};

/** An installed window's overlaid title bar, which the DOM types do not describe. */
interface WindowControlsOverlay extends EventTarget {
  readonly visible: boolean;
  getTitlebarAreaRect(): DOMRect;
}

const controlsOverlay = (
  navigator as Navigator & { windowControlsOverlay?: WindowControlsOverlay }
).windowControlsOverlay;

/** Whether the window controls sit at the left, as on macOS, where the rail leaves room for them. */
const markControls = () => {
  document.documentElement.classList.toggle(
    "controls-left",
    controlsOverlay?.visible === true &&
      controlsOverlay.getTitlebarAreaRect().x > 0,
  );
};
markControls();
controlsOverlay?.addEventListener("geometrychange", markControls);

const accountControls = element<HTMLDivElement>("account-controls");
const joinEl = element<HTMLDivElement>("join");
const railActions = element<HTMLDivElement>("rail-actions");
const railNotifyBtn = element<HTMLButtonElement>("rail-notify");
const railStatsBtn = element<HTMLButtonElement>("rail-stats");
const notifyMenu = element<HTMLDivElement>("notify-menu");
const statsMenu = element<HTMLDivElement>("stats-menu");

/**
 * Your avatar sits at the foot of the rail at every width; on a phone the
 * rail is revealed with the channels. Install sits with it in a wide window,
 * and in the chat's header on a phone, where it stays in view. Sign out is in
 * the account menu. Signed out, Sign in sits in the invitation that takes
 * the composer's place.
 */
const placeAccount = () => {
  const signedIn = client.isAuthenticated();
  chatEl.classList.toggle("signed-out", !signedIn);
  if (!wide.matches) moveInto(accountControls, installBtn);
  else if (installBtn.parentElement !== railActions)
    railActions.prepend(installBtn);
  moveInto(railActions, accountBtn);
  moveInto(signedIn ? menuEl : joinEl, authBtn);
};

const render = () => {
  const signedIn = client.isAuthenticated();
  placeAccount();
  const principal = me();
  authBtn.textContent = busy ? busyLabel : signedIn ? "Sign out" : "Sign in";
  authBtn.disabled = busy;
  authBtn.classList.toggle("primary", !signedIn);
  accountBtn.hidden = !signedIn || principal === undefined;
  if (principal !== undefined) {
    const name = nameOf(principal);
    meEl.textContent = name;
    accountBtn.title = principal.toText();
    accountBtn.setAttribute("aria-label", `Your name: ${name}`);
    paintAvatar(meAvatarEl, principal);
    paintAvatar(menuAvatarEl, principal);
    menuNameEl.textContent = name;
    menuPrincipalEl.textContent = principal.toText();
  }
  if (!signedIn) closeMenu();
  claimEl.hidden = !signedIn;
  nameEl.placeholder =
    principal !== undefined && names.has(principal.toText())
      ? "Change your name"
      : "Claim a name";
  claimBtn.textContent = claiming ? "Claiming…" : "Claim";
  claimBtn.disabled = busy || claiming || nameEl.value.trim() === "";
  const channel = channelName();
  textEl.disabled = !(signedIn && joined);
  textEl.placeholder = signedIn
    ? view === undefined
      ? "Loading…"
      : joined
        ? `Message #${channel}`
        : "Join to write here"
    : "Sign in to chat";
  chatEl.classList.toggle(
    "not-member",
    signedIn && view !== undefined && !joined,
  );
  joinChannelTitleEl.textContent = `Join #${channel}`;
  joinBtn.disabled = busy || changing;
  joinBtn.textContent = changing ? "Joining…" : "Join channel";
  // Leaving is all the menu holds, so it shows only for a member.
  channelMenuBtn.hidden = !signedIn || !joined;
  if (channelMenuBtn.hidden) hideChannelMenu();
  leaveBtn.disabled = busy || changing;
  leaveBtn.textContent = `Leave #${channel}`;
  createOpenBtn.hidden = !signedIn;
  if (!signedIn && createDialog.open) createDialog.close();
  renderCreate();
  sendBtn.disabled = textEl.disabled || sending() || textEl.value.trim() === "";
  sendBtn.setAttribute("aria-label", sending() ? "Sending…" : "Send");
  const length = textEl.value.length;
  counterEl.hidden = length < COUNT_FROM;
  counterEl.textContent = `${length}/${MAX_TEXT}`;
  counterEl.classList.toggle("full", length >= MAX_TEXT);
  renderNotifications();
};

/** The composer grows with its text, up to five lines, then scrolls. */
const fitText = () => {
  // Measuring collapses the box for a moment, which lets the list grow and
  // pulls a list scrolled to its end off it; a reader at the end stays there.
  textEl.style.height = "auto";
  textEl.style.height = `${textEl.scrollHeight}px`;
  if (pinned) scrollerEl.scrollTop = scrollerEl.scrollHeight;
};

// ===== People =====

const peopleLabel = (count: number): string =>
  count === 0
    ? "Nobody here yet"
    : count === 1
      ? "1 person"
      : `${count} people`;

const memberRow = (
  member: Member,
  own: boolean,
  open: boolean,
): HTMLLIElement => {
  const who = member.who.toText();
  const item = document.createElement("li");
  const details = document.createElement("details");
  details.className = "member";
  details.dataset.who = who;
  details.open = open;
  const summary = document.createElement("summary");
  summary.title = who;
  const text = document.createElement("span");
  text.className = "member-text";
  const name = document.createElement("span");
  name.className = "member-name";
  name.textContent = nameOf(member.who);
  const joinedAt = document.createElement("span");
  joinedAt.className = "member-sub";
  joinedAt.textContent = joinedLabel(member.joined_at);
  text.append(name, joinedAt);
  summary.append(avatarOf(member.who), text);
  if (own) {
    const you = document.createElement("span");
    you.className = "you";
    you.textContent = "You";
    summary.append(you);
  }
  const detail = document.createElement("div");
  detail.className = "member-detail";
  const principal = document.createElement("code");
  principal.textContent = who;
  detail.append(principal, copyButton(who, "Copy principal"));
  details.append(summary, detail);
  item.append(details);
  return item;
};

/** How long until a channel is deleted, as its header says it. */
const remainingLabel = (expiresAt: bigint): string => {
  const minutes = Math.max(
    0,
    Math.ceil((Number(expiresAt / 1_000_000n) - Date.now()) / 60_000),
  );
  return minutes < 60
    ? `deleted in ${minutes} min`
    : `deleted in ${Math.round(minutes / 60)} h`;
};

const drawMembers = (shown: ChannelView) => {
  const mine = me()?.toText();
  // You first, then everybody else in the order they joined.
  const members = [...shown.members].sort(
    (a, b) => Number(b.who.toText() === mine) - Number(a.who.toText() === mine),
  );
  const open = new Set(
    Array.from(
      membersEl.querySelectorAll<HTMLDetailsElement>("details[open]"),
      (details) => details.dataset.who,
    ),
  );
  if (members.length === 0) {
    const item = document.createElement("li");
    item.className = "members-empty";
    item.textContent = "Nobody has joined yet.";
    membersEl.replaceChildren(item);
  } else {
    membersEl.replaceChildren(
      ...members.map((member) =>
        memberRow(
          member,
          member.who.toText() === mine,
          open.has(member.who.toText()),
        ),
      ),
    );
  }
  membersEl.removeAttribute("aria-busy");
  peopleCountEl.textContent = String(members.length);

  const label = peopleLabel(members.length);
  const expiresAt = shown.expires_at[0];
  const summary = (): HTMLElement[] => {
    const text = document.createElement("span");
    text.className = "summary-text";
    text.textContent = `${label} · ${
      expiresAt === undefined ? "messages kept 24 h" : remainingLabel(expiresAt)
    }`;
    if (members.length === 0) return [text];
    const avatars = document.createElement("span");
    avatars.className = "avatars";
    avatars.append(
      ...members.slice(0, 3).map((member) => avatarOf(member.who, true)),
    );
    return [avatars, text];
  };
  peopleSummaryEl.replaceChildren(...summary());
  peopleOpenBtn.replaceChildren(...summary(), icon("chevron"));
  peopleOpenBtn.setAttribute(
    "aria-label",
    `${label} in #${shown.name}: show who`,
  );
};

// ===== Channels =====

/**
 * How far this page has marked each channel read. A list of channels read
 * before a mark landed still counts what it marked, and would until the next
 * read; the canister keeps the same positions, so these only ever catch it up.
 */
const readMarks = new Map<ChannelId, bigint>();

/**
 * A channel's unread count as the list shows it: none where this page has
 * read up to its newest message, else what the canister counted.
 */
const unreadOf = (channel: ChannelSummary): bigint =>
  (readMarks.get(channel.id) ?? 0n) >= channel.newest_seq ? 0n : channel.unread;

/**
 * Records a mark the canister took: in the list of channels and the channel
 * as this page keeps them, and in what it caches for the next visit, so a
 * reload does not count again what was read.
 */
const recordRead = (id: ChannelId, upTo: bigint) => {
  if (upTo <= (readMarks.get(id) ?? 0n)) return;
  readMarks.set(id, upTo);
  const seen = views.get(id);
  if (seen !== undefined && upTo > seen.read_up_to) {
    views.set(id, { ...seen, read_up_to: upTo });
    if (view?.id === id) view = views.get(id);
  }
  channelList = channelList?.map((channel) =>
    channel.id === id ? { ...channel, unread: unreadOf(channel) } : channel,
  );
  cache();
  void closeShown(id, upTo);
};

/**
 * Closes this device's notifications for a channel up to a message just
 * marked read. The canister's dismissal keeps them from being shown again;
 * one already shown stays until something closes it, and on another device
 * that is its next wake-up.
 */
const closeShown = async (id: ChannelId, upTo: bigint) => {
  if (!canUseOwnServiceWorker) return;
  try {
    const registration = await navigator.serviceWorker.getRegistration();
    for (const shown of (await registration?.getNotifications()) ?? []) {
      const metadata = (shown.data as PushNotificationData | null)?.metadata;
      if (
        metadata?.channel === String(id) &&
        typeof metadata.seq === "string" &&
        BigInt(metadata.seq) <= upTo
      ) {
        shown.close();
      }
    }
  } catch {
    // left to the next read, or to the person
  }
};

/** The open channel's name, from whichever read of it came last. */
const channelName = (): string =>
  view?.id === current
    ? view.name
    : (channelList?.find((channel) => channel.id === current)?.name ??
      (current === MAIN ? "main" : "…"));

const unreadBadge = (count: bigint): HTMLSpanElement => {
  const badge = document.createElement("span");
  badge.className = "unread";
  badge.textContent = count > 99n ? "99+" : String(count);
  return badge;
};

const channelRow = (channel: ChannelSummary): HTMLAnchorElement => {
  const row = document.createElement("a");
  row.className = "channel-row";
  row.href = channelPath(channel.id);
  row.dataset.id = String(channel.id);
  if (channel.id === current) row.setAttribute("aria-current", "page");
  // The open channel counts from what this page has marked read, which is
  // ahead of the canister's last answer.
  const unread =
    channel.id === current && view?.id === current
      ? BigInt(openUnread())
      : unreadOf(channel);
  if (unread > 0n) row.classList.add("has-unread");
  const hash = document.createElement("span");
  hash.className = "hash";
  hash.setAttribute("aria-hidden", "true");
  hash.textContent = "#";
  const name = document.createElement("span");
  name.className = "channel-name";
  name.textContent = channel.name;
  row.append(hash, name);
  row.title = peopleLabel(Number(channel.member_count));
  if (unread > 0n) {
    row.append(unreadBadge(unread));
    row.setAttribute("aria-label", `${channel.name}, ${unread} unread`);
  }
  // A modified click opens the link in a new tab or window, as any link.
  row.addEventListener("click", (event) => {
    if (event.metaKey || event.ctrlKey || event.shiftKey) {
      event.stopImmediatePropagation();
    }
  });
  onTap(row, () => {
    openChannel(channel.id);
    closeChannels(false);
  });
  return row;
};

const listSection = (
  title: string,
  channels: ChannelSummary[],
): HTMLElement[] => {
  if (channels.length === 0) return [];
  const heading = document.createElement("h3");
  heading.className = "list-title";
  heading.textContent = title;
  return [heading, ...channels.map(channelRow)];
};

/** Your channels first, then the ones you could join; signed out, all in one. */
const drawChannels = () => {
  if (channelList === undefined) return;
  const signedIn = client.isAuthenticated();
  const fingerprint = [
    signedIn,
    current,
    openUnread(),
    channelList
      .map(
        (channel) =>
          `${channel.id}:${channel.name}:${channel.is_member}:${unreadOf(channel)}:${channel.member_count}`,
      )
      .join(","),
  ].join("|");
  if (fingerprint === shownList) return;
  shownList = fingerprint;
  const mine = channelList.filter((channel) => channel.is_member);
  const others = channelList.filter((channel) => !channel.is_member);
  channelListEl.replaceChildren(
    ...(signedIn
      ? [
          ...listSection("Your channels", mine),
          ...listSection(mine.length === 0 ? "Channels" : "More", others),
        ]
      : channelList.map(channelRow)),
  );
  channelListEl.removeAttribute("aria-busy");
  const unread = channelList.some(
    (channel) => channel.id !== current && unreadOf(channel) > 0n,
  );
  channelsDot.hidden = !unread;
};

// ===== Messages =====

/** A message as the list shows it: from the channel, or on its way there. */
interface Entry {
  key: string;
  from: Principal;
  at: bigint;
  text: string;
  outgoing?: Outgoing;
}

/** Keys for a channel's messages that hold from one read to the next. */
const keysOf = (messages: Message[]): string[] =>
  messages.map((message) => String(message.seq));

/**
 * Drops the sent messages the channel now holds, which it shows in their
 * place. Their copies in the channel are on screen already, so they do not
 * enter again.
 */
const settle = (shown: ChannelView) => {
  const mine = me()?.toText();
  if (mine === undefined) return;
  const keys = keysOf(shown.messages);
  const taken = new Set<number>();
  outgoing = outgoing.filter((item) => {
    if (item.state !== "sent" || item.channel !== shown.id) return true;
    for (let index = shown.messages.length - 1; index >= 0; index--) {
      const message = shown.messages[index]!;
      if (item.after !== undefined && message.at < item.after) break;
      if (
        taken.has(index) ||
        message.from.toText() !== mine ||
        message.text !== item.text
      ) {
        continue;
      }
      taken.add(index);
      shownKeys.add(keys[index]!);
      return false;
    }
    return true;
  });
};

/** Whether two messages read as one group: one sender, one day, close in time. */
const together = (earlier: Entry | undefined, later: Entry | undefined) =>
  earlier !== undefined &&
  later !== undefined &&
  earlier.from.toText() === later.from.toText() &&
  dayKey(dateOf(earlier.at)) === dayKey(dateOf(later.at)) &&
  later.at - earlier.at <= GROUP_GAP_NS;

const linkButton = (label: string, act: () => void): HTMLButtonElement => {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "link";
  button.textContent = label;
  button.addEventListener("click", act);
  return button;
};

const textNote = (text: string, symbol?: keyof typeof ICONS): HTMLElement => {
  const note = document.createElement("div");
  note.className = "note";
  if (symbol !== undefined) note.append(icon(symbol));
  note.append(text);
  return note;
};

/** The quiet line under a message of yours: sending, sent, or not sent. */
const noteFor = (entry: Entry, own: boolean, end: boolean) => {
  const item = entry.outgoing;
  if (item === undefined) {
    return own && end ? textNote("Sent", "check") : undefined;
  }
  if (item.state === "sending") return textNote("Sending…");
  if (item.state === "sent") return textNote("Sent", "check");
  const note = document.createElement("div");
  note.className = "note failed";
  const again = linkButton("Retry", () => retry(item));
  again.disabled = sending();
  const separator = () => {
    const dot = document.createElement("span");
    dot.setAttribute("aria-hidden", "true");
    dot.textContent = "·";
    return dot;
  };
  note.append(
    "Not sent",
    separator(),
    again,
    separator(),
    linkButton("Delete", () => discard(item)),
  );
  return note;
};

const messageNodes = (
  entry: Entry,
  own: boolean,
  place: { first: boolean; last: boolean; end: boolean },
  fresh: boolean,
): HTMLElement[] => {
  const row = document.createElement("div");
  row.className = [
    "msg",
    place.first ? "first" : "",
    place.last ? "last" : "",
    fresh ? "enter" : "",
    entry.outgoing?.state ?? "",
  ]
    .filter((name) => name !== "")
    .join(" ");
  row.dataset.key = entry.key;
  const bubble = document.createElement("div");
  bubble.className = "bubble";
  bubble.textContent = entry.text;
  const aside = document.createElement("div");
  aside.className = "aside";
  if (entry.outgoing === undefined) {
    aside.append(timeElement(entry.at), copyButton(entry.text, "Copy message"));
  } else if (entry.outgoing.state === "failed") {
    aside.append(icon("alert"));
  }
  row.append(bubble, aside);
  const note = noteFor(entry, own, place.end);
  return note === undefined ? [row] : [row, note];
};

/** The messages by day, and within a day in groups by sender. */
const timeline = (
  entries: Entry[],
  mine: string | undefined,
  fresh: Set<string>,
): HTMLElement[] => {
  const days: HTMLElement[] = [];
  let day: HTMLElement | undefined;
  let stack: HTMLElement | undefined;
  entries.forEach((entry, index) => {
    const previous = entries[index - 1];
    const next = entries[index + 1];
    const date = dateOf(entry.at);
    const own = entry.from.toText() === mine;
    if (
      day === undefined ||
      previous === undefined ||
      dayKey(dateOf(previous.at)) !== dayKey(date)
    ) {
      day = document.createElement("section");
      day.className = "day";
      day.setAttribute("aria-label", dayLabel(date));
      const label = document.createElement("div");
      label.className = "day-label";
      label.textContent = dayLabel(date);
      day.append(label);
      days.push(day);
    }
    const first = !together(previous, entry);
    if (first || stack === undefined) {
      const group = document.createElement("div");
      group.className = own ? "group mine" : "group theirs";
      if (!own) group.append(avatarOf(entry.from));
      stack = document.createElement("div");
      stack.className = "stack";
      const meta = document.createElement("div");
      meta.className = "group-meta";
      if (!own) {
        const who = document.createElement("span");
        who.className = "who";
        who.textContent = nameOf(entry.from);
        who.title = entry.from.toText();
        meta.append(who);
      }
      meta.append(timeElement(entry.at));
      stack.append(meta);
      group.append(stack);
      day.append(group);
    }
    stack.append(
      ...messageNodes(
        entry,
        own,
        { first, last: !together(entry, next), end: next === undefined },
        fresh.has(entry.key),
      ),
    );
  });
  return days;
};

const atEnd = (): boolean =>
  scrollerEl.scrollHeight - scrollerEl.scrollTop - scrollerEl.clientHeight <
  NEAR_END_PX;

const toEnd = (smooth = false) => {
  scrollerEl.scrollTo({
    top: scrollerEl.scrollHeight,
    behavior: smooth && !reducedMotion.matches ? "smooth" : "auto",
  });
  pinned = true;
  jumpBtn.hidden = true;
};

/** The first message in view and how far down it sits, to keep it there. */
interface Anchor {
  key: string;
  offset: number;
}

const anchorOf = (): Anchor | undefined => {
  const top = scrollerEl.getBoundingClientRect().top;
  for (const row of messagesEl.querySelectorAll<HTMLElement>(".msg")) {
    const box = row.getBoundingClientRect();
    if (box.bottom > top) {
      return { key: row.dataset.key ?? "", offset: box.top - top };
    }
  }
  return undefined;
};

const restore = (anchor: Anchor | undefined) => {
  if (anchor === undefined) return;
  const row = Array.from(messagesEl.querySelectorAll<HTMLElement>(".msg")).find(
    (candidate) => candidate.dataset.key === anchor.key,
  );
  if (row === undefined) return;
  scrollerEl.scrollTop +=
    row.getBoundingClientRect().top -
    scrollerEl.getBoundingClientRect().top -
    anchor.offset;
};

const drawMessages = (shown: ChannelView) => {
  const principal = me();
  const mine = principal?.toText();
  const keys = keysOf(shown.messages);
  const entries: Entry[] = shown.messages.map((message, index) => ({
    key: keys[index]!,
    from: message.from,
    at: message.at,
    text: message.text,
  }));
  if (principal !== undefined) {
    for (const item of outgoing.filter((item) => item.channel === shown.id)) {
      entries.push({
        key: `out:${item.id}`,
        from: principal,
        at: item.at,
        text: item.text,
        outgoing: item,
      });
    }
  }

  const fresh = loaded
    ? entries.filter((entry) => !shownKeys.has(entry.key))
    : [];
  // A reader at the end, or one who just wrote, wants the end in view; one
  // reading further up keeps their place and is told what came in.
  const stick =
    !loaded || pinned || fresh.some((entry) => entry.outgoing !== undefined);
  const anchor = stick ? undefined : anchorOf();

  messagesEl.replaceChildren(
    ...(entries.length === 0
      ? [
          stateBox(
            "chat",
            "No messages yet",
            client.isAuthenticated()
              ? `Say hello. Everyone in #${shown.name} gets a notification.`
              : "Sign in to join the channel and start the conversation.",
          ),
        ]
      : timeline(entries, mine, new Set(fresh.map((entry) => entry.key)))),
  );
  messagesEl.removeAttribute("aria-busy");
  shownKeys = new Set(entries.map((entry) => entry.key));
  loaded = true;

  if (stick) toEnd();
  else restore(anchor);

  const arrivals = fresh.filter(
    (entry) => entry.outgoing === undefined && entry.from.toText() !== mine,
  );
  const latest = arrivals.at(-1);
  if (latest !== undefined) {
    announce(
      arrivals.length === 1
        ? `${nameOf(latest.from)}: ${latest.text}`
        : `${arrivals.length} new messages. ${nameOf(latest.from)}: ${latest.text}`,
    );
    if (!stick) jumpBtn.hidden = false;
  }
};

/** Draws the open channel and what is on its way to it, unless nothing changed. */
const draw = () => {
  roomNameEl.textContent = channelName();
  if (view === undefined) return;
  const fingerprint = [
    view.id,
    me()?.toText(),
    client.isAuthenticated(),
    view.members.map((member) => member.who.toText()).join(","),
    view.names.map(([who, name]) => `${who.toText()}=${name}`).join(","),
    view.messages.length,
    view.messages[0]?.at,
    view.messages.at(-1)?.at,
    outgoing.map((item) => `${item.id}:${item.state}`).join(","),
    sending(),
    // Once a day, so "Today" becomes "Yesterday".
    dayKey(new Date()),
    // Once a minute, so the time left in the header counts down.
    Math.floor(Date.now() / 60_000),
  ].join("|");
  if (fingerprint === shownView) return;
  shownView = fingerprint;
  drawMembers(view);
  drawMessages(view);
};

/**
 * Where the page keeps the channels and the open one as it last read them, to
 * draw at once on the next visit.
 */
const CACHE_KEY = "notification-chat:channels";

const CacheType = IDL.Record({
  channels: IDL.Vec(ChannelSummaryType),
  open: IDL.Opt(ChannelViewType),
});

interface Cached {
  channels: ChannelSummary[];
  open: [] | [ChannelView];
}

const cache = () => {
  if (channelList === undefined) return;
  try {
    const cached: Cached = {
      channels: channelList,
      open: view === undefined ? [] : [view],
    };
    const bytes = new Uint8Array(IDL.encode([CacheType], [cached]));
    let binary = "";
    for (const byte of bytes) binary += String.fromCharCode(byte);
    localStorage.setItem(CACHE_KEY, btoa(binary));
  } catch {
    // the next visit waits for the canister instead
  }
};

const cached = (): Cached | undefined => {
  try {
    const stored = localStorage.getItem(CACHE_KEY);
    if (stored === null) return undefined;
    const bytes = Uint8Array.from(atob(stored), (char) => char.charCodeAt(0));
    const [decoded] = IDL.decode([CacheType], bytes);
    return decoded as unknown as Cached;
  } catch {
    return undefined;
  }
};

/**
 * Draws the channels as the last visit read them, while the canister
 * answers. Only draws: reconciling what this page sent and marking read wait
 * for the live channel.
 */
const drawCached = () => {
  const stored = cached();
  if (stored === undefined || channelList !== undefined) return;
  channelList = stored.channels;
  const [open] = stored.open;
  if (open !== undefined) views.set(open.id, open);
  if (open?.id === current) {
    view = open;
    joined = isMemberOf(open);
    markedUpTo = open.read_up_to;
    names = new Map(open.names.map(([who, name]) => [who.toText(), name]));
  }
  drawChannels();
  draw();
  render();
  renderUnread();
};

/**
 * Whether the signed-in identity is in the channel. The auth client knows who
 * is signed in from the moment it is made, so a cached channel answers this
 * as well as a live one.
 */
const isMemberOf = (shown: ChannelView): boolean => {
  const principal = me()?.toText();
  return (
    principal !== undefined &&
    shown.members.some((member) => member.who.toText() === principal)
  );
};

const renderChannels = (channels: ChannelSummary[]) => {
  channelList = channels;
  drawChannels();
  renderCreate();
  renderUnread();
};

const renderChannel = (shown: ChannelView) => {
  views.set(shown.id, shown);
  if (shown.id !== current) return;
  view = shown;
  cache();
  joined = isMemberOf(shown);
  if (shown.read_up_to > markedUpTo) markedUpTo = shown.read_up_to;
  names = new Map(shown.names.map(([who, name]) => [who.toText(), name]));
  settle(shown);
  draw();
  render();
  markRead();
};

/** Instead of the skeleton, where the first read of the channel failed. */
const showUnreachable = () => {
  messagesEl.replaceChildren(
    stateBox(
      "alert",
      "Can't reach the chat",
      "Trying again every few seconds.",
    ),
  );
  messagesEl.removeAttribute("aria-busy");
};

/** The skeleton, while a channel the page has not read yet loads. */
const skeleton = messagesEl.innerHTML;

/**
 * Shows another channel: drawn at once where it was read before, else as the
 * skeleton until its read answers. The address follows, so a reload or a
 * shared link opens the same channel.
 */
const openChannel = (id: ChannelId, replace = false) => {
  if (id !== current) {
    current = id;
    const url = new URL(location.href);
    url.pathname = channelPath(id);
    if (replace) history.replaceState(null, "", url);
    else history.pushState(null, "", url);
  }
  view = views.get(id);
  joined = false;
  loaded = false;
  pinned = true;
  shownKeys = new Set();
  shownView = "";
  markedUpTo = view?.read_up_to ?? 0n;
  jumpBtn.hidden = true;
  if (view === undefined) {
    messagesEl.innerHTML = skeleton;
    messagesEl.setAttribute("aria-busy", "true");
  } else {
    renderChannel(view);
  }
  drawChannels();
  draw();
  render();
  void refresh().then(reportLooking);
};

window.addEventListener("popstate", () => {
  openChannel(channelAt(location.pathname), true);
});

// ===== Notification stats =====

const NOTHING: Counts = {
  queued: 0n,
  accepted: 0n,
  received: 0n,
  opened: 0n,
  dropped: 0n,
  deferred: 0n,
  paused: 0n,
};

const add = (into: Counts, from: Counts): Counts => ({
  queued: into.queued + from.queued,
  accepted: into.accepted + from.accepted,
  received: into.received + from.received,
  opened: into.opened + from.opened,
  dropped: into.dropped + from.dropped,
  deferred: into.deferred + from.deferred,
  paused: into.paused + from.paused,
});

const HOUR_NS = 3_600_000_000_000n;

/**
 * A gateway origin as Internet Identity spells it, so that `icp0.io`,
 * `icp.net` and `ic0.app` read as the same app. Anything else stands as it is.
 */
const fold = (origin: string): string =>
  origin.replace(
    /^https:\/\/([a-z0-9-]+)\.(icp0\.io|icp\.net)$/,
    "https://$1.ic0.app",
  );

/**
 * What the canister is set up to do, and what stands in its way. The
 * library's own misconfiguration note is shown only while it still applies:
 * the library writes one when a send hits it and never takes it back.
 */
const configLines = (
  config: NotificationConfig,
  metrics: NotificationStats,
): { text: string; warning: boolean }[] => {
  const origin = config.origin[0];
  const sender = config.sender[0];
  const lines: { text: string; warning: boolean }[] = [];

  if (origin === undefined) {
    lines.push({
      text: "No origin set, so nothing is sent: put this app's origin into notification_origin in icp.yaml and deploy again.",
      warning: true,
    });
  } else if (sender === undefined) {
    lines.push({
      text: `Sending for ${origin}, but notification_sender names no canister, so nothing is sent.`,
      warning: true,
    });
  } else {
    lines.push({
      text: `Sending for ${origin} through Internet Identity ${sender.toText()}.`,
      warning: false,
    });
  }
  if (origin !== undefined && fold(origin) !== fold(location.origin)) {
    lines.push({
      text: `This page is at ${location.origin}, which is not that origin: Internet Identity records consent for the origin a page signs in from, and looks for the sender list at the one the canister names.`,
      warning: true,
    });
  }
  const signsInAt =
    appConfig.identityProvider?.canisterId ?? MAINNET_II_CANISTER_ID;
  if (sender !== undefined && sender.toText() !== signsInAt) {
    lines.push({
      text: `This page signs in at Internet Identity ${signsInAt}, which is not the one the canister sends through: consent given at one is unknown to the other.`,
      warning: true,
    });
  }

  const noted = metrics.misconfigured[0];
  if (noted !== undefined) {
    const why = Object.keys(noted.why)[0];
    const stillStands =
      (why === "Origin" && origin === undefined) ||
      (why === "Sender" && sender === undefined) ||
      why === "NotAuthorizedSender";
    if (stillStands) {
      lines.push({
        text:
          why === "NotAuthorizedSender"
            ? `Internet Identity refused this canister as a sender at ${timeOf(noted.since)}: the origin's /.well-known/ii-notification-senders did not name it. Checked again hourly.`
            : `The library has dropped every send since ${timeOf(noted.since)} for that reason.`,
        warning: true,
      });
    }
  }
  return lines;
};

/** The funnel with one row per stage, so it fits the sidebar's width. */
const renderStats = (
  metrics: NotificationStats,
  config: NotificationConfig,
) => {
  const now = BigInt(Date.now()) * 1_000_000n;
  const since = (hours: bigint): Counts =>
    metrics.hours
      .filter((bucket) => bucket.start >= now - hours * HOUR_NS)
      .map((bucket) => bucket.counts)
      .reduce(add, NOTHING);
  /** Every error the library counted in those hours, of any kind. */
  const errorsSince = (hours: bigint): bigint =>
    metrics.hours
      .filter((bucket) => bucket.start >= now - hours * HOUR_NS)
      .flatMap((bucket) => bucket.errors.map(([, count]) => count))
      .reduce((sum, count) => sum + count, 0n);

  const configuration = document.createElement("ul");
  configuration.className = "config";
  for (const line of configLines(config, metrics)) {
    const item = document.createElement("li");
    item.className = line.warning ? "warning" : "";
    item.textContent = line.text;
    configuration.append(item);
  }
  const summary = document.createElement("p");
  summary.textContent = `backlog ${metrics.backlog}: notifications waiting for Internet Identity to accept them`;

  const cell = (tag: "th" | "td", text: string, title?: string) => {
    const element = document.createElement(tag);
    element.textContent = text;
    if (title !== undefined) element.title = title;
    return element;
  };
  const windows: [string, string, Counts, bigint][] = [
    ["1 h", "last hour", since(1n), 1n],
    ["24 h", "last 24 hours", since(24n), 24n],
    ["30 d", "last 30 days", since(720n), 720n],
  ];
  const stages = [
    "queued",
    "accepted",
    "received",
    "opened",
    "dropped",
    "deferred",
    "paused",
  ] as const;
  const table = document.createElement("table");
  table
    .createTHead()
    .append(
      cell("th", ""),
      ...windows.map(([label, title]) => cell("th", label, title)),
    );
  const body = table.createTBody();
  for (const stage of stages) {
    body
      .insertRow()
      .append(
        cell("th", stage),
        ...windows.map(([, , counts]) => cell("td", String(counts[stage]))),
      );
  }
  body
    .insertRow()
    .append(
      cell(
        "th",
        "errors",
        "Inputs the library corrected or dropped, failed calls, and notifications lost",
      ),
      ...windows.map(([, , , hours]) => cell("td", String(errorsSince(hours)))),
    );
  body
    .insertRow()
    .append(
      cell("th", "opened/queued"),
      ...windows.map(([, , counts]) =>
        cell(
          "td",
          counts.queued === 0n
            ? "–"
            : `${((Number(counts.opened) / Number(counts.queued)) * 100).toFixed(0)}%`,
        ),
      ),
    );

  statsEl.replaceChildren(configuration, summary, table);
};

// ===== Reading and writing =====

let reader: Promise<ChatService> | undefined;

/**
 * The anonymous actor: queries need no identity. Made once, unless making it
 * failed (a replica still starting, say), when the next poll tries again.
 */
const read = (): Promise<ChatService> =>
  (reader ??= actorFor().catch((error: unknown) => {
    reader = undefined;
    throw error;
  }));

/** An actor as the signed-in identity, for the calls that change a channel. */
const write = async (): Promise<ChatService> =>
  actorFor(await client.getIdentity());

/**
 * Reads the channels and the open one. Signed in, as the signed-in identity:
 * the canister answers which channels it is in and what it has not read.
 */
const refresh = async () => {
  try {
    const chat = client.isAuthenticated() ? await signedActor() : await read();
    const asked = current;
    const [channels, found] = await Promise.all([
      chat.channels(),
      chat.channel(asked),
    ]);
    renderChannels(channels);
    const [shown] = found;
    if (shown !== undefined) {
      renderChannel(shown);
    } else if (asked === current && asked !== MAIN) {
      // Deleted at a day old, or a link to one that never was: the main
      // channel always exists.
      const name = views.get(asked)?.name;
      views.delete(asked);
      showStatus(
        name === undefined
          ? "That channel doesn't exist anymore. Channels are deleted 24 hours after they're created."
          : `#${name} was deleted: channels are deleted 24 hours after they're created.`,
      );
      openChannel(MAIN, true);
      return;
    }
    if (statusEl.textContent === OFFLINE) showStatus("");
    if (!statsEl.hidden) {
      const [metrics, config] = await Promise.all([
        chat.notification_stats(),
        chat.notification_config(),
      ]);
      renderStats(metrics, config);
    }
  } catch (error) {
    showStatus(describe(error));
    if (!loaded) showUnreachable();
  }
};

/** Claims a name, and says so where what was given is not what was asked. */
const claim = async (chat: ChatService, wanted: string): Promise<void> => {
  const given = await chat.claim_name(wanted);
  if (given !== wanted) {
    showStatus(`${wanted} is taken, so you are ${given}.`);
  }
};

const whileBusy = async (run: () => Promise<void>) => {
  busy = true;
  showStatus("");
  render();
  try {
    await run();
  } catch (error) {
    showStatus(describe(error));
  } finally {
    busy = false;
    render();
    await refresh();
  }
};

authBtn.addEventListener("click", () => {
  busyLabel = client.isAuthenticated() ? "Signing out…" : "Signing in…";
  void whileBusy(async () => {
    if (client.isAuthenticated()) {
      // Leaving is what stops the notifications, so a failure to leave keeps
      // the sign-in: signed out but still in a channel, the user would go on
      // being notified with no way to stop it until the next sign-in.
      try {
        await (await write()).leave_all();
      } catch (error) {
        throw new Error(
          `Could not leave your channels, so you are still signed in; try again. (${describe(error)})`,
        );
      }
      await client.signOut();
      joined = false;
      outgoing = [];
      return;
    }
    // Alongside the sign-in rather than after it: the client closes the
    // channel to Internet Identity once nothing is in flight, and reopening it
    // needs a click this continuation no longer has. Its failure is reported
    // rather than thrown, so an Internet Identity that does not notify (or
    // refuses) still signs the user in.
    recentre();
    const signedIn = client.signIn();
    // A user who declines needs no notice: the switch says Off.
    const consent = client.requestNotificationConsent().then(
      () => undefined,
      (error) =>
        error instanceof NotificationsUnsupportedError
          ? "Notifications aren't available here."
          : `Couldn't turn on notifications. (${describe(error)})`,
    );
    // The name Internet Identity holds for this identity, where it holds one
    // and the user agrees to share it. An identity signed in with a passkey
    // alone has none, and is answered with an empty bundle. A fresh nonce
    // each time: the bundle is read, not verified.
    const named = client
      .requestAttributes({
        keys: ["name"],
        nonce: () =>
          Promise.resolve(crypto.getRandomValues(new Uint8Array(32))),
      })
      .then(
        (signed) => nameAmong(signed.data),
        () => undefined,
      );
    await signedIn;
    const notNotified = await consent;
    const provided = await named;
    const chat = await write();
    await chat.arrive();
    if (provided !== undefined) {
      await claim(chat, provided);
    }
    if (notNotified !== undefined) {
      showStatus(`${statusEl.textContent ?? ""} ${notNotified}`.trim());
    }
    await refreshDevice();
  });
});

/** Sends a message of this page's, and marks it failed if that fails. */
const deliver = (item: Outgoing) => {
  item.state = "sending";
  render();
  draw();
  void (async () => {
    try {
      await (await write()).send(item.channel, item.text);
      item.state = "sent";
      showStatus("");
    } catch (error) {
      item.state = "failed";
      showStatus(`Not sent: ${describe(error)}`);
    } finally {
      render();
      draw();
      await refresh();
    }
  })();
};

const retry = (item: Outgoing) => {
  if (sending()) return;
  item.after = views.get(item.channel)?.messages.at(-1)?.at;
  deliver(item);
};

const discard = (item: Outgoing) => {
  outgoing = outgoing.filter((other) => other !== item);
  draw();
};

composeEl.addEventListener("submit", (event) => {
  event.preventDefault();
  const text = textEl.value.trim();
  if (text === "" || sendBtn.disabled) return;
  // The box is cleared at once and stays open, so the next message can be
  // typed while this one is on its way; the button keeps them one at a time.
  textEl.value = "";
  fitText();
  const item: Outgoing = {
    id: outgoingIds++,
    channel: current,
    text,
    state: "sending",
    at: BigInt(Date.now()) * 1_000_000n,
    after: view?.messages.at(-1)?.at,
  };

  outgoing.push(item);
  deliver(item);
});

textEl.addEventListener("input", () => {
  fitText();
  render();
});

textEl.addEventListener("keydown", (event) => {
  // Enter sends and Shift+Enter breaks the line; neither while an input
  // method is still composing a character.
  if (
    event.key !== "Enter" ||
    event.shiftKey ||
    event.isComposing ||
    event.keyCode === 229
  ) {
    return;
  }
  event.preventDefault();
  composeEl.requestSubmit();
});

statusDismissBtn.addEventListener("click", () => showStatus(""));

claimEl.addEventListener("submit", (event) => {
  event.preventDefault();
  const wanted = nameEl.value.trim();
  if (wanted === "" || claimBtn.disabled) return;
  claiming = true;
  showStatus("");
  render();
  void (async () => {
    try {
      await claim(await write(), wanted);
      nameEl.value = "";
      closeMenu();
    } catch (error) {
      showStatus(`Not claimed: ${describe(error)}`);
    } finally {
      claiming = false;
      render();
      await refresh();
    }
  })();
});

nameEl.addEventListener("input", render);

// ===== Creating, joining and leaving channels =====

/** Runs a change to the channels, then reads them again. */
const changeChannels = (failure: string, run: () => Promise<void>) => {
  if (changing) return;
  changing = true;
  showStatus("");
  render();
  void (async () => {
    try {
      await run();
    } catch (error) {
      showStatus(`${failure}: ${describe(error)}`);
    } finally {
      changing = false;
      render();
      await refresh();
    }
  })();
};

// ===== The new channel dialog =====

/** The longest channel name the canister keeps, in characters. */
const MAX_NAME = 32;

/** What the canister refused the last name with, until it is edited. */
let createRefusal = "";
let creating = false;

/**
 * Why the name in the field cannot be created, as far as the page knows: the
 * channel limit, or a channel of that name, compared as the canister compares.
 */
const createProblem = (): string => {
  if ((channelList?.length ?? 0) >= MAX_CHANNELS) {
    return `There are ${MAX_CHANNELS} channels, the most there can be. The oldest is deleted when it turns 24 hours old.`;
  }
  const name = channelNameEl.value.trim().toLowerCase();
  const taken = channelList?.find(
    (channel) => channel.name.toLowerCase() === name,
  );
  if (taken !== undefined) return `#${taken.name} already exists.`;
  return createRefusal;
};

const renderCreate = () => {
  const problem = createProblem();
  createErrorEl.textContent = problem;
  createErrorEl.hidden = problem === "";
  nameCountEl.textContent = `${channelNameEl.value.length}/${MAX_NAME}`;
  nameCountEl.classList.toggle("full", channelNameEl.value.length >= MAX_NAME);
  createBtn.disabled =
    creating || problem !== "" || channelNameEl.value.trim() === "";
  createBtn.textContent = creating ? "Creating…" : "Create";
};

onTap(createOpenBtn, () => {
  channelNameEl.value = "";
  createRefusal = "";
  renderCreate();
  createDialog.showModal();
});

createCancelBtn.addEventListener("click", () => createDialog.close());

// The backdrop is the dialog itself, outside its form.
createDialog.addEventListener("click", (event) => {
  // Not the click that may follow the tap on "+" that opened it.
  if (event.timeStamp - touchTapAt < TAP_MS) return;
  if (event.target === createDialog) createDialog.close();
});

createDialog.addEventListener("close", () => createOpenBtn.focus());

createEl.addEventListener("submit", (event) => {
  event.preventDefault();
  const name = channelNameEl.value.trim();
  if (name === "" || createBtn.disabled) return;
  creating = true;
  renderCreate();
  void (async () => {
    try {
      const id = await (await write()).create_channel(name);
      createDialog.close();
      openChannel(id);
      closeChannels(false);
    } catch (error) {
      createRefusal = describe(error);
    } finally {
      creating = false;
      renderCreate();
      await refresh();
    }
  })();
});

channelNameEl.addEventListener("input", () => {
  createRefusal = "";
  renderCreate();
});

joinBtn.addEventListener("click", () => {
  const channel = current;
  changeChannels("Not joined", async () => {
    await (await write()).join(channel);
  });
});

leaveBtn.addEventListener("click", () => {
  const channel = current;
  hideChannelMenu();
  changeChannels("Not left", async () => {
    await (await write()).leave(channel);
  });
});

const hideChannelMenu = () => {
  try {
    if (channelMenu.matches(":popover-open")) channelMenu.hidePopover();
  } catch {
    // not open
  }
};

// Under the button and right-aligned with it, inside the window; the popover
// itself closes on Escape and on a click outside it.
channelMenu.addEventListener("beforetoggle", (event) => {
  if ((event as ToggleEvent).newState !== "open") return;
  const anchor = channelMenuBtn.getBoundingClientRect();
  const viewport = document.documentElement.clientWidth;
  channelMenu.style.top = `${anchor.bottom + 4}px`;
  channelMenu.style.right = `${Math.max(8, viewport - anchor.right)}px`;
  channelMenu.style.left = "auto";
});
channelMenu.addEventListener("toggle", (event) => {
  const open = (event as ToggleEvent).newState === "open";
  channelMenuBtn.classList.toggle("open", open);
  channelMenuBtn.setAttribute("aria-expanded", String(open));
  if (open) leaveBtn.focus();
});

/** Shows or hides the stats, loading them when they show. */
const showStats = (shown: boolean) => {
  statsEl.hidden = !shown;
  if (shown && statsEl.childElementCount === 0) {
    statsEl.replaceChildren(
      ...["w-70", "w-55", "w-60"].map((width) => {
        const line = document.createElement("span");
        line.className = `sk sk-line ${width}`;
        return line;
      }),
    );
  }
  if (shown) void refresh();
};

// ===== Notifications on this device =====

/**
 * What the notification settings show:
 * - `setup`: a button, one step per click, until this device gets the app's
 *   own notifications: consent, then subscribing, then, in an app installed
 *   from Safari that ICP Alerts may also notify, linking the two.
 * - `switch`: set up; on or off for this app on this device.
 * - `account`: no Web Push here, so Internet Identity delivers; on or off for
 *   the whole account.
 * - `blocked`: the browser refuses this site notifications.
 * - `unavailable`: an Internet Identity that does not notify, or nobody signed in.
 */
type NotifyView =
  | { show: "setup"; step: "consent" | "subscribe" | "link" }
  | { show: "switch"; on: boolean }
  | { show: "account"; on: boolean }
  | { show: "blocked" }
  | { show: "unavailable" };

let notify: NotifyView = { show: "unavailable" };
/** A setup, switch or banner click in flight. */
let switching = false;

const OFFER_DISMISSED = "notification-offer-dismissed";

const offerDismissed = (): boolean => {
  try {
    return localStorage.getItem(OFFER_DISMISSED) === "1";
  } catch {
    return false;
  }
};

const canUseOwnServiceWorker =
  "serviceWorker" in navigator && "PushManager" in window;

/**
 * An app installed from Safari (iOS Home Screen, macOS Dock): Internet
 * Identity's own delivery shows its notifications in Safari or ICP Alerts,
 * which open the site rather than the app, until it subscribes itself.
 */
const isSafariInstalledApp =
  (navigator as Navigator & { standalone?: boolean }).standalone === true;

const readNotify = async (): Promise<NotifyView> => {
  if (!client.isAuthenticated()) return { show: "unavailable" };
  const { granted } = await client.getNotificationConsentStatus();
  if (!canUseOwnServiceWorker) return { show: "account", on: granted };
  if (!granted) return { show: "setup", step: "consent" };
  if (Notification.permission === "denied") return { show: "blocked" };
  const status = await client.getDeviceNotificationStatus();
  if (status === "not-subscribed") return { show: "setup", step: "subscribe" };
  if (
    status === "subscribed" &&
    isSafariInstalledApp &&
    (await client.getSameDeviceLinkStatus()) === "other-path-may-deliver"
  ) {
    return { show: "setup", step: "link" };
  }
  return { show: "switch", on: status === "subscribed" };
};

/**
 * Tells the canister notifications are on for this user, which ends a pause
 * Internet Identity's refusal put them in.
 */
const resumeNotifications = () =>
  write()
    .then((chat) => chat.resume_notifications())
    .catch(() => undefined);

/** Reads what the settings show, and redraws them and the banner. */
const refreshDevice = async () => {
  try {
    notify = await readNotify();
    // Permission is already given, so subscribing asks nothing: no click needed.
    if (
      notify.show === "setup" &&
      notify.step === "subscribe" &&
      Notification.permission === "granted"
    ) {
      await client.subscribeToNotifications();
      await resumeNotifications();
      notify = await readNotify();
    }
  } catch (error) {
    notify = { show: "unavailable" };
    if (!(error instanceof NotificationsUnsupportedError)) {
      showStatus(describe(error));
    }
  }
  render();
};

const SETUP_LABELS: Record<"consent" | "subscribe" | "link", string> = {
  consent: isSafariInstalledApp
    ? "Get notifications in this app"
    : "Get richer notifications",
  subscribe: isSafariInstalledApp
    ? "Get notifications in this app"
    : "Get richer notifications",
  link: "Only receive notifications in this app",
};

const hintOf = (view: NotifyView): string => {
  switch (view.show) {
    case "setup":
      return view.step === "link" ? "ICP Alerts shows them too" : "";
    case "switch":
      return view.on ? "On this device" : "Off on this device";
    case "account":
      return view.on ? "On all your devices" : "Off";
    case "blocked":
      return "Blocked by your browser";
    case "unavailable":
      return "";
  }
};

const isNotifyOn = (view: NotifyView): boolean =>
  (view.show === "switch" || view.show === "account") && view.on;

const renderNotifications = () => {
  // Signing out leaves the last reading behind; it no longer applies.
  const shown: NotifyView = client.isAuthenticated()
    ? notify
    : { show: "unavailable" };
  notifyEl.hidden = shown.show === "unavailable";
  railNotifyBtn.hidden = shown.show === "unavailable";
  railNotifyBtn.classList.toggle("off", !isNotifyOn(shown));

  const isSwitch =
    shown.show === "switch" ||
    shown.show === "account" ||
    shown.show === "blocked";
  notifyToggle.hidden = !isSwitch;
  notifyToggle.setAttribute("aria-checked", String(isNotifyOn(shown)));
  notifyToggle.disabled = switching || shown.show === "blocked";
  notifyHintEl.textContent = hintOf(shown);

  notifySetupBtn.hidden = shown.show !== "setup";
  notifySetupBtn.disabled = switching;
  if (shown.show === "setup")
    notifySetupBtn.textContent = SETUP_LABELS[shown.step];

  // The banner is the setup button, until dismissed; the settings keep it.
  const offered = shown.show === "setup" && !offerDismissed();
  offerEl.hidden = !offered;
  if (shown.show === "setup") {
    offerTextEl.textContent = SETUP_LABELS[shown.step];
    offerBtn.textContent = shown.step === "link" ? "Only here" : "Turn on";
  }
  offerBtn.disabled = switching;
};

/** Runs a click's calls, then reads what the settings show again. */
const switchDevice = (run: () => Promise<unknown>) => {
  switching = true;
  render();
  void run()
    .catch((error: unknown) => showStatus(describe(error)))
    .finally(async () => {
      switching = false;
      await refreshDevice();
    });
};

// Each handler reaches Internet Identity, the permission prompt or Safari
// before it awaits anything, so the click still counts as the user's.
const setUp = () => {
  if (notify.show !== "setup") return;
  const { step } = notify;
  if (step === "consent") recentre();
  switchDevice(async () => {
    switch (step) {
      case "consent":
        await client.requestNotificationConsent();
        await resumeNotifications();
        return;
      case "subscribe":
        await client.subscribeToNotifications();
        await resumeNotifications();
        return;
      case "link":
        await client.requestSameDeviceLink();
        return;
    }
  });
};

notifySetupBtn.addEventListener("click", setUp);
offerBtn.addEventListener("click", setUp);

notifyToggle.addEventListener("click", () => {
  const from = notify;
  if (from.show === "account" && !from.on) recentre();
  switchDevice(async () => {
    switch (from.show) {
      case "switch":
        // This app on this device only.
        if (from.on) await client.unsubscribeFromNotifications();
        else {
          await client.subscribeToNotifications();
          await resumeNotifications();
        }
        return;
      case "account":
        if (from.on) await client.revokeNotificationConsent();
        else {
          await client.requestNotificationConsent();
          await resumeNotifications();
        }
        return;
      case "setup":
      case "blocked":
      case "unavailable":
        return;
    }
  });
});

offerDismissBtn.addEventListener("click", () => {
  try {
    localStorage.setItem(OFFER_DISMISSED, "1");
  } catch {
    // remembered for this page only
  }
  render();
});

// ===== Reading a channel =====

/**
 * The number of the newest message this identity has read in the open
 * channel, as the canister keeps it for all its devices and as this page has
 * since marked.
 */
let markedUpTo = 0n;
/** The channels with a mark in flight, one at a time each. */
const marking = new Set<ChannelId>();

/** The actor for the signed-in identity, made again when that changes. */
let signed: { who: string; chat: Promise<ChatService> } | undefined;
const signedActor = (): Promise<ChatService> => {
  const who = me()?.toText() ?? "";
  if (signed?.who !== who) signed = { who, chat: write() };
  return signed.chat;
};

const TITLE = document.title;

/** Messages from others in the open channel after what this page has marked read. */
const openUnread = (): number => {
  const mine = me()?.toText();
  return view === undefined || !joined
    ? 0
    : view.messages.filter(
        (message) => message.from.toText() !== mine && message.seq > markedUpTo,
      ).length;
};

/**
 * What came in since this identity last read, in the page title and on the
 * installed app's icon: notifications are for when the app is not in view.
 * The open channel counts from what this page has marked, which is ahead of
 * the canister's last answer; the others count as the canister says.
 */
const renderUnread = () => {
  const elsewhere = (channelList ?? [])
    .filter((channel) => channel.id !== current)
    .reduce((sum, channel) => sum + Number(unreadOf(channel)), 0);
  const count = client.isAuthenticated() ? openUnread() + elsewhere : 0;
  drawChannels();
  document.title = count > 0 ? `(${count}) ${TITLE}` : TITLE;
  const badge = navigator as Navigator & {
    setAppBadge?: (count: number) => Promise<void>;
    clearAppBadge?: () => Promise<void>;
  };
  void (
    count > 0 ? badge.setAppBadge?.(count) : badge.clearAppBadge?.()
  )?.catch(() => undefined);
};

/** Whether the member is at the page: it is visible and has focus. */
const isAtPage = (): boolean =>
  document.visibilityState === "visible" && document.hasFocus();

/**
 * Tells the canister the newest message in the open channel has been seen,
 * so its notification is dismissed: while the page has focus and is scrolled
 * to the end. A window that is only visible is not being read.
 */
const markRead = () => {
  if (
    view === undefined ||
    marking.has(view.id) ||
    !joined ||
    !pinned ||
    view.id !== current ||
    !isAtPage() ||
    !client.isAuthenticated()
  ) {
    return;
  }
  const mine = me()?.toText();
  const newest = view.messages.reduce<bigint | undefined>(
    (latest, message) =>
      message.from.toText() === mine ? latest : message.seq,
    undefined,
  );
  if (newest === undefined || newest <= markedUpTo) return;
  const channel = view.id;
  marking.add(channel);
  void signedActor()
    .then((chat) => chat.mark_read(channel, [newest]))
    .then(() => {
      if (channel === current && newest > markedUpTo) markedUpTo = newest;
      recordRead(channel, newest);
      renderUnread();
    })
    .catch(() => undefined)
    .finally(() => {
      marking.delete(channel);
    });
};

/** When the member last touched, clicked, typed, scrolled or moved the pointer. */
let inputAt = Date.now();
for (const type of [
  "pointerdown",
  "keydown",
  "touchstart",
  "wheel",
  "mousemove",
]) {
  window.addEventListener(
    type,
    () => {
      inputAt = Date.now();
    },
    { capture: true, passive: true },
  );
}

/**
 * While the member is present in the open channel: tells the canister so, and
 * it holds their notifications of what is written there meanwhile, long enough
 * for this page to mark it read and dismiss them.
 */
const reportLooking = () => {
  if (
    !joined ||
    !isAtPage() ||
    Date.now() - inputAt > PRESENT_MS ||
    !client.isAuthenticated()
  ) {
    return;
  }
  markRead();
  const channel = current;
  void signedActor()
    .then((chat) => chat.looking_at(channel))
    .catch(() => undefined);
};

document.addEventListener("visibilitychange", markRead);
window.addEventListener("focus", markRead);
window.addEventListener("focus", reportLooking);

// ===== Installing the app =====

/** The event Chrome and Edge fire when the app can be installed. */
interface BeforeInstallPromptEvent extends Event {
  prompt(): Promise<{ outcome: "accepted" | "dismissed" }>;
}

const isInstalled =
  !window.matchMedia("(display-mode: browser)").matches ||
  (navigator as Navigator & { standalone?: boolean }).standalone === true;

const userAgent = navigator.userAgent;
const isIos =
  /iPhone|iPad|iPod/.test(userAgent) ||
  (userAgent.includes("Macintosh") && navigator.maxTouchPoints > 1);
const isMacSafari =
  !isIos &&
  userAgent.includes("Macintosh") &&
  userAgent.includes("Safari") &&
  !/Chrome|Chromium|Edg\/|Firefox/.test(userAgent);

/** Safari has no install prompt, so the button shows the steps instead. */
const INSTALL_STEPS: string[] | undefined = isIos
  ? [
      "Open the menu (⋯).",
      "Tap Share.",
      "Tap View More.",
      "Tap Add to Home Screen.",
    ]
  : isMacSafari
    ? ["In the menu bar, choose File.", "Choose Add to Dock."]
    : undefined;

let installPrompt: BeforeInstallPromptEvent | undefined;

const renderInstall = () => {
  installBtn.hidden =
    isInstalled || (installPrompt === undefined && INSTALL_STEPS === undefined);
};

window.addEventListener("beforeinstallprompt", (event) => {
  event.preventDefault();
  installPrompt = event as BeforeInstallPromptEvent;
  renderInstall();
});

window.addEventListener("appinstalled", () => {
  installPrompt = undefined;
  installBtn.hidden = true;
});

installBtn.addEventListener("click", () => {
  if (installPrompt !== undefined) {
    const prompting = installPrompt;
    installPrompt = undefined;
    void prompting.prompt().finally(renderInstall);
    return;
  }
  if (INSTALL_STEPS === undefined) return;
  installStepsEl.replaceChildren(
    ...INSTALL_STEPS.map((step) => {
      const item = document.createElement("li");
      item.textContent = step;
      return item;
    }),
  );
  const anchor = installBtn.getBoundingClientRect();
  installHelpEl.style.top = `${anchor.bottom + 8}px`;
  installHelpEl.style.right = `${Math.max(8, document.documentElement.clientWidth - anchor.right)}px`;
  installHelpEl.togglePopover();
});

renderInstall();

// ===== Scrolling =====

/** Marks what scrolls under the header and the composer, which then show an edge. */
const markEdges = () => {
  chatEl.classList.toggle("under-header", scrollerEl.scrollTop > 0);
  chatEl.classList.toggle(
    "under-composer",
    scrollerEl.scrollHeight - scrollerEl.scrollTop - scrollerEl.clientHeight >
      1,
  );
};

scrollerEl.addEventListener(
  "scroll",
  () => {
    markEdges();
    pinned = atEnd();
    if (pinned) {
      jumpBtn.hidden = true;
      markRead();
    }
  },
  { passive: true },
);

// The list shrinks when the composer grows or the keyboard opens: a reader at
// the end stays at the end.
const keepEnd = new ResizeObserver(() => {
  if (pinned) scrollerEl.scrollTop = scrollerEl.scrollHeight;
  markEdges();
});
keepEnd.observe(scrollerEl);
keepEnd.observe(messagesEl);

jumpBtn.addEventListener("click", () => toEnd(true));

/**
 * iOS lays the keyboard over the page rather than shrinking it (Android does
 * shrink it, as the viewport meta asks), so the app is fitted to what is left
 * visible, which keeps the composer above the keyboard. A pinch zoom is left
 * alone.
 */
const fitToViewport = () => {
  const viewport = window.visualViewport;
  if (viewport === null) return;
  const covered =
    Math.abs(viewport.scale - 1) < 0.01 &&
    window.innerHeight - viewport.height > 1;
  appEl.style.height = covered ? `${viewport.height}px` : "";
  appEl.style.transform = covered ? `translateY(${viewport.offsetTop}px)` : "";
  // The new channel sheet rises above the keyboard too.
  createDialog.style.marginBottom = covered
    ? `${window.innerHeight - viewport.height - viewport.offsetTop}px`
    : "";
};
window.visualViewport?.addEventListener("resize", fitToViewport);
window.visualViewport?.addEventListener("scroll", fitToViewport);

// ===== The channels panel, the people sheet and the account menu =====

/*
 * On a phone the channels sit under the chat, which a horizontal swipe pushes
 * aside to reveal them, and the people rise from the bottom as a sheet when
 * the channel's title is tapped. A wide window shows both beside the chat.
 */

const chatCoverEl = element<HTMLDivElement>("chat-cover");

const channelsOpen = (): boolean =>
  appEl.classList.contains("showing-channels");

/** How far the chat moves aside: the channels panel's width. */
const revealWidth = (): number => channelsEl.getBoundingClientRect().width;

const railEl = railActions.parentElement!;

/**
 * The colour of the system bar while the channels are shown on a phone: the
 * channels', which take most of its width. Ahead of the page's own
 * `theme-color` tags, so it wins while it is in the head.
 */
const shownTheme = document.createElement("meta");
shownTheme.name = "theme-color";

const setChannelsOpen = (open: boolean) => {
  appEl.classList.toggle("showing-channels", open);
  channelsOpenBtn.setAttribute("aria-expanded", String(open));
  const isHidden = !open && !wide.matches;
  channelsEl.inert = isHidden;
  railEl.inert = isHidden;
  if (open && !wide.matches) {
    shownTheme.content = getComputedStyle(channelsEl).backgroundColor;
    document.head.prepend(shownTheme);
  } else {
    shownTheme.remove();
  }
};

const openChannels = () => {
  if (wide.matches) return;
  setChannelsOpen(true);
  channelListEl.querySelector<HTMLElement>("[aria-current]")?.focus();
};

const closeChannels = (refocus: boolean) => {
  if (!channelsOpen()) return;
  setChannelsOpen(false);
  if (refocus) channelsOpenBtn.focus();
};

channelsOpenBtn.addEventListener("click", () =>
  channelsOpen() ? closeChannels(true) : openChannels(),
);

/** A horizontal drag in progress, from where it started. */
interface Drag {
  pointer: number;
  x: number;
  y: number;
  /** How far the chat was aside when it started. */
  from: number;
  isHorizontal: boolean;
  /** The last position and its time, for the speed it is let go at. */
  lastX: number;
  lastAt: number;
  speed: number;
}

let drag: Drag | undefined;
/** Set by a drag, so the click that ends it does not also act. */
let isDragEnd = false;

/** Faster than this, in pixels per millisecond, a swipe decides by direction. */
const FLICK_SPEED = 0.3;

appEl.addEventListener("pointerdown", (event) => {
  if (wide.matches || event.pointerType === "mouse" || drawerOpen()) return;
  drag = {
    pointer: event.pointerId,
    x: event.clientX,
    y: event.clientY,
    from: channelsOpen() ? revealWidth() : 0,
    isHorizontal: false,
    lastX: event.clientX,
    lastAt: event.timeStamp,
    speed: 0,
  };
});

// A horizontal drag is the page's: the touch moves under it are cancelled,
// so the browser starts no scroll, and no fling for the next tap to stop.
appEl.addEventListener(
  "touchmove",
  (event) => {
    if (drag?.isHorizontal === true && event.cancelable) event.preventDefault();
  },
  { passive: false },
);

appEl.addEventListener("pointermove", (event) => {
  if (drag === undefined || event.pointerId !== drag.pointer) return;
  const dx = event.clientX - drag.x;
  const dy = event.clientY - drag.y;
  if (!drag.isHorizontal) {
    if (Math.abs(dx) < 10 && Math.abs(dy) < 10) return;
    // Mostly vertical: the list scrolls, and this is no swipe.
    if (Math.abs(dy) >= Math.abs(dx)) {
      drag = undefined;
      return;
    }
    drag.isHorizontal = true;
    appEl.classList.add("dragging");
  }
  const elapsed = event.timeStamp - drag.lastAt;
  if (elapsed > 0) drag.speed = (event.clientX - drag.lastX) / elapsed;
  drag.lastX = event.clientX;
  drag.lastAt = event.timeStamp;
  const reveal = Math.min(revealWidth(), Math.max(0, drag.from + dx));
  appEl.style.setProperty("--reveal", `${reveal}px`);
});

const endDrag = (event: PointerEvent) => {
  if (drag === undefined || event.pointerId !== drag.pointer) return;
  const ended = drag;
  drag = undefined;
  if (!ended.isHorizontal) return;
  // Taken over by the browser: its position says nothing, so the channels
  // stay as they were before the drag.
  if (event.type === "pointercancel") {
    appEl.classList.remove("dragging");
    appEl.style.removeProperty("--reveal");
    setChannelsOpen(ended.from > 0);
    return;
  }
  isDragEnd = true;
  window.setTimeout(() => {
    isDragEnd = false;
  });
  const reveal = Math.min(
    revealWidth(),
    Math.max(0, ended.from + event.clientX - ended.x),
  );
  const open =
    Math.abs(ended.speed) > FLICK_SPEED
      ? ended.speed > 0
      : reveal > revealWidth() / 2;
  appEl.classList.remove("dragging");
  appEl.style.removeProperty("--reveal");
  setChannelsOpen(open);
};

appEl.addEventListener("pointerup", endDrag);
appEl.addEventListener("pointercancel", endDrag);

// The strip of chat left in view closes the channels, as a tap or a swipe.
chatCoverEl.addEventListener("click", () => {
  if (!isDragEnd) closeChannels(true);
});

wide.addEventListener("change", () => {
  setChannelsOpen(false);
});
setChannelsOpen(false);

const drawerOpen = (): boolean => appEl.classList.contains("drawer-open");

const openPeople = () => {
  appEl.classList.add("drawer-open");
  peopleOpenBtn.setAttribute("aria-expanded", "true");
  peopleEl.setAttribute("role", "dialog");
  peopleEl.setAttribute("aria-modal", "true");
  chatEl.inert = true;
  peopleCloseBtn.focus();
};

const closePeople = (refocus: boolean) => {
  if (!drawerOpen()) return;
  appEl.classList.remove("drawer-open");
  peopleOpenBtn.setAttribute("aria-expanded", "false");
  peopleEl.removeAttribute("role");
  peopleEl.removeAttribute("aria-modal");
  chatEl.inert = false;
  if (refocus) peopleOpenBtn.focus();
};

peopleOpenBtn.addEventListener("click", openPeople);
peopleCloseBtn.addEventListener("click", () => closePeople(true));
scrimEl.addEventListener("click", () => closePeople(true));
document.addEventListener("keydown", (event) => {
  // An open dialog closes itself, and only itself.
  if (event.key !== "Escape" || createDialog.open) return;
  closePeople(true);
  closeChannels(true);
});

wide.addEventListener("change", () => closePeople(false));

wide.addEventListener("change", placeAccount);

/**
 * The left edge of a menu opening beside a rail button: to its right, or as
 * far right as a narrow window lets a menu of the stylesheet's width fit. A
 * popover about to open has no width to measure yet.
 */
const besideRail = (anchor: DOMRect, width: number): number => {
  const viewport = document.documentElement.clientWidth;
  return Math.max(
    8,
    Math.min(anchor.right + 8, viewport - Math.min(width, viewport - 16) - 8),
  );
};

/** The widths `.menu` and `.stats-menu` give a menu, at most. */
const MENU_WIDTH = 320;
const STATS_MENU_WIDTH = 420;

/** Beside the account button, to its right and bottom-aligned with it. */
const placeMenu = () => {
  const anchor = accountBtn.getBoundingClientRect();
  const viewport = document.documentElement;
  menuEl.style.top = "auto";
  menuEl.style.right = "auto";
  menuEl.style.left = `${besideRail(anchor, MENU_WIDTH)}px`;
  menuEl.style.bottom = `${viewport.clientHeight - anchor.bottom}px`;
};

menuEl.addEventListener("beforetoggle", (event) => {
  if ((event as ToggleEvent).newState === "open") {
    placeMenu();
    void refreshDevice();
  }
});
menuEl.addEventListener("toggle", (event) => {
  const open = (event as ToggleEvent).newState === "open";
  accountBtn.classList.toggle("open", open);
  if (open && finePointer.matches) nameEl.focus();
});
window.addEventListener("resize", () => {
  if (menuOpen()) placeMenu();
});

/** A rail popover opens to the right of its button, top-aligned with it. */
const railPopover = (
  menu: HTMLElement,
  button: HTMLButtonElement,
  width: number,
  onToggle: (open: boolean) => void,
) => {
  menu.addEventListener("beforetoggle", (event) => {
    if ((event as ToggleEvent).newState !== "open") return;
    const anchor = button.getBoundingClientRect();
    menu.style.left = `${besideRail(anchor, width)}px`;
    menu.style.top = `${anchor.top}px`;
  });
  menu.addEventListener("toggle", (event) => {
    const open = (event as ToggleEvent).newState === "open";
    button.classList.toggle("open", open);
    onToggle(open);
  });
};
railPopover(notifyMenu, railNotifyBtn, MENU_WIDTH, (open) => {
  if (open) void refreshDevice();
});
railPopover(statsMenu, railStatsBtn, STATS_MENU_WIDTH, showStats);

// The rail's buttons open their menus on a tap too; each still names its
// menu with popovertarget, which keeps a tap on it from light-dismissing it.
for (const [button, menu] of [
  [railNotifyBtn, notifyMenu],
  [railStatsBtn, statsMenu],
  [accountBtn, menuEl],
  [channelMenuBtn, channelMenu],
] as const) {
  onTap(button, () => menu.togglePopover());
}

client.subscribe(render);

/** A reply the service worker could not send lands in the composer. */
const takeDraft = () => {
  const url = new URL(location.href);
  const draft = url.searchParams.get(DRAFT_PARAM);
  if (draft === null) return;
  url.searchParams.delete(DRAFT_PARAM);
  history.replaceState(null, "", url);
  putDraft(draft);
};

/** Puts a reply that could not be sent in the composer, after anything typed there. */
const putDraft = (draft: string) => {
  const typed = textEl.value.trimEnd();
  textEl.value = typed === "" ? draft : `${typed}\n${draft}`;
  fitText();
  render();
  showStatus(
    "Your reply could not be sent from the notification: send it here.",
  );
};

/** A notification clicked while this page is open shows its channel here. */
if (canUseOwnServiceWorker) {
  navigator.serviceWorker.addEventListener("message", (event) => {
    const request = event.data as OpenChannelRequest | null;
    if (request?.type !== "open-channel" || !/^\d+$/.test(request.channel)) {
      return;
    }
    openChannel(BigInt(request.channel));
    closeChannels(false);
    closePeople(false);
    if (request.draft !== null) putDraft(request.draft);
  });
}

/** Records the colour scheme for the service worker's avatars. */
const darkScheme = window.matchMedia("(prefers-color-scheme: dark)");
const recordScheme = () => {
  void caches
    .open(SCHEME_CACHE)
    .then((cache) =>
      cache.put(
        SCHEME_KEY,
        new Response(darkScheme.matches ? "dark" : "light"),
      ),
    )
    .catch(() => undefined);
};
darkScheme.addEventListener("change", recordScheme);

/** Records the configuration for the service worker, which cannot read the cookie. */
const recordConfig = () =>
  caches
    .open(CONFIG_CACHE)
    .then((cache) =>
      cache.put(CONFIG_KEY, new Response(JSON.stringify(appConfig))),
    )
    .catch(() => undefined);

const start = async () => {
  // Before the worker can run: it reaches the canister and signs in with
  // what this records.
  await recordConfig();
  if (canUseOwnServiceWorker) {
    navigator.serviceWorker
      .register("/sw.js")
      .catch((error: unknown) =>
        showStatus(
          `Notifications on this device are unavailable (${describe(error)}).`,
        ),
      );
  }
  takeDraft();
  recordScheme();
  drawCached();
  render();
  fitText();
  fitToViewport();
  // The app icon's "New message" shortcut.
  if (
    new URLSearchParams(location.search).has("compose") &&
    client.isAuthenticated()
  ) {
    textEl.focus();
  }
  // Somebody still signed in from an earlier visit arrives as on a sign-in,
  // which puts them in the main channel if this is their first. The channels
  // are read meanwhile rather than after: arriving again changes nothing, and
  // the update call would hold up the first live read by seconds.
  if (client.isAuthenticated()) {
    void write()
      .then((chat) => chat.arrive())
      .then(refresh)
      .catch((error) => showStatus(describe(error)));
    void refreshDevice();
  }
  await refresh();
  setInterval(() => void refresh(), POLL_MS);
  setInterval(reportLooking, LOOKING_MS);
  window.addEventListener("online", () => void refresh());
};

void start();
