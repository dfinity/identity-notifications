//! A notification from each library's test app through the latest Internet
//! Identity release: sent, flushed, accepted, pushed to the browser, and pulled
//! back as the recipient, before and after the app is upgraded.

use candid::Principal;
use identity_notifications_e2e::*;
use pocket_ic::PocketIc;
use std::time::Duration;

/// An app that is its own sign-in origin.
const APP: &str = "https://app.example.com";
/// A frontend of an app suite, which signs in at [`SUITE`].
const SUITE_FRONTEND: &str = "https://mail.suite.example";
const SUITE: &str = "https://suite.example";

/// Long enough for the outbox to flush, wait out Internet Identity's deferral
/// while it fetches the sender list, send again, and for the dispatcher to
/// probe the relay and push.
const DELIVERY_SECONDS: u64 = 60;

/// Runs a test once against each library's app.
macro_rules! for_each_library {
    ($($test:ident),* $(,)?) => {
        $(
            mod $test {
                use super::*;

                #[test]
                fn rust() {
                    super::$test(Library::Rust);
                }

                #[test]
                fn motoko() {
                    super::$test(Library::Motoko);
                }
            }
        )*
    };
}

for_each_library!(
    delivers_before_and_after_an_upgrade,
    delivers_for_a_frontend_of_a_derivation_origin,
    waits_while_the_derivation_origin_does_not_list_the_app,
);

for_each_library!(
    sends_nothing_once_dismissed,
    marks_delivered_content_dismissed
);

for_each_library!(
    delivers_once_the_delay_is_over,
    sends_nothing_dismissed_while_held,
    sends_a_held_one_now_when_resent_without_a_delay
);

for_each_library!(pauses_a_refused_recipient_until_resumed);

for_each_library!(
    hands_an_error_to_the_handler_after_the_send,
    keeps_sending_and_reporting_past_a_trapping_handler
);

/// The inbox entries the browser has, oldest first.
fn inbox(env: &PocketIc, ii: Principal, user: &User) -> Vec<NotificationToShow> {
    (0..8)
        .filter_map(|id| inbox_entry(env, ii, user, id))
        .collect()
}

/// The one entry the browser's inbox holds.
fn only_entry(env: &PocketIc, ii: Principal, user: &User) -> NotificationToShow {
    match &inbox(env, ii, user)[..] {
        [entry] => entry.clone(),
        entries => panic!("the inbox holds {entries:?}"),
    }
}

fn delivers_before_and_after_an_upgrade(library: Library) {
    let env = env();
    let ii = install_ii(&env);
    let user = sign_up(&env, ii, APP);
    let app = install_app(
        &env,
        library,
        &AppConfig {
            sender: ii,
            origin: APP,
            derivation_origin: None,
        },
    );
    let web = Web {
        sender_lists: vec![(APP.into(), vec![app])],
        ..Web::default()
    };

    send(&env, app, user.principal, "first", "Hello", Some("World"));
    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert!(
        pushed.iter().any(|url| url == PUSH_ENDPOINT),
        "Internet Identity pushed to {pushed:?}"
    );
    assert_eq!(
        status(&env, app),
        Status {
            backlog: 0,
            misconfigured: None,
            paused: 0
        }
    );
    let first = only_entry(&env, ii, &user);
    assert_eq!(first.canister_id, app);
    let first_content = Content {
        title: "Hello".into(),
        body: Some("World".into()),
        url: Some(format!("{APP}/inbox")),
        dismissed: false,
    };
    assert_eq!(
        pull_through_ii(&env, ii, &user, app, first.id),
        Some(first_content.clone())
    );
    assert_eq!(
        pull_as(&env, app, user.principal, first.id),
        Some(first_content.clone())
    );
    assert_eq!(
        pull_as(&env, app, Principal::from_slice(&[7; 29]), first.id),
        None,
        "a stranger read the content"
    );

    upgrade_app(&env, library, app);

    assert_eq!(
        pull_through_ii(&env, ii, &user, app, first.id),
        Some(first_content),
        "the upgrade lost the content"
    );
    send(&env, app, user.principal, "second", "Again", None);
    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert!(
        pushed.iter().any(|url| url == PUSH_ENDPOINT),
        "Internet Identity pushed to {pushed:?} after the upgrade"
    );
    let entries = inbox(&env, ii, &user);
    let second = entries
        .iter()
        .find(|entry| entry.id != first.id)
        .unwrap_or_else(|| panic!("no second entry in {entries:?}"));
    assert_eq!(second.canister_id, app);
    assert_eq!(
        pull_through_ii(&env, ii, &user, app, second.id),
        Some(Content {
            title: "Again".into(),
            body: None,
            url: Some(format!("{APP}/inbox")),
            dismissed: false,
        })
    );
    assert_eq!(status(&env, app).backlog, 0);
}

/// A frontend that signs in at a derivation origin sends for it: the sender
/// list is read there, and the frontend has to be one of its alternative
/// origins.
fn delivers_for_a_frontend_of_a_derivation_origin(library: Library) {
    let env = env();
    let ii = install_ii(&env);
    let user = sign_up(&env, ii, SUITE);
    let app = install_app(
        &env,
        library,
        &AppConfig {
            sender: ii,
            origin: SUITE_FRONTEND,
            derivation_origin: Some(SUITE),
        },
    );
    let web = Web {
        sender_lists: vec![(SUITE.into(), vec![app])],
        alternative_origins: vec![(SUITE.into(), vec![SUITE_FRONTEND.into()])],
    };

    send(&env, app, user.principal, "suite", "From the suite", None);
    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert!(
        pushed.iter().any(|url| url == PUSH_ENDPOINT),
        "Internet Identity pushed to {pushed:?}"
    );
    let entry = only_entry(&env, ii, &user);
    assert_eq!(
        pull_through_ii(&env, ii, &user, app, entry.id),
        Some(Content {
            title: "From the suite".into(),
            body: None,
            url: Some(format!("{SUITE_FRONTEND}/inbox")),
            dismissed: false,
        })
    );
}

/// A sender list on the frontend is not the one Internet Identity reads for a
/// derivation origin, so the app is not a sender, and says so.
fn waits_while_the_derivation_origin_does_not_list_the_app(library: Library) {
    let env = env();
    let ii = install_ii(&env);
    let user = sign_up(&env, ii, SUITE);
    let app = install_app(
        &env,
        library,
        &AppConfig {
            sender: ii,
            origin: SUITE_FRONTEND,
            derivation_origin: Some(SUITE),
        },
    );
    let web = Web {
        sender_lists: vec![(SUITE_FRONTEND.into(), vec![app])],
        alternative_origins: vec![(SUITE.into(), vec![SUITE_FRONTEND.into()])],
    };

    send(&env, app, user.principal, "suite", "From the suite", None);
    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert_eq!(pushed, Vec::<String>::new());
    assert_eq!(inbox(&env, ii, &user), vec![]);
    assert_eq!(
        status(&env, app),
        Status {
            backlog: 1,
            misconfigured: Some("not_authorized_sender".into()),
            paused: 0
        }
    );
}

/// Dismissed while it waits in the outbox, a notification never reaches
/// Internet Identity.
fn sends_nothing_once_dismissed(library: Library) {
    let env = env();
    let ii = install_ii(&env);
    let user = sign_up(&env, ii, APP);
    let app = install_app(
        &env,
        library,
        &AppConfig {
            sender: ii,
            origin: APP,
            derivation_origin: None,
        },
    );
    let web = Web {
        sender_lists: vec![(APP.into(), vec![app])],
        ..Web::default()
    };

    send(&env, app, user.principal, "held", "Held", None);
    dismiss(&env, app, user.principal, "held");
    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert_eq!(pushed, Vec::<String>::new());
    assert_eq!(inbox(&env, ii, &user), vec![]);
    assert_eq!(status(&env, app).backlog, 0);
}

/// Dismissed once Internet Identity has it, a notification stays readable,
/// marked so a device woken for it leaves it alone.
fn marks_delivered_content_dismissed(library: Library) {
    let env = env();
    let ii = install_ii(&env);
    let user = sign_up(&env, ii, APP);
    let app = install_app(
        &env,
        library,
        &AppConfig {
            sender: ii,
            origin: APP,
            derivation_origin: None,
        },
    );
    let web = Web {
        sender_lists: vec![(APP.into(), vec![app])],
        ..Web::default()
    };

    send(&env, app, user.principal, "read", "Read elsewhere", None);
    web.run_for(&env, DELIVERY_SECONDS);
    let entry = only_entry(&env, ii, &user);
    dismiss(&env, app, user.principal, "read");

    assert_eq!(
        pull_through_ii(&env, ii, &user, app, entry.id),
        Some(Content {
            title: "Read elsewhere".into(),
            body: None,
            url: Some(format!("{APP}/inbox")),
            dismissed: true,
        })
    );
}

/// How long the held sends wait before they go out.
const DELAY: Duration = Duration::from_secs(30);

/// An app sending through Internet Identity at [`APP`], and the web that
/// lists it as a sender there.
fn install_listed_app(env: &PocketIc, library: Library, ii: Principal) -> (Principal, Web) {
    let app = install_app(
        env,
        library,
        &AppConfig {
            sender: ii,
            origin: APP,
            derivation_origin: None,
        },
    );
    let web = Web {
        sender_lists: vec![(APP.into(), vec![app])],
        ..Web::default()
    };
    (app, web)
}

/// A held notification stays in the outbox until its delay is over, then goes
/// out like any other.
fn delivers_once_the_delay_is_over(library: Library) {
    let env = env();
    let ii = install_ii(&env);
    let user = sign_up(&env, ii, APP);
    let (app, web) = install_listed_app(&env, library, ii);

    send_held(&env, app, user.principal, "held", "Held", DELAY);
    let pushed = web.run_for(&env, DELAY.as_secs() - 5);

    assert_eq!(
        pushed,
        Vec::<String>::new(),
        "pushed before the delay was over"
    );
    assert_eq!(inbox(&env, ii, &user), vec![]);

    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert!(
        pushed.iter().any(|url| url == PUSH_ENDPOINT),
        "Internet Identity pushed to {pushed:?}"
    );
    let entry = only_entry(&env, ii, &user);
    assert_eq!(
        pull_through_ii(&env, ii, &user, app, entry.id),
        Some(Content {
            title: "Held".into(),
            body: None,
            url: Some(format!("{APP}/inbox")),
            dismissed: false,
        })
    );
    assert_eq!(status(&env, app).backlog, 0);
}

/// Dismissed while its delay runs, a held notification never reaches Internet
/// Identity.
fn sends_nothing_dismissed_while_held(library: Library) {
    let env = env();
    let ii = install_ii(&env);
    let user = sign_up(&env, ii, APP);
    let (app, web) = install_listed_app(&env, library, ii);

    send_held(&env, app, user.principal, "held", "Held", DELAY);
    let pushed = web.run_for(&env, DELAY.as_secs() / 2);
    dismiss(&env, app, user.principal, "held");
    let pushed = [pushed, web.run_for(&env, DELIVERY_SECONDS)].concat();

    assert_eq!(pushed, Vec::<String>::new());
    assert_eq!(inbox(&env, ii, &user), vec![]);
    assert_eq!(status(&env, app).backlog, 0);
}

/// Sent again under its key without a delay, a held notification goes out
/// at once with the new content, well before its delay is over.
fn sends_a_held_one_now_when_resent_without_a_delay(library: Library) {
    let env = env();
    let ii = install_ii(&env);
    let user = sign_up(&env, ii, APP);
    let (app, web) = install_listed_app(&env, library, ii);
    let long_delay = Duration::from_secs(10 * 60);

    send_held(&env, app, user.principal, "held", "Held", long_delay);
    send(&env, app, user.principal, "held", "Now", None);
    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert!(
        pushed.iter().any(|url| url == PUSH_ENDPOINT),
        "Internet Identity pushed to {pushed:?}"
    );
    let entry = only_entry(&env, ii, &user);
    assert_eq!(
        pull_through_ii(&env, ii, &user, app, entry.id),
        Some(Content {
            title: "Now".into(),
            body: None,
            url: Some(format!("{APP}/inbox")),
            dismissed: false,
        })
    );
    assert_eq!(status(&env, app).backlog, 0);
}

/// Internet Identity refuses a recipient with no account at the app: the
/// notification is dropped and the recipient paused, so the next send to them
/// is not queued, until the app resumes them.
fn pauses_a_refused_recipient_until_resumed(library: Library) {
    let env = env();
    let ii = install_ii(&env);
    let (app, web) = install_listed_app(&env, library, ii);
    let stranger = Principal::from_slice(&[9; 29]);

    send(&env, app, stranger, "first", "Hello", None);
    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert_eq!(pushed, Vec::<String>::new());
    assert_eq!(
        status(&env, app),
        Status {
            backlog: 0,
            misconfigured: None,
            paused: 0
        },
        "refused and dropped"
    );

    send(&env, app, stranger, "second", "Again", None);

    assert_eq!(
        status(&env, app),
        Status {
            backlog: 0,
            misconfigured: None,
            paused: 1
        },
        "not queued while paused"
    );

    resume(&env, app, stranger);
    send(&env, app, stranger, "third", "Once more", None);

    assert_eq!(status(&env, app).backlog, 1, "queued once resumed");
}

/// How long the library's timers take to hand reports to the handler.
const REPORT_SECONDS: u64 = 5;

fn report(kind: &str, value: &str) -> Report {
    Report {
        kind: kind.into(),
        value: Some(value.into()),
    }
}

/// An error `send` fixes reaches the app's handler from the library's timer,
/// and the notification goes out as fixed.
fn hands_an_error_to_the_handler_after_the_send(library: Library) {
    let env = env();
    let ii = install_ii(&env);
    let user = sign_up(&env, ii, APP);
    let (app, web) = install_listed_app(&env, library, ii);

    send(&env, app, user.principal, "blank", "", None);

    assert_eq!(reports(&env, app), vec![], "reported inside the send");
    assert_eq!(status(&env, app).backlog, 1, "the send was rolled back");
    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert_eq!(reports(&env, app), vec![report("titleempty", "")]);
    assert!(
        pushed.iter().any(|url| url == PUSH_ENDPOINT),
        "Internet Identity pushed to {pushed:?}"
    );
    let entry = only_entry(&env, ii, &user);
    assert_eq!(
        pull_through_ii(&env, ii, &user, app, entry.id),
        Some(Content {
            title: "".into(),
            body: None,
            url: Some(format!("{APP}/inbox")),
            dismissed: false,
        })
    );
}

/// A handler that traps loses the report it trapped on and nothing else: the
/// send stays, and later errors still reach it. The Motoko library hands each
/// report over in a message of its own, so the rest of that batch reaches it
/// too; the Rust library hands a batch over in one timer, which the trap rolls
/// back whole.
fn keeps_sending_and_reporting_past_a_trapping_handler(library: Library) {
    let env = env();
    let ii = install_ii(&env);
    let user = sign_up(&env, ii, APP);
    let (app, web) = install_listed_app(&env, library, ii);

    send(
        &env,
        app,
        user.principal,
        "trap",
        "trap\tthen",
        Some("b\u{0}"),
    );
    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert!(
        pushed.iter().any(|url| url == PUSH_ENDPOINT),
        "Internet Identity pushed to {pushed:?}"
    );
    let entry = only_entry(&env, ii, &user);
    assert_eq!(
        pull_through_ii(&env, ii, &user, app, entry.id),
        Some(Content {
            title: "trap then".into(),
            body: Some("b".into()),
            url: Some(format!("{APP}/inbox")),
            dismissed: false,
        })
    );
    let after_trap = match library {
        Library::Rust => vec![],
        _ => vec![report("bodycharacters", "b\u{0}")],
    };
    assert_eq!(reports(&env, app), after_trap);

    send(&env, app, user.principal, "later", "", None);
    web.run_for(&env, REPORT_SECONDS);

    assert_eq!(
        reports(&env, app),
        [after_trap, vec![report("titleempty", "")]].concat()
    );
}

/// An app on the published Motoko 0.3.2 upgrades to the current library with
/// `NotificationState.drop03`, which drops what 0.3 kept, and sends again.
#[test]
fn motoko_upgrades_from_0_3() {
    let env = env();
    let ii = install_ii(&env);
    let user = sign_up(&env, ii, APP);
    let (app, web) = install_listed_app(&env, Library::Motoko03, ii);

    send(
        &env,
        app,
        user.principal,
        "before",
        "Before",
        Some("On 0.3"),
    );
    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert!(
        pushed.iter().any(|url| url == PUSH_ENDPOINT),
        "Internet Identity pushed to {pushed:?} for the 0.3 app"
    );
    let before = only_entry(&env, ii, &user);

    upgrade_app(&env, Library::MotokoFrom03, app);

    assert_eq!(
        pull_as(&env, app, user.principal, before.id),
        None,
        "the upgrade kept what 0.3 held"
    );
    assert_eq!(
        status(&env, app),
        Status {
            backlog: 0,
            misconfigured: None,
            paused: 0
        }
    );
    send(&env, app, user.principal, "after", "After", Some("On 0.4"));
    let pushed = web.run_for(&env, DELIVERY_SECONDS);

    assert!(
        pushed.iter().any(|url| url == PUSH_ENDPOINT),
        "Internet Identity pushed to {pushed:?} after the upgrade"
    );
    let entries = inbox(&env, ii, &user);
    let after = entries
        .iter()
        .find(|entry| entry.id != before.id)
        .unwrap_or_else(|| panic!("no entry after the upgrade in {entries:?}"));
    assert_eq!(after.canister_id, app);
    let content = Content {
        title: "After".into(),
        body: Some("On 0.4".into()),
        url: Some(format!("{APP}/inbox")),
        dismissed: false,
    };
    assert_eq!(
        pull_through_ii(&env, ii, &user, app, after.id),
        Some(content.clone())
    );
    assert_eq!(pull_as(&env, app, user.principal, after.id), Some(content));
    assert_eq!(status(&env, app).backlog, 0);
}
