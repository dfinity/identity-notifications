//! A notification from each library's test app through the latest Internet
//! Identity release: sent, flushed, accepted, pushed to the browser, and pulled
//! back as the recipient, before and after the app is upgraded.

use candid::Principal;
use identity_notifications_e2e::*;
use pocket_ic::PocketIc;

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
            misconfigured: None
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
            misconfigured: Some("not_authorized_sender".into())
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
