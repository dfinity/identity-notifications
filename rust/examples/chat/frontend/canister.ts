// What the page and the service worker share: where the app's configuration
// comes from, this app's canister and its interface, and where a channel opens.

import type { AuthClientCreateOptions } from "@icp-sdk/auth/client";
import { Actor, HttpAgent, type Identity } from "@icp-sdk/core/agent";
import { safeGetCanisterEnv } from "@icp-sdk/core/agent/canister-env";
import { IDL } from "@icp-sdk/core/candid";
import { Principal } from "@icp-sdk/core/principal";

// ===== Configuration =====

/** The Internet Identity to sign in with: its canister, and where a sign-in is rendered. */
export interface IdentityProvider {
  canisterId: string;
  authorizeUrl: string;
}

/** Where the auth client signs in when it is not told otherwise. */
export const MAINNET_II_CANISTER_ID = "rdmx6-jaaaa-aaaaa-aaadq-cai";

/**
 * What the page and its worker are configured with: the canister and the
 * network's root key, as the canister names them in the `ic_env` cookie it
 * serves the page with, and the Internet Identity its `PUBLIC_II_*`
 * variables name. Nothing is set at build time.
 */
export interface AppConfig {
  /** This app's canister, as text; none where the page was not told. */
  canisterId: string | null;
  /** The network's root key, as hex; none where it has to be fetched. */
  rootKey: string | null;
  /** None for mainnet's. */
  identityProvider: IdentityProvider | null;
}

/** The cookie's variables the page reads, as `icp.yaml` and icp-cli name them. */
interface AppEnv {
  readonly "PUBLIC_CANISTER_ID:notification_chat"?: string;
  readonly PUBLIC_II_CANISTER_ID?: string;
  readonly PUBLIC_II_AUTHORIZE_URL?: string;
}

const hex = (bytes: Uint8Array): string =>
  Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");

/**
 * The configuration in the `ic_env` cookie. The dev server serves no cookie:
 * there the canister comes from `?canisterId=`, the root key is fetched, and
 * the page signs in at mainnet's Internet Identity.
 */
export const configFromCookie = (): AppConfig => {
  const env = safeGetCanisterEnv<AppEnv>();
  const canisterId =
    env?.["PUBLIC_CANISTER_ID:notification_chat"] ??
    new URLSearchParams(location.search).get("canisterId");
  const iiCanisterId = env?.PUBLIC_II_CANISTER_ID;
  const authorizeUrl = env?.PUBLIC_II_AUTHORIZE_URL;
  return {
    canisterId,
    rootKey: env === undefined ? null : hex(env.IC_ROOT_KEY),
    identityProvider:
      iiCanisterId === undefined || authorizeUrl === undefined
        ? null
        : { canisterId: iiCanisterId, authorizeUrl },
  };
};

/**
 * Where the page records its configuration for its service worker, which
 * cannot read cookies: a cache entry holding it as JSON.
 */
export const CONFIG_CACHE = "config";
export const CONFIG_KEY = "/__config";

const bytesOf = (text: string): Uint8Array =>
  Uint8Array.from(text.match(/../g) ?? [], (pair) => parseInt(pair, 16));

/** How an agent trusts the network: the root key given, or fetched without one. */
const rootKeyOptions = (config: AppConfig) =>
  config.rootKey === null
    ? { shouldFetchRootKey: true }
    : { rootKey: bytesOf(config.rootKey) };

/** This app's canister, or why there is none. */
export const canisterOf = (config: AppConfig): Principal => {
  if (config.canisterId === null) {
    throw new Error(
      "Which canister? Open the page from it, or pass ?canisterId=<id>.",
    );
  }
  return Principal.fromText(config.canisterId);
};

// ===== The canister's interface =====

/** A channel's id; the main channel's is zero. */
export type ChannelId = bigint;

export const MAIN: ChannelId = 0n;

export interface Member {
  who: Principal;
  joined_at: bigint;
}

export interface Message {
  /** Its place in the channel: read positions are kept in these. */
  seq: bigint;
  from: Principal;
  at: bigint;
  text: string;
}

/** A channel as the list of channels shows it, for the caller. */
export interface ChannelSummary {
  id: ChannelId;
  name: string;
  created_at: bigint;
  /** When the channel is deleted; none for the main channel. */
  expires_at: [] | [bigint];
  member_count: bigint;
  /** The newest message's number; zero for none yet. */
  newest_seq: bigint;
  is_member: boolean;
  /** Messages from others after the caller's read position. */
  unread: bigint;
}

/** One channel, whole. */
export interface ChannelView {
  id: ChannelId;
  name: string;
  created_at: bigint;
  expires_at: [] | [bigint];
  members: Member[];
  messages: Message[];
  /** The claimed names of the members and of whoever wrote a message. */
  names: [Principal, string][];
  /** The number of the newest message the caller has read; zero for none. */
  read_up_to: bigint;
}

export interface Counts {
  queued: bigint;
  accepted: bigint;
  received: bigint;
  opened: bigint;
  dropped: bigint;
  deferred: bigint;
  paused: bigint;
}

export interface NotificationStats {
  /** Each hour's counts, and how often each kind of error happened in it. */
  hours: {
    start: bigint;
    counts: Counts;
    errors: [Record<string, null>, bigint][];
  }[];
  funnels: { name: string; counts: Counts }[];
  backlog: bigint;
  misconfigured: [] | [{ why: Record<string, null>; since: bigint }];
}

/** What the canister's notification library is configured with. */
export interface NotificationConfig {
  origin: [] | [string];
  sender: [] | [Principal];
}

export interface ChatService {
  /** On every sign-in: the first one joins the main channel. */
  arrive: () => Promise<void>;
  /** Once notifications are turned on: the caller can be reached again. */
  resume_notifications: () => Promise<void>;
  /** Leaves every channel, on sign-out. */
  leave_all: () => Promise<void>;
  /** Returns the new channel's id. */
  create_channel: (name: string) => Promise<ChannelId>;
  join: (channel: ChannelId) => Promise<void>;
  leave: (channel: ChannelId) => Promise<void>;
  send: (channel: ChannelId, text: string) => Promise<void>;
  /**
   * Read up to the message with this number, or up to the newest where
   * absent. The notification is dismissed unless a newer message from
   * someone else came in.
   */
  mark_read: (channel: ChannelId, upTo: [] | [bigint]) => Promise<void>;
  /** This page shows the channel: a new message there notifies only later. */
  looking_at: (channel: ChannelId) => Promise<void>;
  /** Returns the name given, which is the one asked for unless taken. */
  claim_name: (wanted: string) => Promise<string>;
  channels: () => Promise<ChannelSummary[]>;
  channel: (id: ChannelId) => Promise<[] | [ChannelView]>;
  notification_stats: () => Promise<NotificationStats>;
  notification_config: () => Promise<NotificationConfig>;
}

const MemberType = IDL.Record({ who: IDL.Principal, joined_at: IDL.Nat64 });
const MessageType = IDL.Record({
  seq: IDL.Nat64,
  from: IDL.Principal,
  at: IDL.Nat64,
  text: IDL.Text,
});

export const ChannelSummaryType = IDL.Record({
  id: IDL.Nat64,
  name: IDL.Text,
  created_at: IDL.Nat64,
  expires_at: IDL.Opt(IDL.Nat64),
  member_count: IDL.Nat64,
  newest_seq: IDL.Nat64,
  is_member: IDL.Bool,
  unread: IDL.Nat64,
});

export const ChannelViewType = IDL.Record({
  id: IDL.Nat64,
  name: IDL.Text,
  created_at: IDL.Nat64,
  expires_at: IDL.Opt(IDL.Nat64),
  members: IDL.Vec(MemberType),
  messages: IDL.Vec(MessageType),
  names: IDL.Vec(IDL.Tuple(IDL.Principal, IDL.Text)),
  read_up_to: IDL.Nat64,
});

export const idlFactory: IDL.InterfaceFactory = ({ IDL }) => {
  const Counts = IDL.Record({
    queued: IDL.Nat64,
    accepted: IDL.Nat64,
    received: IDL.Nat64,
    opened: IDL.Nat64,
    dropped: IDL.Nat64,
    deferred: IDL.Nat64,
    paused: IDL.Nat64,
  });
  const ErrorKind = IDL.Variant({
    AnonymousRecipient: IDL.Null,
    BatchTooLarge: IDL.Null,
    BodyCharacters: IDL.Null,
    BodyTooLong: IDL.Null,
    CallFailed: IDL.Null,
    DelayTooLong: IDL.Null,
    Evicted: IDL.Null,
    ExpiredUnseen: IDL.Null,
    ExpiredUnsent: IDL.Null,
    ExpiryTooFar: IDL.Null,
    ExpiryTooSoon: IDL.Null,
    FunnelInvalid: IDL.Null,
    InternalCanisterError: IDL.Null,
    MetadataTooDeep: IDL.Null,
    NoChannel: IDL.Null,
    NoSuchRecipient: IDL.Null,
    NotAuthorizedSender: IDL.Null,
    NotListedFrontend: IDL.Null,
    OriginUnset: IDL.Null,
    OverCapacity: IDL.Null,
    SenderUnset: IDL.Null,
    TitleCharacters: IDL.Null,
    TitleEmpty: IDL.Null,
    TitleTooLong: IDL.Null,
    UrlInvalid: IDL.Null,
    UrlTooLong: IDL.Null,
  });
  const NotificationStats = IDL.Record({
    hours: IDL.Vec(
      IDL.Record({
        start: IDL.Nat64,
        counts: Counts,
        errors: IDL.Vec(IDL.Tuple(ErrorKind, IDL.Nat64)),
      }),
    ),
    funnels: IDL.Vec(IDL.Record({ name: IDL.Text, counts: Counts })),
    backlog: IDL.Nat64,
    misconfigured: IDL.Opt(
      IDL.Record({
        why: IDL.Variant({
          Origin: IDL.Null,
          Sender: IDL.Null,
          NotListedFrontend: IDL.Null,
          NotAuthorizedSender: IDL.Null,
        }),
        since: IDL.Nat64,
      }),
    ),
  });
  return IDL.Service({
    arrive: IDL.Func([], [], []),
    resume_notifications: IDL.Func([], [], []),
    leave_all: IDL.Func([], [], []),
    create_channel: IDL.Func([IDL.Text], [IDL.Nat64], []),
    join: IDL.Func([IDL.Nat64], [], []),
    leave: IDL.Func([IDL.Nat64], [], []),
    send: IDL.Func([IDL.Nat64, IDL.Text], [], []),
    mark_read: IDL.Func([IDL.Nat64, IDL.Opt(IDL.Nat64)], [], []),
    looking_at: IDL.Func([IDL.Nat64], [], []),
    claim_name: IDL.Func([IDL.Text], [IDL.Text], []),
    channels: IDL.Func([], [IDL.Vec(ChannelSummaryType)], ["query"]),
    channel: IDL.Func([IDL.Nat64], [IDL.Opt(ChannelViewType)], ["query"]),
    notification_stats: IDL.Func([], [NotificationStats], ["query"]),
    notification_config: IDL.Func(
      [],
      [
        IDL.Record({
          origin: IDL.Opt(IDL.Text),
          sender: IDL.Opt(IDL.Principal),
        }),
      ],
      ["query"],
    ),
  });
};

export const actorFor = async (
  config: AppConfig,
  identity?: Identity,
): Promise<ChatService> => {
  const agent = await HttpAgent.create({
    host: location.origin,
    identity,
    ...rootKeyOptions(config),
  });
  return Actor.createActor<ChatService>(idlFactory, {
    agent,
    canisterId: canisterOf(config),
  });
};

/**
 * The page and its service worker sign in alike, so they share a session.
 * Without a provider, the auth client signs in at mainnet's.
 */
export const authClientOptions = (
  config: AppConfig,
): AuthClientCreateOptions => ({
  ...(config.identityProvider === null
    ? {}
    : { identityProvider: config.identityProvider }),
  agentOptions: { host: location.origin, ...rootKeyOptions(config) },
});

/** A reply the service worker could not send, for the page's composer. */
export const DRAFT_PARAM = "draft";

/**
 * What the service worker asks an open page to do when a notification is
 * clicked: show the channel in place, without a reload that would lose what
 * is being typed, with the reply it could not send, if any.
 */
export interface OpenChannelRequest {
  type: "open-channel";
  channel: string;
  draft: string | null;
}

/** Where a channel opens: the main channel at the root, others under `/c/`. */
export const channelPath = (id: ChannelId): string =>
  id === MAIN ? "/" : `/c/${id}`;

/** The channel a path opens; the main channel for any other path. */
export const channelAt = (path: string): ChannelId => {
  const match = /^\/c\/(\d+)\/?$/.exec(path);
  return match?.[1] === undefined ? MAIN : BigInt(match[1]);
};
