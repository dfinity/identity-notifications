import Array "mo:core/Array";
import Input "../src/Internal/Input";
import Time "mo:core/Time";
import Types "../src/Types";

let ORIGIN = "https://chat.example.com";

func plain(title : Text) : Types.Notification = {
  title;
  body = null;
  url = null;
  key = null;
  urgency = null;
  expiresIn = null;
  delay = null;
  funnel = null;
  metadata = null
};

func kinds(normalized : Input.Normalized) : [Types.ErrorKind] = normalized.issues.map<Input.Issue, Types.ErrorKind>(func(issue) = issue.kind);

func repeat(text : Text, count : Nat) : Text {
  var result = "";
  var i = 0;
  while (i < count) {
    result #= text;
    i += 1
  };
  result
};

func withUrl(url : Text) : Input.Normalized = Input.normalize({ plain("x") with url = ?url }, ORIGIN);

// A clean notification passes unchanged.
do {
  let given = {
    plain("New message") with body = ?"See you\nat six";
    url = ?"/chats/7";
    key = ?"chat-7";
    funnel = ?"chat"
  };
  let result = Input.normalize(given, ORIGIN);

  assert result.issues.size() == 0;
  assert result.notification == {
    given with expiresIn = ?#nanoseconds(Input.DEFAULT_LIFETIME)
  }
};

// A title keeps one line and loses control and bidi characters.
do {
  let result = Input.normalize(plain("one\r\ntwo\nthree\tfour\u{0}\u{202E}five\u{2066}"), ORIGIN);

  assert result.notification.title == "one two three fourfive";
  assert kinds(result) == [#titleCharacters]
};

// Unicode's line and paragraph separators are line breaks: spaces in a title,
// and kept as `\n` in a body without an error.
do {
  let title = Input.normalize(plain("one\u{2028}two\u{2029}three"), ORIGIN);
  assert title.notification.title == "one two three";
  assert kinds(title) == [#titleCharacters];

  let body = Input.normalize({ plain("x") with body = ?"one\u{2028}two\u{2029}three" }, ORIGIN);
  assert body.notification.body == ?"one\ntwo\nthree";
  assert body.issues.size() == 0
};

// A funnel and a url lose bidi controls, and say so.
do {
  let result = Input.normalize({ plain("x") with url = ?"/a\u{202E}b"; funnel = ?"spring\u{2066}" }, ORIGIN);

  assert result.notification.url == ?"/ab";
  assert result.notification.funnel == ?"spring";
  assert kinds(result) == [#urlInvalid, #funnelInvalid]
};

// A long title is cut at a character, with no ellipsis of its own.
do {
  let result = Input.normalize(plain(repeat("🍝", 200)), ORIGIN);

  assert result.notification.title == repeat("🍝", Input.TITLE_LIMIT);
  assert kinds(result) == [#titleTooLong];
  assert result.issues[0].detail == "200 characters, cut to 128";
  assert Input.normalize(plain(repeat("x", Input.TITLE_LIMIT)), ORIGIN).issues.size() == 0
};

// A long blank title is cut, and still counted as empty.
do {
  let result = Input.normalize(plain(repeat(" ", 200)), ORIGIN);

  assert result.notification.title == repeat(" ", Input.TITLE_LIMIT);
  assert kinds(result) == [#titleTooLong, #titleEmpty]
};

// Forgetting a funnel names the row send counted it in.
for (name in ["spring\u{7}", "spring", repeat("f", 100), ""].values()) {
  let sent = Input.normalize({ plain("x") with funnel = ?name }, ORIGIN);
  assert Input.funnel(name) == sent.notification.funnel
};

// An empty title goes out blank, and is counted.
do {
  let result = Input.normalize(plain("  \n"), ORIGIN);

  assert result.notification.title == "   ";
  assert kinds(result) == [#titleCharacters, #titleEmpty];
  assert kinds(Input.normalize(plain(""), ORIGIN)) == [#titleEmpty]
};

// A body keeps line breaks and loses other control and bidi characters; a
// CRLF alone is no error.
do {
  let result = Input.normalize({ plain("x") with body = ?"one\r\ntwo\rthree\tfour\u{202A}" }, ORIGIN);

  assert result.notification.body == ?"one\ntwothreefour";
  assert kinds(result) == [#bodyCharacters];

  let crlf = Input.normalize({ plain("x") with body = ?"one\r\ntwo" }, ORIGIN);
  assert crlf.notification.body == ?"one\ntwo";
  assert crlf.issues.size() == 0
};

// A long body is cut, and no body stays null.
do {
  let result = Input.normalize({ plain("x") with body = ?repeat("b", 2_000) }, ORIGIN);

  switch (result.notification.body) {
    case (?body) {
      assert body == repeat("b", Input.BODY_LIMIT)
    };
    case null assert false
  };
  assert kinds(result) == [#bodyTooLong];
  assert Input.normalize(plain("x"), ORIGIN).notification.body == null
};

// A path is kept.
for (path in ["/", "/chats/7", "/chats/7?from=a#latest"].values()) {
  let result = withUrl(path);
  assert result.notification.url == ?path;
  assert result.issues.size() == 0
};

// An absolute url on the origin is kept as its path.
for ((url, path) in [("https://chat.example.com/chats/7", "/chats/7"), ("HTTPS://Chat.Example.com/chats/7", "/chats/7"), ("https://chat.example.com", "/"), ("https://chat.example.com?x=1", "/?x=1")].values()) {
  let result = withUrl(url);
  assert result.notification.url == ?path;
  assert result.issues.size() == 0
};

// An origin that only starts the same is another origin, and an https url
// elsewhere is kept.
do {
  assert withUrl("https://chat.example.com.evil.example/x").notification.url == ?"https://chat.example.com.evil.example/x";
  let elsewhere = withUrl("https://mail.suite.example/inbox");
  assert elsewhere.notification.url == ?"https://mail.suite.example/inbox";
  assert elsewhere.issues.size() == 0
};

// Another scheme, or no host, is dropped.
for (url in ["http://chat.example.org/x", "javascript:alert(1)", "//evil.example/x", "/\\evil.example/x", "https://", "https:///x", ""].values()) {
  let result = withUrl(url);
  assert result.notification.url == null;
  assert kinds(result) == [#urlInvalid]
};

// A relative url is read as a path.
do {
  let result = withUrl("chats/1");
  assert result.notification.url == ?"/chats/1";
  assert kinds(result) == [#urlInvalid]
};

// Spaces and characters that are not ASCII are percent-encoded; only the
// spaces and the control characters are errors.
do {
  let result = withUrl("/zoek/één keer\n");
  assert result.notification.url == ?"/zoek/%C3%A9%C3%A9n%20keer";
  assert kinds(result) == [#urlInvalid];
  assert withUrl("/zoek/één").issues.size() == 0
};

// A url past its limit is dropped.
do {
  let long = "/" # repeat("x", Input.URL_LIMIT);
  let result = withUrl(long);
  assert result.notification.url == null;
  assert kinds(result) == [#urlTooLong];
  assert withUrl("/" # repeat("x", Input.URL_LIMIT - 1)).issues.size() == 0
};

// Without an origin, an absolute url stays absolute.
do {
  let result = Input.normalize({ plain("x") with url = ?"https://chat.example.com/x" }, "");
  assert result.notification.url == ?"https://chat.example.com/x"
};

// A funnel loses control characters, is cut, and empty is no funnel.
do {
  func funnel(name : Text) : Input.Normalized = Input.normalize({ plain("x") with funnel = ?name }, ORIGIN);

  let cleaned = funnel("spring\u{7}");
  assert cleaned.notification.funnel == ?"spring";
  assert kinds(cleaned) == [#funnelInvalid];

  let long = funnel(repeat("f", 100));
  switch (long.notification.funnel) {
    case (?name) assert name.size() == Input.FUNNEL_LIMIT;
    case null assert false
  };
  assert kinds(long) == [#funnelInvalid];

  let empty = funnel("");
  assert empty.notification.funnel == null;
  assert kinds(empty) == [#funnelInvalid]
};

// An expiry is kept between five minutes and a day.
do {
  func expiring(expiresIn : ?Time.Duration) : Input.Normalized = Input.normalize({ plain("x") with expiresIn }, ORIGIN);

  assert expiring(null).lifetime == Input.DEFAULT_LIFETIME;
  assert expiring(null).issues.size() == 0;
  let zero = expiring(?#seconds 0);
  assert zero.lifetime == Input.SHORTEST_LIFETIME;
  assert kinds(zero) == [#expiryTooSoon];
  let soon = expiring(?#nanoseconds(Input.SHORTEST_LIFETIME - 1));
  assert soon.lifetime == Input.SHORTEST_LIFETIME;
  assert kinds(soon) == [#expiryTooSoon];
  let far = expiring(?#nanoseconds(Input.LONGEST_LIFETIME + 1));
  assert far.lifetime == Input.LONGEST_LIFETIME;
  assert kinds(far) == [#expiryTooFar];
  let five = expiring(?#minutes 5);
  assert five.lifetime == 300_000_000_000;
  assert five.issues.size() == 0
};

// A delay is kept up to an hour, and longer is cut to an hour.
do {
  func delayed(delay : ?Time.Duration) : Input.Normalized = Input.normalize({ plain("x") with delay }, ORIGIN);

  let none = delayed(null);
  assert none.delay == 0;
  assert none.notification.delay == null;
  assert none.issues.size() == 0;
  let halfAMinute = delayed(?#seconds 30);
  assert halfAMinute.delay == 30_000_000_000;
  assert halfAMinute.issues.size() == 0;
  let hour = delayed(?#hours 1);
  assert hour.delay == Input.LONGEST_DELAY;
  assert hour.issues.size() == 0;
  let longer = delayed(?#nanoseconds(Input.LONGEST_DELAY + 1));
  assert longer.delay == Input.LONGEST_DELAY;
  assert kinds(longer) == [#delayTooLong]
};

// Metadata nested too deep is dropped, and the rest is sent.
do {
  func nested(levels : Nat) : Input.Normalized {
    var value : Types.Value = #Text "leaf";
    var level = 1;
    while (level < levels) {
      value := #Array([value]);
      level += 1
    };
    Input.normalize({ plain("x") with metadata = ?[("deep", value)] }, ORIGIN)
  };

  let kept = nested(Input.METADATA_DEPTH_LIMIT);
  assert kept.notification.metadata != null;
  assert kept.issues.size() == 0;

  let dropped = nested(Input.METADATA_DEPTH_LIMIT + 1);
  assert dropped.notification.metadata == null;
  assert dropped.notification.title == "x";
  assert kinds(dropped) == [#metadataTooDeep]
}
