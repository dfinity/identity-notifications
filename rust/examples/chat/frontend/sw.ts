/// <reference lib="webworker" />

// The service worker: it shows this app's notifications, with its own icon and
// a reply field, and sends a reply as the signed-in user.

import { AuthClient, type PushNotificationData } from "@icp-sdk/auth/client";
import { Principal } from "@icp-sdk/core/principal";
import {
  avatarColours,
  hueOf,
  initialsOf,
  SCHEME_CACHE,
  SCHEME_KEY,
} from "./avatar";
import {
  actorFor,
  authClientOptions,
  channelAt,
  type ChannelId,
  DRAFT_PARAM,
  type IdentityProvider,
  PROVIDER_CACHE,
  PROVIDER_KEY,
} from "./canister";

declare const self: ServiceWorkerGlobalScope;

/** A text action on a notification, which the worker types do not describe. */
interface ReplyAction {
  action: string;
  title: string;
  type: "text";
  placeholder: string;
}

/** `reply` carries what was typed into a text action. */
type NotificationReplyEvent = NotificationEvent & { reply?: string | null };

const REPLY = "reply";

/** How many of your own replies a notification shows under the message. */
const MAX_REPLIES_SHOWN = 3;

const REPLY_ACTION: ReplyAction = {
  action: REPLY,
  type: "text",
  title: "Reply",
  placeholder: "Reply",
};

/**
 * Shows a replied notification again, quietly, with the reply under the
 * message: Android marks it as sending until the app updates it, and the
 * update replaces Android's own line for the reply.
 */
const showReplied = async (notification: Notification, text: string) => {
  const [message, ...replies] = notification.body.split("\nYou: ");
  // The message and the last few replies, so a notification answered again
  // and again does not keep growing.
  const kept = [...replies, text].slice(-MAX_REPLIES_SHOWN);
  await self.registration.showNotification(notification.title, {
    body: [message, ...kept].join("\nYou: "),
    tag: notification.tag,
    data: notification.data,
    icon: notification.icon,
    badge: notification.badge,
    silent: true,
    actions: [REPLY_ACTION],
  } as NotificationOptions);
};

/**
 * Signs in at the Internet Identity the page recorded, from the cookie the
 * canister serves it with; mainnet's where it recorded none. Made once.
 */
let client: Promise<AuthClient> | undefined;
const authClient = (): Promise<AuthClient> =>
  (client ??= caches
    .open(PROVIDER_CACHE)
    .then((cache) => cache.match(PROVIDER_KEY))
    .then((recorded) => recorded?.json() as Promise<IdentityProvider | null>)
    .catch(() => null)
    .then(
      (provider) => new AuthClient(authClientOptions(provider ?? undefined)),
    ));

const canisterId = (): Principal =>
  Principal.fromText(
    import.meta.env.VITE_CANISTER_ID ?? self.location.hostname.split(".")[0]!,
  );

self.addEventListener("install", () => {
  void self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  event.waitUntil(self.clients.claim());
});

/** The page and its hashed assets, so the installed app opens without a network. */
const SHELL_CACHE = "shell";

const keep = async (request: Request | string, response: Response) => {
  if (response.ok)
    await (await caches.open(SHELL_CACHE)).put(request, response);
};

self.addEventListener("fetch", (event) => {
  const { request } = event;
  const url = new URL(request.url);
  // Canister calls and everything else go to the network untouched.
  if (request.method !== "GET" || url.origin !== self.location.origin) return;
  if (request.mode === "navigate") {
    // Network first, so a deploy is never hidden behind the cached page.
    event.respondWith(
      fetch(request)
        .then((response) => {
          event.waitUntil(keep("/index.html", response.clone()));
          return response;
        })
        .catch(
          async () => (await caches.match("/index.html")) ?? Response.error(),
        ),
    );
  } else if (url.pathname.startsWith("/assets/")) {
    event.respondWith(
      caches.match(request).then(
        (cached) =>
          cached ??
          fetch(request).then((response) => {
            event.waitUntil(keep(request, response.clone()));
            return response;
          }),
      ),
    );
  }
});

/** Who wrote the message, which the canister sends as the `sender` of the notification's metadata. */
const senderOf = (data: PushNotificationData): Principal | undefined => {
  const sender = data.metadata?.sender;
  if (typeof sender !== "string") return undefined;
  try {
    return Principal.fromText(sender);
  } catch {
    return undefined;
  }
};

/** The writer's claimed name, the metadata's `name`, where they have one. */
const nameOf = (data: PushNotificationData): string | undefined => {
  const name = data.metadata?.name;
  return typeof name === "string" ? name : undefined;
};

/**
 * The sender's avatar as the page draws it: their initials on their hue, in
 * the colour scheme the page last recorded. As
 * a data URL, since a notification's icon is a URL. Without one, Chrome on
 * Android draws a letter tile of the site's host instead.
 */
const avatarIcon = async (
  sender: Principal,
  name: string | undefined,
): Promise<string> => {
  const size = 192;
  const canvas = new OffscreenCanvas(size, size);
  const context = canvas.getContext("2d")!;
  const scheme = await caches
    .open(SCHEME_CACHE)
    .then((cache) => cache.match(SCHEME_KEY))
    .then((answer) => answer?.text());
  const colours = avatarColours(hueOf(sender), scheme === "dark");
  context.fillStyle = colours.background;
  context.beginPath();
  context.arc(size / 2, size / 2, size / 2, 0, Math.PI * 2);
  context.fill();
  context.fillStyle = colours.text;
  context.font = `600 ${size * 0.4}px system-ui, sans-serif`;
  context.textAlign = "center";
  context.textBaseline = "middle";
  context.fillText(initialsOf(sender, name), size / 2, size / 2 + size * 0.02);
  const blob = await canvas.convertToBlob({ type: "image/png" });
  const bytes = new Uint8Array(await blob.arrayBuffer());
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return `data:image/png;base64,${btoa(binary)}`;
};

self.addEventListener("push", (event) => {
  event.waitUntil(
    (async () => {
      const payload = await (
        await authClient()
      ).fetchNotificationPayload(event);
      const data = payload.options.data as PushNotificationData;
      // Dismissed or expired: nothing to show.
      if (!data.show) return;
      const { title, options } = payload;
      const sender = senderOf(data);
      const icon =
        sender === undefined
          ? undefined
          : await avatarIcon(sender, nameOf(data)).catch(() => undefined);
      // A dot on the installed app's icon until the app sets the exact count.
      await (
        self.navigator as WorkerNavigator & {
          setAppBadge?: () => Promise<void>;
        }
      )
        .setAppBadge?.()
        .catch(() => undefined);
      await self.registration.showNotification(title, {
        ...options,
        ...(icon === undefined ? {} : { icon }),
        badge: "/icons/badge-96.png",
        actions: [REPLY_ACTION],
      } as NotificationOptions);
    })(),
  );
});

/** Focuses an open tab of the app, or opens one, at `url`. */
const openApp = async (url: string) => {
  const [tab] = await self.clients.matchAll({ type: "window" });
  if (tab === undefined) {
    await self.clients.openWindow(url);
    return;
  }
  await tab.focus();
  // Navigating reloads the page, which would lose a half-typed message.
  if (tab.url !== url) await tab.navigate(url);
};

/**
 * The channel a notification is about: the metadata's `channel`, or else the
 * one its link opens.
 */
const channelOf = (notification: Notification, url: string): ChannelId => {
  const data = notification.data as PushNotificationData | null;
  const channel = data?.metadata?.channel;
  if (typeof channel === "string" && /^\d+$/.test(channel)) {
    return BigInt(channel);
  }
  return channelAt(new URL(url).pathname);
};

/** Sends the reply as the signed-in user, and marks the channel read. */
const sendReply = async (channel: ChannelId, text: string) => {
  const identity = await (await authClient()).getIdentity();
  const chat = await actorFor(canisterId(), identity);
  await chat.send(channel, text);
  await chat.mark_read(channel, []);
};

self.addEventListener("notificationclick", (event: NotificationReplyEvent) => {
  // First, so a worker stopped early still counts the open.
  const opened = authClient()
    .then((signed) => signed.markNotificationOpened(event))
    .catch(() => undefined);
  event.waitUntil(
    (async () => {
      const url =
        (event.notification.data as { url?: string } | null)?.url ??
        self.registration.scope;
      const text = event.reply?.trim() ?? "";
      if (event.action === REPLY && text !== "") {
        // Where the reply cannot be sent, the app opens with it in the
        // composer, so it is not lost.
        await sendReply(channelOf(event.notification, url), text).then(
          () => showReplied(event.notification, text),
          async () => {
            event.notification.close();
            const draft = new URL(url);
            draft.searchParams.set(DRAFT_PARAM, text);
            await openApp(draft.href);
          },
        );
      } else {
        event.notification.close();
        await openApp(url);
      }
      await opened;
    })(),
  );
});

self.addEventListener("pushsubscriptionchange", (event) => {
  (event as ExtendableEvent).waitUntil(
    authClient().then((signed) =>
      signed.subscribeToNotifications({ interactive: false }),
    ),
  );
});
