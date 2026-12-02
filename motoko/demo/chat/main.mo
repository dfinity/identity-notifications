import List "mo:core/List";
import Map "mo:core/Map";
import Principal "mo:core/Principal";
import Text "mo:core/Text";
import Time "mo:core/Time";
import Notifications "../../src/lib";
import NotificationState "../../src/State";
import Types "../../src/Types";

/// A chat app, to show what using the library looks like from the outside:
/// one-to-one conversations and groups, and three calls into the library.
actor {

  // Without an enhanced-migration chain a stable field takes its initial
  // value here. An app with a chain declares it type-only and initialises it
  // there with `NotificationState.initState()`.
  let notificationState = NotificationState.initState();
  include Notifications<system>(notificationState, null);

  type Message = { from : Principal; text : Text; at : Time.Time };

  type Conversation = {
    id : Text;
    members : [Principal];
    messages : List.List<Message>;
  };

  let conversations = Map.empty<Text, Conversation>();
  let readUpTo = Map.empty<Principal, Map.Map<Text, Time.Time>>();
  let lookedAt = Map.empty<Principal, Map.Map<Text, Time.Time>>();

  /// Someone whose page reported this conversation this recently is looking
  /// at it, so a new message there needs no notification; other conversations
  /// still notify them. It covers the 5 second report interval, the time an
  /// update call takes to land, and one late or missed report.
  let lookingWindow : Time.Time = 10_000_000_000;

  /// One-to-one conversations are named by their two members, so both sides
  /// arrive at the same one.
  func directId(a : Principal, b : Principal) : Text {
    let x = a.toText();
    let y = b.toText();
    if (x < y) x # "|" # y else y # "|" # x
  };

  public shared ({ caller }) func createGroup(name : Text, members : [Principal]) : async Text {
    let id = "group:" # name;
    conversations.add(
      Text.compare,
      id,
      { id; members = withCaller(members, caller); messages = List.empty<Message>() }
    );
    id
  };

  public shared ({ caller }) func sendDirect(to : Principal, text : Text) : async () {
    let id = directId(caller, to);
    let conversation = switch (conversations.get(Text.compare, id)) {
      case (?existing) existing;
      case null {
        let fresh = { id; members = [caller, to]; messages = List.empty<Message>() };
        conversations.add(Text.compare, id, fresh);
        fresh
      }
    };
    post<system>(conversation, caller, text)
  };

  public shared ({ caller }) func sendToGroup(id : Text, text : Text) : async () {
    switch (conversations.get(Text.compare, id)) {
      case (?conversation) post<system>(conversation, caller, text);
      case null {}
    }
  };

  /// Everyone in the conversation except the sender hears about it, unless
  /// they are reading it right now.
  func post<system>(conversation : Conversation, from : Principal, text : Text) {
    let now = Time.now();
    conversation.messages.add({ from; text; at = now });

    for (member in conversation.members.values()) {
      if (member != from and not isLooking(member, conversation.id, now)) {
        notifications.send<system>(
          member,
          {
            title = title(conversation, from);
            body = ?text;
            url = ?("/c/" # conversation.id);
            key = ?conversation.id;
            urgency = null;
            expiresIn = null;
            delay = null;
            funnel = null;
            metadata = null
          }
        )
      }
    }
  };

  /// Read state is a marker: it moves forward as they read and back when they
  /// mark something unread again. The notification is stale only once nothing
  /// in the conversation is unread.
  public shared ({ caller }) func markRead(id : Text, upTo : Time.Time) : async () {
    let ?conversation = conversationOf(caller, id) else return;
    memberEntries(readUpTo, caller).add(Text.compare, id, upTo);

    switch (conversation.messages.last()) {
      case (?newest) if (upTo >= newest.at) notifications.dismiss(caller, id);
      case null {}
    }
  };

  /// The page calls this every 5 seconds while the conversation is open, the
  /// page is visible and focused, and there was real input in the last 60
  /// seconds, so the canister knows who is looking at which conversation.
  /// Focus alone would let a page nobody sits at silence every other device.
  public shared ({ caller }) func lookingAt(id : Text) : async () {
    let ?_ = conversationOf(caller, id) else return;
    memberEntries(lookedAt, caller).add(Text.compare, id, Time.now())
  };

  /// The conversation, where the caller is one of its members. Anyone can
  /// call, so a row per caller and conversation is kept only for a member.
  func conversationOf(caller : Principal, id : Text) : ?Conversation {
    let ?conversation = conversations.get(Text.compare, id) else return null;
    for (member in conversation.members.values()) {
      if (member == caller) return ?conversation
    };
    null
  };

  func isLooking(member : Principal, id : Text, now : Time.Time) : Bool {
    switch (lookedAt.get(Principal.compare, member)) {
      case (?mine) switch (mine.get(Text.compare, id)) {
        case (?at) now - at < lookingWindow;
        case null false
      };
      case null false
    }
  };

  func memberEntries(
    entries : Map.Map<Principal, Map.Map<Text, Time.Time>>,
    member : Principal
  ) : Map.Map<Text, Time.Time> {
    switch (entries.get(Principal.compare, member)) {
      case (?existing) existing;
      case null {
        let fresh = Map.empty<Text, Time.Time>();
        entries.add(Principal.compare, member, fresh);
        fresh
      }
    }
  };

  /// What the delivery dashboard reads: the hours and the funnels. The
  /// library's recent errors stay out, since they hold what users wrote.
  public query func deliveryMetrics() : async {
    hours : [Types.Bucket];
    funnels : [Types.Funnel]
  } {
    let { hours; funnels } = notifications.metrics();
    { hours; funnels }
  };

  func title(conversation : Conversation, from : Principal) : Text {
    if (conversation.members.size() > 2) {
      conversation.id # " · " # from.toText()
    } else {
      from.toText()
    }
  };

  func withCaller(members : [Principal], caller : Principal) : [Principal] {
    for (member in members.values()) {
      if (member == caller) return members
    };
    let all = List.empty<Principal>();
    all.add(caller);
    for (member in members.values()) all.add(member);
    all.toArray()
  }
}
