//! What `send` makes of the notification it is given: every field checked,
//! what does not fit fixed, and what was fixed named, so the notification goes
//! out and the app can see what was wrong with it.
//!
//! Lengths are in Unicode scalar values, as the Motoko package counts them,
//! and a cut lands on one.

use crate::types::{ErrorKind, Notification, Value};
use std::time::Duration;

pub const TITLE_LIMIT: usize = 128;
pub const BODY_LIMIT: usize = 1024;
pub const URL_LIMIT: usize = 2048;
pub const FUNNEL_LIMIT: usize = 64;

/// Internet Identity's own default, mirrored so the outbox orders and expires
/// notifications by the window they actually have.
pub const DEFAULT_LIFETIME: Duration = Duration::from_secs(60 * 60);

/// The shortest a notification is kept, so one asked to expire at once still
/// has time to arrive.
pub const SHORTEST_LIFETIME: Duration = Duration::from_secs(5 * 60);

/// The longest Internet Identity keeps a notification.
pub const LONGEST_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

/// The longest a notification is held before it goes out.
pub const LONGEST_DELAY: Duration = Duration::from_secs(60 * 60);

/// How deep a notification's metadata may nest: a value in the map is one
/// level, and each `Array` or `Map` it holds adds one. Eight levels hold more
/// structure than a service worker's data for one notification needs, and keep
/// the recursion that measures, stores and reads a value back shallow, so no
/// metadata an app passes can exhaust the stack of the call that sends it or of
/// the pull that reads it.
pub const METADATA_DEPTH_LIMIT: usize = 8;

/// Something `normalize` fixed, or dropped because it could not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub kind: ErrorKind,
    pub field: &'static str,
    /// The value as the app gave it.
    pub value: Option<String>,
    pub detail: String,
}

/// A notification as it is sent: every field within its limits, its url in
/// the form it is stored in, how long it lives, and how long it is held first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Normalized {
    pub notification: Notification,
    pub lifetime: Duration,
    pub delay: Duration,
    pub issues: Vec<Issue>,
}

/// Checks and fixes every field. `origin` is `notification_origin`, the
/// frontend whose absolute urls are kept as paths; empty where it is unset.
pub fn normalize(notification: Notification, origin: &str) -> Normalized {
    let mut issues = Vec::new();

    let title = title(notification.title, &mut issues);
    let body = notification.body.map(|body| body_text(body, &mut issues));
    let url = notification
        .url
        .and_then(|url| path_or_url(url, origin, &mut issues));
    let funnel = notification
        .funnel
        .and_then(|funnel| funnel_name(funnel, &mut issues));
    let metadata = notification.metadata.filter(|metadata| {
        let fits = fits_depth(metadata, METADATA_DEPTH_LIMIT);
        if !fits {
            issues.push(Issue {
                kind: ErrorKind::MetadataTooDeep,
                field: "metadata",
                value: None,
                detail: format!("nested more than {METADATA_DEPTH_LIMIT} deep, dropped"),
            });
        }
        fits
    });
    let lifetime = lifetime(notification.expires_in, &mut issues);
    let given_delay = notification.delay;
    let delay = given_delay.map_or(Duration::ZERO, |given| delay(given, &mut issues));

    Normalized {
        notification: Notification {
            title,
            body,
            url,
            key: notification.key,
            urgency: notification.urgency,
            expires_in: Some(lifetime),
            delay: given_delay.map(|_| delay),
            funnel,
            metadata,
        },
        lifetime,
        delay,
        issues,
    }
}

/// Unicode's own line and paragraph breaks, which a title makes spaces and a
/// body makes `\n`.
const LINE_SEPARATOR: char = '\u{2028}';
const PARAGRAPH_SEPARATOR: char = '\u{2029}';

/// A bidi override or isolate, which can make the text around it read in an
/// order other than the one it is stored in.
fn is_bidi_control(character: char) -> bool {
    matches!(character, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

fn title(given: String, issues: &mut Vec<Issue>) -> String {
    let mut text = String::with_capacity(given.len());
    let mut is_changed = false;
    let mut characters = given.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\r' => {
                if characters.peek() == Some(&'\n') {
                    characters.next();
                }
                text.push(' ');
                is_changed = true;
            }
            '\n' | '\t' | LINE_SEPARATOR | PARAGRAPH_SEPARATOR => {
                text.push(' ');
                is_changed = true;
            }
            _ if character.is_control() || is_bidi_control(character) => is_changed = true,
            _ => text.push(character),
        }
    }

    if is_changed {
        issues.push(Issue {
            kind: ErrorKind::TitleCharacters,
            field: "title",
            value: Some(given.clone()),
            detail: "line breaks and tabs made spaces, control and bidi characters removed".into(),
        });
    }
    let text = cut(
        text,
        TITLE_LIMIT,
        ErrorKind::TitleTooLong,
        "title",
        &given,
        issues,
    );
    if text.trim_matches(' ').is_empty() {
        issues.push(Issue {
            kind: ErrorKind::TitleEmpty,
            field: "title",
            value: Some(given),
            detail: "empty, sent blank".into(),
        });
    }
    text
}

fn body_text(given: String, issues: &mut Vec<Issue>) -> String {
    let mut text = String::with_capacity(given.len());
    let mut is_changed = false;
    let mut characters = given.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\r' if characters.peek() == Some(&'\n') => {}
            '\n' | LINE_SEPARATOR | PARAGRAPH_SEPARATOR => text.push('\n'),
            _ if character.is_control() || is_bidi_control(character) => is_changed = true,
            _ => text.push(character),
        }
    }

    if is_changed {
        issues.push(Issue {
            kind: ErrorKind::BodyCharacters,
            field: "body",
            value: Some(given.clone()),
            detail: "control and bidi characters removed".into(),
        });
    }
    cut(
        text,
        BODY_LIMIT,
        ErrorKind::BodyTooLong,
        "body",
        &given,
        issues,
    )
}

fn funnel_name(given: String, issues: &mut Vec<Issue>) -> Option<String> {
    let text: String = given
        .chars()
        .filter(|character| !character.is_control() && !is_bidi_control(*character))
        .collect();
    let mut problems = Vec::new();
    if text.len() != given.len() {
        problems.push("control and bidi characters removed".to_string());
    }
    let count = text.chars().count();
    let text = if count > FUNNEL_LIMIT {
        problems.push(format!("{count} characters, cut to {FUNNEL_LIMIT}"));
        shortened(&text, FUNNEL_LIMIT)
    } else {
        text
    };
    if text.is_empty() {
        problems.push("empty, counted as no funnel".to_string());
    }

    if !problems.is_empty() {
        issues.push(Issue {
            kind: ErrorKind::FunnelInvalid,
            field: "funnel",
            value: Some(given),
            detail: problems.join("; "),
        });
    }
    (!text.is_empty()).then_some(text)
}

/// The url as it is stored: a path on `origin`, or an absolute `https://` url
/// elsewhere. `None` where nothing usable is left.
fn path_or_url(given: String, origin: &str, issues: &mut Vec<Issue>) -> Option<String> {
    let mut problems = Vec::new();

    let mut url = String::with_capacity(given.len());
    let mut has_space = false;
    let mut has_control = false;
    for character in given.chars() {
        if character.is_control() || is_bidi_control(character) {
            has_control = true;
        } else if character == ' ' {
            has_space = true;
            url.push_str("%20");
        } else if character.is_ascii() {
            url.push(character);
        } else {
            let mut bytes = [0; 4];
            for byte in character.encode_utf8(&mut bytes).bytes() {
                url.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    if has_space {
        problems.push("spaces percent-encoded");
    }
    if has_control {
        problems.push("control and bidi characters removed");
    }

    let origin = origin.trim_end_matches('/');
    let own = (!origin.is_empty())
        .then(|| strip_prefix_ignoring_case(&url, origin))
        .flatten()
        .filter(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']));

    let stored = if let Some(rest) = own {
        Some(if rest.starts_with('/') {
            rest.to_string()
        } else {
            format!("/{rest}")
        })
    } else if url.starts_with("//") || url.starts_with("/\\") {
        problems.push("no scheme, dropped");
        None
    } else if url.starts_with('/') {
        Some(url)
    } else if let Some(scheme_end) = scheme_end(&url) {
        let is_https = url[..scheme_end].eq_ignore_ascii_case("https");
        let after = url[scheme_end + 1..].strip_prefix("//");
        let has_host = after
            .is_some_and(|after| !after.is_empty() && !after.starts_with(['/', '?', '#', '\\']));
        if is_https && has_host {
            Some(url)
        } else {
            problems.push("not a path or an https url, dropped");
            None
        }
    } else if url.is_empty() {
        problems.push("empty, dropped");
        None
    } else {
        problems.push("read as a path");
        Some(format!("/{url}"))
    };

    if !problems.is_empty() {
        issues.push(Issue {
            kind: ErrorKind::UrlInvalid,
            field: "url",
            value: Some(given.clone()),
            detail: problems.join("; "),
        });
    }

    let stored = stored?;
    let count = stored.chars().count();
    if count > URL_LIMIT {
        issues.push(Issue {
            kind: ErrorKind::UrlTooLong,
            field: "url",
            value: Some(given),
            detail: format!("{count} characters, more than {URL_LIMIT}, dropped"),
        });
        return None;
    }
    Some(stored)
}

/// The funnel `send` counts a notification labelled `name` in, so forgetting
/// the name an app sent finds the row it was counted in.
pub fn funnel(name: &str) -> Option<String> {
    funnel_name(name.to_string(), &mut Vec::new())
}

/// A stored path joined to `origin`, the frontend it is on.
pub fn absolute(origin: &str, path: &str) -> String {
    format!("{}{path}", origin.trim_end_matches('/'))
}

/// Where a url's scheme ends: the `:` after a letter and then letters, digits,
/// `+`, `-` or `.`, before any `/`, `?` or `#`.
fn scheme_end(url: &str) -> Option<usize> {
    let colon = url.find(':')?;
    let scheme = &url[..colon];
    let mut characters = scheme.chars();
    let is_scheme = characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')
        });
    is_scheme.then_some(colon)
}

fn strip_prefix_ignoring_case<'text>(text: &'text str, prefix: &str) -> Option<&'text str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn lifetime(expires_in: Option<Duration>, issues: &mut Vec<Issue>) -> Duration {
    match expires_in {
        None => DEFAULT_LIFETIME,
        Some(duration) if duration < SHORTEST_LIFETIME => {
            issues.push(Issue {
                kind: ErrorKind::ExpiryTooSoon,
                field: "expires_in",
                value: None,
                detail: format!("{} seconds, raised to five minutes", duration.as_secs()),
            });
            SHORTEST_LIFETIME
        }
        Some(duration) if duration > LONGEST_LIFETIME => {
            issues.push(Issue {
                kind: ErrorKind::ExpiryTooFar,
                field: "expires_in",
                value: None,
                detail: format!("{} seconds, cut to a day", duration.as_secs()),
            });
            LONGEST_LIFETIME
        }
        Some(duration) => duration,
    }
}

fn delay(given: Duration, issues: &mut Vec<Issue>) -> Duration {
    if given <= LONGEST_DELAY {
        return given;
    }
    issues.push(Issue {
        kind: ErrorKind::DelayTooLong,
        field: "delay",
        value: None,
        detail: format!("{} seconds, cut to an hour", given.as_secs()),
    });
    LONGEST_DELAY
}

/// `text` cut to its first `limit` characters, where it is longer. No
/// ellipsis is added: the system that shows it adds its own.
fn cut(
    text: String,
    limit: usize,
    kind: ErrorKind,
    field: &'static str,
    given: &str,
    issues: &mut Vec<Issue>,
) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text;
    }
    issues.push(Issue {
        kind,
        field,
        value: Some(given.to_string()),
        detail: format!("{count} characters, cut to {limit}"),
    });
    shortened(&text, limit)
}

fn shortened(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// Whether every value in a map nests no deeper than `levels`. Stops at the
/// limit rather than measuring the whole depth, so a value of any depth is
/// refused without recursing through it.
fn fits_depth(entries: &[(String, Value)], levels: usize) -> bool {
    entries
        .iter()
        .all(|(_, value)| value_fits_depth(value, levels))
}

fn value_fits_depth(value: &Value, levels: usize) -> bool {
    use Value::*;

    if levels == 0 {
        return false;
    }
    match value {
        Blob(_) | Text(_) | Nat(_) | Int(_) => true,
        Array(values) => values
            .iter()
            .all(|value| value_fits_depth(value, levels - 1)),
        Map(entries) => fits_depth(entries, levels - 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: &str = "https://chat.example.com";

    fn normalized(notification: Notification) -> Normalized {
        normalize(notification, ORIGIN)
    }

    fn kinds(normalized: &Normalized) -> Vec<ErrorKind> {
        normalized.issues.iter().map(|issue| issue.kind).collect()
    }

    fn titled(title: &str) -> Normalized {
        normalized(Notification {
            title: title.into(),
            ..Default::default()
        })
    }

    fn with_url(url: &str) -> Normalized {
        normalized(Notification {
            title: "x".into(),
            url: Some(url.into()),
            ..Default::default()
        })
    }

    #[test]
    fn a_clean_notification_passes_unchanged() {
        let given = Notification {
            title: "New message".into(),
            body: Some("See you\nat six".into()),
            url: Some("/chats/7".into()),
            key: Some("chat-7".into()),
            funnel: Some("chat".into()),
            ..Default::default()
        };
        let result = normalized(given.clone());

        assert!(result.issues.is_empty());
        assert_eq!(
            result.notification,
            Notification {
                expires_in: Some(DEFAULT_LIFETIME),
                ..given
            }
        );
    }

    #[test]
    fn a_title_keeps_one_line_and_loses_control_and_bidi_characters() {
        let result = titled("one\r\ntwo\nthree\tfour\u{0}\u{202E}five\u{2066}");

        assert_eq!(result.notification.title, "one two three fourfive");
        assert_eq!(kinds(&result), vec![ErrorKind::TitleCharacters]);
    }

    #[test]
    fn unicode_line_and_paragraph_separators_are_line_breaks() {
        let title = titled("one\u{2028}two\u{2029}three");
        assert_eq!(title.notification.title, "one two three");
        assert_eq!(kinds(&title), vec![ErrorKind::TitleCharacters]);

        let body = normalized(Notification {
            title: "x".into(),
            body: Some("one\u{2028}two\u{2029}three".into()),
            ..Default::default()
        });
        assert_eq!(body.notification.body.as_deref(), Some("one\ntwo\nthree"));
        assert!(body.issues.is_empty(), "a line break is allowed in a body");
    }

    #[test]
    fn a_funnel_and_a_url_lose_bidi_controls() {
        let result = normalized(Notification {
            title: "x".into(),
            url: Some("/a\u{202E}b".into()),
            funnel: Some("spring\u{2066}".into()),
            ..Default::default()
        });

        assert_eq!(result.notification.url.as_deref(), Some("/ab"));
        assert_eq!(result.notification.funnel.as_deref(), Some("spring"));
        assert_eq!(
            kinds(&result),
            vec![ErrorKind::UrlInvalid, ErrorKind::FunnelInvalid]
        );
    }

    #[test]
    fn a_long_title_is_cut_at_a_character() {
        let result = titled(&"🍝".repeat(200));

        assert_eq!(result.notification.title, "🍝".repeat(TITLE_LIMIT));
        assert_eq!(kinds(&result), vec![ErrorKind::TitleTooLong]);
        assert_eq!(result.issues[0].detail, "200 characters, cut to 128");
        assert!(titled(&"x".repeat(TITLE_LIMIT)).issues.is_empty());
    }

    #[test]
    fn a_long_blank_title_is_cut_and_still_counted_empty() {
        let result = titled(&" ".repeat(200));

        assert_eq!(result.notification.title, " ".repeat(TITLE_LIMIT));
        assert_eq!(
            kinds(&result),
            vec![ErrorKind::TitleTooLong, ErrorKind::TitleEmpty]
        );
    }

    #[test]
    fn forgetting_a_funnel_names_the_row_send_counted_in() {
        for name in ["spring\u{7}", "spring", &"f".repeat(100), ""] {
            let sent = normalized(Notification {
                title: "x".into(),
                funnel: Some(name.to_string()),
                ..Default::default()
            });
            assert_eq!(funnel(name), sent.notification.funnel, "{name:?}");
        }
    }

    #[test]
    fn an_empty_title_goes_out_blank_and_is_counted() {
        let result = titled("  \n");

        assert_eq!(result.notification.title, "   ");
        assert_eq!(
            kinds(&result),
            vec![ErrorKind::TitleCharacters, ErrorKind::TitleEmpty]
        );
        assert_eq!(kinds(&titled("")), vec![ErrorKind::TitleEmpty]);
    }

    #[test]
    fn a_body_keeps_line_breaks_and_loses_other_control_and_bidi_characters() {
        let result = normalized(Notification {
            title: "x".into(),
            body: Some("one\r\ntwo\rthree\tfour\u{202A}".into()),
            ..Default::default()
        });

        assert_eq!(
            result.notification.body.as_deref(),
            Some("one\ntwothreefour")
        );
        assert_eq!(kinds(&result), vec![ErrorKind::BodyCharacters]);
    }

    #[test]
    fn crlf_in_a_body_is_no_error() {
        let result = normalized(Notification {
            title: "x".into(),
            body: Some("one\r\ntwo".into()),
            ..Default::default()
        });

        assert_eq!(result.notification.body.as_deref(), Some("one\ntwo"));
        assert!(result.issues.is_empty());
    }

    #[test]
    fn a_long_body_is_cut_and_no_body_stays_none() {
        let result = normalized(Notification {
            title: "x".into(),
            body: Some("b".repeat(2_000)),
            ..Default::default()
        });
        let body = result.notification.body.clone().unwrap();

        assert_eq!(body, "b".repeat(BODY_LIMIT));
        assert_eq!(kinds(&result), vec![ErrorKind::BodyTooLong]);
        assert_eq!(titled("x").notification.body, None);
    }

    #[test]
    fn a_path_is_kept() {
        for path in ["/", "/chats/7", "/chats/7?from=a#latest"] {
            let result = with_url(path);
            assert_eq!(result.notification.url.as_deref(), Some(path), "{path}");
            assert!(result.issues.is_empty(), "{path}");
        }
    }

    #[test]
    fn an_absolute_url_on_the_origin_is_kept_as_its_path() {
        for (url, path) in [
            ("https://chat.example.com/chats/7", "/chats/7"),
            ("HTTPS://Chat.Example.com/chats/7", "/chats/7"),
            ("https://chat.example.com", "/"),
            ("https://chat.example.com?x=1", "/?x=1"),
        ] {
            let result = with_url(url);
            assert_eq!(result.notification.url.as_deref(), Some(path), "{url}");
            assert!(result.issues.is_empty(), "{url}");
        }
    }

    #[test]
    fn an_origin_that_only_starts_the_same_is_another_origin() {
        let result = with_url("https://chat.example.com.evil.example/x");

        assert_eq!(
            result.notification.url.as_deref(),
            Some("https://chat.example.com.evil.example/x")
        );
    }

    #[test]
    fn an_https_url_elsewhere_is_kept() {
        let result = with_url("https://mail.suite.example/inbox");

        assert_eq!(
            result.notification.url.as_deref(),
            Some("https://mail.suite.example/inbox")
        );
        assert!(result.issues.is_empty());
    }

    #[test]
    fn another_scheme_or_no_host_is_dropped() {
        for url in [
            "http://chat.example.org/x",
            "javascript:alert(1)",
            "//evil.example/x",
            "/\\evil.example/x",
            "https://",
            "https:///x",
            "",
        ] {
            let result = with_url(url);
            assert_eq!(result.notification.url, None, "{url}");
            assert_eq!(kinds(&result), vec![ErrorKind::UrlInvalid], "{url}");
        }
    }

    #[test]
    fn a_relative_url_is_read_as_a_path() {
        let result = with_url("chats/1");

        assert_eq!(result.notification.url.as_deref(), Some("/chats/1"));
        assert_eq!(kinds(&result), vec![ErrorKind::UrlInvalid]);
    }

    #[test]
    fn spaces_and_characters_that_are_not_ascii_are_percent_encoded() {
        let result = with_url("/zoek/één keer\n");

        assert_eq!(
            result.notification.url.as_deref(),
            Some("/zoek/%C3%A9%C3%A9n%20keer")
        );
        assert_eq!(kinds(&result), vec![ErrorKind::UrlInvalid]);
        assert!(with_url("/zoek/één").issues.is_empty());
    }

    #[test]
    fn a_url_past_its_limit_is_dropped() {
        let long = format!("/{}", "x".repeat(URL_LIMIT));
        let result = with_url(&long);

        assert_eq!(result.notification.url, None);
        assert_eq!(kinds(&result), vec![ErrorKind::UrlTooLong]);
        assert!(with_url(&long[..URL_LIMIT]).issues.is_empty());
    }

    #[test]
    fn without_an_origin_an_absolute_url_stays_absolute() {
        let result = normalize(
            Notification {
                title: "x".into(),
                url: Some("https://chat.example.com/x".into()),
                ..Default::default()
            },
            "",
        );

        assert_eq!(
            result.notification.url.as_deref(),
            Some("https://chat.example.com/x")
        );
    }

    #[test]
    fn a_funnel_loses_control_characters_is_cut_and_empty_is_none() {
        let funnel = |name: &str| {
            normalized(Notification {
                title: "x".into(),
                funnel: Some(name.into()),
                ..Default::default()
            })
        };

        let cleaned = funnel("spring\u{7}");
        assert_eq!(cleaned.notification.funnel.as_deref(), Some("spring"));
        assert_eq!(kinds(&cleaned), vec![ErrorKind::FunnelInvalid]);

        let long = funnel(&"f".repeat(100));
        assert_eq!(
            long.notification
                .funnel
                .as_deref()
                .map(|name| name.chars().count()),
            Some(FUNNEL_LIMIT)
        );
        assert_eq!(kinds(&long), vec![ErrorKind::FunnelInvalid]);

        let empty = funnel("");
        assert_eq!(empty.notification.funnel, None);
        assert_eq!(kinds(&empty), vec![ErrorKind::FunnelInvalid]);
    }

    #[test]
    fn an_expiry_is_kept_between_five_minutes_and_a_day() {
        let expiring = |expires_in: Option<Duration>| {
            normalized(Notification {
                title: "x".into(),
                expires_in,
                ..Default::default()
            })
        };

        assert_eq!(expiring(None).lifetime, DEFAULT_LIFETIME);
        assert!(expiring(None).issues.is_empty());
        let zero = expiring(Some(Duration::ZERO));
        assert_eq!(zero.lifetime, SHORTEST_LIFETIME);
        assert_eq!(kinds(&zero), vec![ErrorKind::ExpiryTooSoon]);
        let soon = expiring(Some(SHORTEST_LIFETIME - Duration::from_nanos(1)));
        assert_eq!(soon.lifetime, SHORTEST_LIFETIME);
        assert_eq!(kinds(&soon), vec![ErrorKind::ExpiryTooSoon]);
        let far = expiring(Some(LONGEST_LIFETIME + Duration::from_nanos(1)));
        assert_eq!(far.lifetime, LONGEST_LIFETIME);
        assert_eq!(kinds(&far), vec![ErrorKind::ExpiryTooFar]);
        let five = expiring(Some(Duration::from_secs(300)));
        assert_eq!(five.lifetime, Duration::from_secs(300));
        assert!(five.issues.is_empty());
    }

    #[test]
    fn a_delay_is_kept_up_to_an_hour() {
        let delayed = |delay: Option<Duration>| {
            normalized(Notification {
                title: "x".into(),
                delay,
                ..Default::default()
            })
        };

        let none = delayed(None);
        assert_eq!(none.delay, Duration::ZERO);
        assert_eq!(none.notification.delay, None);
        assert!(none.issues.is_empty());
        let half_a_minute = delayed(Some(Duration::from_secs(30)));
        assert_eq!(half_a_minute.delay, Duration::from_secs(30));
        assert!(half_a_minute.issues.is_empty());
        let hour = delayed(Some(LONGEST_DELAY));
        assert_eq!(hour.delay, LONGEST_DELAY);
        assert!(hour.issues.is_empty());
        let longer = delayed(Some(LONGEST_DELAY + Duration::from_nanos(1)));
        assert_eq!(longer.delay, LONGEST_DELAY);
        assert_eq!(longer.notification.delay, Some(LONGEST_DELAY));
        assert_eq!(kinds(&longer), vec![ErrorKind::DelayTooLong]);
    }

    #[test]
    fn metadata_nested_too_deep_is_dropped_and_the_rest_is_sent() {
        let nested = |levels: usize| {
            let mut value = Value::Text("leaf".into());
            for _ in 1..levels {
                value = Value::Array(vec![value]);
            }
            normalized(Notification {
                title: "x".into(),
                metadata: Some(vec![("deep".into(), value)]),
                ..Default::default()
            })
        };

        let kept = nested(METADATA_DEPTH_LIMIT);
        assert!(kept.notification.metadata.is_some());
        assert!(kept.issues.is_empty());

        let dropped = nested(METADATA_DEPTH_LIMIT + 1);
        assert_eq!(dropped.notification.metadata, None);
        assert_eq!(dropped.notification.title, "x");
        assert_eq!(kinds(&dropped), vec![ErrorKind::MetadataTooDeep]);
    }
}
