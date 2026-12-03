import Char "mo:core/Char";
import Iter "mo:core/Iter";
import List "mo:core/List";
import Nat "mo:core/Nat";
import Nat8 "mo:core/Nat8";
import Nat32 "mo:core/Nat32";
import Text "mo:core/Text";
import Time "mo:core/Time";
import Types "../Types";

/// What `send` makes of the notification it is given: every field checked,
/// what does not fit fixed, and what was fixed named, so the notification goes
/// out and the app can see what was wrong with it.
///
/// Lengths are in Unicode scalar values, as the Rust crate counts them, and a
/// cut lands on one.
module {

  public let TITLE_LIMIT : Nat = 128;
  public let BODY_LIMIT : Nat = 1024;
  public let URL_LIMIT : Nat = 2048;
  public let FUNNEL_LIMIT : Nat = 64;

  /// Internet Identity's own default, mirrored so the outbox orders and
  /// expires notifications by the window they actually have.
  public let DEFAULT_LIFETIME : Nat = 3_600_000_000_000;

  /// The shortest a notification is kept, so one asked to expire at once still
  /// has time to arrive.
  public let SHORTEST_LIFETIME : Nat = 300_000_000_000;

  /// The longest Internet Identity keeps a notification.
  public let LONGEST_LIFETIME : Nat = 86_400_000_000_000;

  /// The longest a notification is held before it goes out.
  public let LONGEST_DELAY : Nat = 3_600_000_000_000;

  /// How deep a notification's `metadata` may nest: a value in the map is one
  /// level, and each `#Array` or `#Map` it holds adds one. Eight levels hold
  /// more structure than a service worker's data for one notification needs,
  /// and keep the recursion that measures a value shallow, so no metadata an
  /// app passes can exhaust the stack of the call that sends it.
  public let METADATA_DEPTH_LIMIT : Nat = 8;

  /// Something `normalize` fixed, or dropped because it could not.
  public type Issue = {
    kind : Types.ErrorKind;
    field : Text;
    /// The value as the app gave it.
    value : ?Text;
    detail : Text
  };

  /// A notification as it is sent: every field within its limits, its url in
  /// the form it is stored in, how long it lives and how long it is held
  /// first, in nanoseconds.
  public type Normalized = {
    notification : Types.Notification;
    lifetime : Nat;
    delay : Nat;
    issues : [Issue]
  };

  /// Checks and fixes every field. `origin` is `notification_origin`, the
  /// frontend whose absolute urls are kept as paths; empty where it is unset.
  public func normalize(notification : Types.Notification, origin : Text) : Normalized {
    let issues = List.empty<Issue>();

    let title = titleText(notification.title, issues);
    let body = switch (notification.body) {
      case (?given) ?bodyText(given, issues);
      case null null
    };
    let url = switch (notification.url) {
      case (?given) pathOrUrl(given, origin, issues);
      case null null
    };
    let funnel = switch (notification.funnel) {
      case (?given) funnelName(given, issues);
      case null null
    };
    let metadata = switch (notification.metadata) {
      case (?given) {
        if (fitsDepth(given, METADATA_DEPTH_LIMIT)) ?given else {
          issues.add({
            kind = #metadataTooDeep;
            field = "metadata";
            value = null;
            detail = "nested more than " # METADATA_DEPTH_LIMIT.toText() # " deep, dropped"
          });
          null
        }
      };
      case null null
    };
    let lifetime = lifetimeOf(notification.expiresIn, issues);
    let delay = switch (notification.delay) {
      case (?given) delayOf(given, issues);
      case null 0
    };

    {
      notification = {
        title;
        body;
        url;
        key = notification.key;
        urgency = notification.urgency;
        expiresIn = ?#nanoseconds(lifetime);
        delay = switch (notification.delay) {
          case (?_) ?#nanoseconds(delay);
          case null null
        };
        funnel;
        metadata
      };
      lifetime;
      delay;
      issues = issues.toArray()
    }
  };

  /// The funnel `send` counts a notification labelled `name` in, so
  /// forgetting the name an app sent finds the row it was counted in.
  public func funnel(name : Text) : ?Text = funnelName(name, List.empty<Issue>());

  /// A stored path joined to `origin`, the frontend it is on.
  public func absolute(origin : Text, path : Text) : Text = origin.trimEnd(#char '/') # path;

  /// A C0 or C1 control character, as Rust's `char::is_control` has it.
  func isControl(character : Char) : Bool {
    let code = character.toNat32();
    code < 0x20 or (code >= 0x7F and code <= 0x9F)
  };

  /// Unicode's own line and paragraph breaks, U+2028 and U+2029, which a
  /// title makes spaces and a body makes `\n`.
  func isLineSeparator(character : Char) : Bool {
    let code = character.toNat32();
    code == 0x2028 or code == 0x2029
  };

  /// A bidi override or isolate, which can make the text around it read in an
  /// order other than the one it is stored in.
  func isBidiControl(character : Char) : Bool {
    let code = character.toNat32();
    (code >= 0x202A and code <= 0x202E) or (code >= 0x2066 and code <= 0x2069)
  };

  func titleText(given : Text, issues : List.List<Issue>) : Text {
    var text = "";
    var isChanged = false;
    var afterReturn = false;
    for (character in given.chars()) {
      if (character == '\n' and afterReturn) {
        // The `\r` before it already made the space.
      } else if (character == '\r' or character == '\n' or character == '\t' or isLineSeparator(character)) {
        text #= " ";
        isChanged := true
      } else if (isControl(character) or isBidiControl(character)) {
        isChanged := true
      } else {
        text #= character.toText()
      };
      afterReturn := character == '\r'
    };

    if (isChanged) issues.add({
      kind = #titleCharacters;
      field = "title";
      value = ?given;
      detail = "line breaks and tabs made spaces, control and bidi characters removed"
    });
    let cutText = cut(text, TITLE_LIMIT, #titleTooLong, "title", given, issues);
    if (cutText.trim(#char ' ') == "") issues.add({
      kind = #titleEmpty;
      field = "title";
      value = ?given;
      detail = "empty, sent blank"
    });
    settled(cutText, given)
  };

  func bodyText(given : Text, issues : List.List<Issue>) : Text {
    let characters = given.chars().toArray();
    var text = "";
    var isChanged = false;
    var index = 0;
    while (index < characters.size()) {
      let character = characters[index];
      let isReturnBeforeNewline = character == '\r' and index + 1 < characters.size() and characters[index + 1] == '\n';
      if (isReturnBeforeNewline) {
        // The `\n` after it is the line break.
      } else if (character == '\n' or isLineSeparator(character)) {
        text #= "\n"
      } else if (isControl(character) or isBidiControl(character)) {
        isChanged := true
      } else {
        text #= character.toText()
      };
      index += 1
    };

    if (isChanged) issues.add({
      kind = #bodyCharacters;
      field = "body";
      value = ?given;
      detail = "control and bidi characters removed"
    });
    settled(cut(text, BODY_LIMIT, #bodyTooLong, "body", given, issues), given)
  };

  func funnelName(given : Text, issues : List.List<Issue>) : ?Text {
    var text = "";
    var hasControl = false;
    for (character in given.chars()) {
      if (isControl(character) or isBidiControl(character)) hasControl := true else text #= character.toText()
    };
    let problems = List.empty<Text>();
    if (hasControl) problems.add("control and bidi characters removed");
    let count = text.size();
    if (count > FUNNEL_LIMIT) {
      problems.add(count.toText() # " characters, cut to " # FUNNEL_LIMIT.toText());
      text := shortened(text, FUNNEL_LIMIT)
    };
    if (text == "") problems.add("empty, counted as no funnel");

    if (problems.size() > 0) issues.add({
      kind = #funnelInvalid;
      field = "funnel";
      value = ?given;
      detail = problems.values().join("; ")
    });
    if (text == "") null else ?settled(text, given)
  };

  /// The url as it is stored: a path on `origin`, or an absolute `https://`
  /// url elsewhere. `null` where nothing usable is left.
  func pathOrUrl(given : Text, origin : Text, issues : List.List<Issue>) : ?Text {
    let problems = List.empty<Text>();

    var url = "";
    var hasSpace = false;
    var hasControl = false;
    for (character in given.chars()) {
      if (isControl(character) or isBidiControl(character)) {
        hasControl := true
      } else if (character == ' ') {
        hasSpace := true;
        url #= "%20"
      } else if (character.toNat32() < 0x80) {
        url #= character.toText()
      } else {
        for (byte in character.toText().encodeUtf8().values()) url #= percent(byte)
      }
    };
    if (hasSpace) problems.add("spaces percent-encoded");
    if (hasControl) problems.add("control and bidi characters removed");

    let ownOrigin = origin.trimEnd(#char '/');
    let ownRest : ?Text = if (ownOrigin == "") null else switch (stripPrefixIgnoringCase(url, ownOrigin)) {
      case (?rest) if (rest == "" or startsWithAny(rest, ['/', '?', '#'])) ?rest else null;
      case null null
    };

    let stored : ?Text = switch ownRest {
      case (?rest) ?(if (rest.startsWith(#char '/')) rest else "/" # rest);
      case null {
        if (url.startsWith(#text "//") or url.startsWith(#text "/\\")) {
          problems.add("no scheme, dropped");
          null
        } else if (url.startsWith(#char '/')) {
          ?url
        } else switch (schemeOf(url)) {
          case (?(scheme, after)) {
            let hasHost = switch (after.stripStart(#text "//")) {
              case (?authority) authority != "" and not startsWithAny(authority, ['/', '?', '#', '\\']);
              case null false
            };
            if (lowercase(scheme) == "https" and hasHost) ?url else {
              problems.add("not a path or an https url, dropped");
              null
            }
          };
          case null {
            if (url == "") {
              problems.add("empty, dropped");
              null
            } else {
              problems.add("read as a path");
              ?("/" # url)
            }
          }
        }
      }
    };

    if (problems.size() > 0) issues.add({
      kind = #urlInvalid;
      field = "url";
      value = ?given;
      detail = problems.values().join("; ")
    });

    let ?kept = stored else return null;
    let count = kept.size();
    if (count > URL_LIMIT) {
      issues.add({
        kind = #urlTooLong;
        field = "url";
        value = ?given;
        detail = count.toText() # " characters, more than " # URL_LIMIT.toText() # ", dropped"
      });
      return null
    };
    ?settled(kept, given)
  };

  /// `built`, assembled a piece at a time, as the app's own `given` where
  /// nothing changed, and otherwise as flat text. Concatenation makes a rope of
  /// every piece, which the outbox would keep, holding more memory than the
  /// UTF-8 bytes the capacity ceiling counts.
  func settled(built : Text, given : Text) : Text {
    if (built == given) return given;
    switch (built.encodeUtf8().decodeUtf8()) {
      case (?flat) flat;
      case null built
    }
  };

  /// A url's scheme and what follows its `:`: a letter and then letters,
  /// digits, `+`, `-` or `.`, before any `/`, `?` or `#`.
  func schemeOf(url : Text) : ?(Text, Text) {
    var scheme = "";
    var isFirst = true;
    let characters = url.chars();
    label reading loop {
      let ?character = characters.next() else return null;
      if (character == ':') break reading;
      let isLetter = (character >= 'a' and character <= 'z') or (character >= 'A' and character <= 'Z');
      let isOther = (character >= '0' and character <= '9') or character == '+' or character == '-' or character == '.';
      if (not (isLetter or (not isFirst and isOther))) return null;
      scheme #= character.toText();
      isFirst := false
    };
    if (scheme == "") return null;
    var after = "";
    for (character in characters) after #= character.toText();
    ?(scheme, after)
  };

  func startsWithAny(text : Text, characters : [Char]) : Bool {
    let ?first = text.chars().next() else return false;
    for (character in characters.values()) {
      if (first == character) return true
    };
    false
  };

  func stripPrefixIgnoringCase(text : Text, prefix : Text) : ?Text {
    let characters = text.chars();
    for (expected in prefix.chars()) {
      let ?actual = characters.next() else return null;
      if (lowerChar(actual) != lowerChar(expected)) return null
    };
    var rest = "";
    for (character in characters) rest #= character.toText();
    ?rest
  };

  func lowerChar(character : Char) : Char {
    if (character >= 'A' and character <= 'Z') (character.toNat32() + 32).toChar() else character
  };

  func lowercase(text : Text) : Text {
    var lowered = "";
    for (character in text.chars()) lowered #= lowerChar(character).toText();
    lowered
  };

  func percent(byte : Nat8) : Text {
    let digits = "0123456789ABCDEF".chars().toArray();
    let value = byte.toNat();
    "%" # digits[value / 16].toText() # digits[value % 16].toText()
  };

  func lifetimeOf(expiresIn : ?Time.Duration, issues : List.List<Issue>) : Nat {
    let ?duration = expiresIn else return DEFAULT_LIFETIME;
    let nanoseconds = Time.toNanoseconds(duration);
    if (nanoseconds < SHORTEST_LIFETIME) {
      issues.add({
        kind = #expiryTooSoon;
        field = "expiresIn";
        value = null;
        detail = (nanoseconds / 1_000_000_000).toText() # " seconds, raised to five minutes"
      });
      return SHORTEST_LIFETIME
    };
    if (nanoseconds > LONGEST_LIFETIME) {
      issues.add({
        kind = #expiryTooFar;
        field = "expiresIn";
        value = null;
        detail = (nanoseconds / 1_000_000_000).toText() # " seconds, cut to a day"
      });
      return LONGEST_LIFETIME
    };
    nanoseconds
  };

  func delayOf(given : Time.Duration, issues : List.List<Issue>) : Nat {
    let nanoseconds = Time.toNanoseconds(given);
    if (nanoseconds <= LONGEST_DELAY) return nanoseconds;
    issues.add({
      kind = #delayTooLong;
      field = "delay";
      value = null;
      detail = (nanoseconds / 1_000_000_000).toText() # " seconds, cut to an hour"
    });
    LONGEST_DELAY
  };

  /// `text` cut to its first `limit` characters, where it is longer. No
  /// ellipsis is added: the system that shows it adds its own.
  func cut(text : Text, limit : Nat, kind : Types.ErrorKind, field : Text, given : Text, issues : List.List<Issue>) : Text {
    let count = text.size();
    if (count <= limit) return text;
    issues.add({
      kind;
      field;
      value = ?given;
      detail = count.toText() # " characters, cut to " # limit.toText()
    });
    shortened(text, limit)
  };

  func shortened(text : Text, limit : Nat) : Text {
    var kept = "";
    var count = 0;
    label taking for (character in text.chars()) {
      if (count >= limit) break taking;
      kept #= character.toText();
      count += 1
    };
    kept
  };

  /// Whether every value in a map nests no deeper than `levels`. Stops at the
  /// limit rather than measuring the whole depth, so a value of any depth is
  /// refused without recursing through it.
  func fitsDepth(entries : [(Text, Types.Value)], levels : Nat) : Bool {
    for ((_, value) in entries.values()) {
      if (not valueFitsDepth(value, levels)) return false
    };
    true
  };

  func valueFitsDepth(value : Types.Value, levels : Nat) : Bool {
    if (levels == 0) return false;
    switch value {
      case (#Blob(_) or #Text(_) or #Nat(_) or #Int(_)) true;
      case (#Array(values)) {
        for (item in values.values()) {
          if (not valueFitsDepth(item, levels - 1)) return false
        };
        true
      };
      case (#Map(entries)) fitsDepth(entries, levels - 1)
    }
  }
}
