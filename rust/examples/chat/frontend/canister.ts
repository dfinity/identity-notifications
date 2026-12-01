// What the page and the service worker share: which Internet Identity to sign
// in with, this app's canister, and its interface.

import type { AuthClientCreateOptions } from "@icp-sdk/auth/client";
import { Actor, HttpAgent, type Identity } from "@icp-sdk/core/agent";
import { IDL } from "@icp-sdk/core/candid";
import type { Principal } from "@icp-sdk/core/principal";

// ===== Configuration =====

export const II_URL = import.meta.env.VITE_II_URL ?? "https://id.ai/authorize";
export const II_CANISTER_ID =
  import.meta.env.VITE_II_CANISTER_ID ?? "rdmx6-jaaaa-aaaaa-aaadq-cai";

const isLocalHost = (): boolean =>
  location.hostname === "localhost" ||
  location.hostname === "127.0.0.1" ||
  location.hostname.endsWith(".localhost");

/** Off mainnet the root key has to be fetched, or every certificate fails. */
const fetchRootKey =
  import.meta.env.VITE_FETCH_ROOT_KEY === undefined
    ? isLocalHost()
    : import.meta.env.VITE_FETCH_ROOT_KEY === "1";

// ===== The canister's interface =====

export interface Member {
  who: Principal;
  joined_at: bigint;
}

export interface Message {
  from: Principal;
  at: bigint;
  text: string;
}

export interface Room {
  members: Member[];
  messages: Message[];
  /** The claimed names of the members and of whoever wrote a message. */
  names: [Principal, string][];
}

export interface Counts {
  queued: bigint;
  accepted: bigint;
  received: bigint;
  opened: bigint;
  dropped: bigint;
  deferred: bigint;
}

export interface Metrics {
  hours: { start: bigint; counts: Counts }[];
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
  join: () => Promise<void>;
  leave: () => Promise<void>;
  send: (text: string) => Promise<void>;
  /**
   * Read up to the message at this time, or up to now where absent. The
   * notification is dismissed unless a newer message from someone else came in.
   */
  mark_read: (upTo: [] | [bigint]) => Promise<void>;
  /** The time of the newest message the caller has read; zero for none. */
  read_up_to: () => Promise<bigint>;
  /** Returns the name given, which is the one asked for unless taken. */
  claim_name: (wanted: string) => Promise<string>;
  room: () => Promise<Room>;
  notification_metrics: () => Promise<Metrics>;
  notification_config: () => Promise<NotificationConfig>;
}

/** The room as `room` answers it, which the page also keeps between visits. */
export const RoomType = IDL.Record({
  members: IDL.Vec(IDL.Record({ who: IDL.Principal, joined_at: IDL.Nat64 })),
  messages: IDL.Vec(
    IDL.Record({ from: IDL.Principal, at: IDL.Nat64, text: IDL.Text }),
  ),
  names: IDL.Vec(IDL.Tuple(IDL.Principal, IDL.Text)),
});

export const idlFactory: IDL.InterfaceFactory = ({ IDL }) => {
  const Counts = IDL.Record({
    queued: IDL.Nat64,
    accepted: IDL.Nat64,
    received: IDL.Nat64,
    opened: IDL.Nat64,
    dropped: IDL.Nat64,
    deferred: IDL.Nat64,
  });
  const Metrics = IDL.Record({
    hours: IDL.Vec(IDL.Record({ start: IDL.Nat64, counts: Counts })),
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
    join: IDL.Func([], [], []),
    leave: IDL.Func([], [], []),
    send: IDL.Func([IDL.Text], [], []),
    mark_read: IDL.Func([IDL.Opt(IDL.Nat64)], [], []),
    read_up_to: IDL.Func([], [IDL.Nat64], ["query"]),
    claim_name: IDL.Func([IDL.Text], [IDL.Text], []),
    room: IDL.Func([], [RoomType], ["query"]),
    notification_metrics: IDL.Func([], [Metrics], ["query"]),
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
  canisterId: Principal,
  identity?: Identity,
): Promise<ChatService> => {
  const agent = await HttpAgent.create({
    host: location.origin,
    identity,
    shouldFetchRootKey: fetchRootKey,
  });
  return Actor.createActor<ChatService>(idlFactory, {
    agent,
    canisterId,
  });
};

/** The page and its service worker sign in alike, so they share a session. */
export const authClientOptions: AuthClientCreateOptions = {
  identityProvider: { authorizeUrl: II_URL, canisterId: II_CANISTER_ID },
  agentOptions: { host: location.origin, shouldFetchRootKey: fetchRootKey },
};

/** A reply the service worker could not send, for the page's composer. */
export const DRAFT_PARAM = "draft";
