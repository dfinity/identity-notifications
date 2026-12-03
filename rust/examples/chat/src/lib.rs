//! A chat in channels, to try Internet Identity notifications end to end.
//!
//! There is a main channel everyone is put in on their first sign-in, and
//! public channels anyone can create, join and leave. Every message notifies
//! the channel's other members. One whose page shows that channel is notified
//! 30 seconds later, unless they read the message first.
//! Each member has one notification per channel, which the newest message
//! replaces, and a read position there that every device of theirs counts
//! unread messages from. Channels are deleted a day after they are created,
//! and messages in the main channel a day after they are sent. Members can
//! claim a name, unique among the names claimed. The canister serves its own
//! frontend, and lists itself as the one canister allowed to notify for its
//! origin.

use candid::{CandidType, Deserialize, Principal};
use channels::{ChannelId, Channels, Deleted, Posted, Refused, Seq, MAIN};
use ic_asset_certification::{Asset, AssetConfig, AssetEncoding, AssetFallbackConfig, AssetRouter};
use ic_cdk::api::{canister_self, certified_data_set, data_certificate, msg_caller, time, trap};
use ic_cdk::{init, post_upgrade, pre_upgrade, query, update};
use ic_http_certification::{HttpRequest, HttpResponse, StatusCode};
use ic_stable_structures::memory_manager::{MemoryId, MemoryManager, VirtualMemory};
use ic_stable_structures::{DefaultMemoryImpl, StableBTreeMap};
use identity_notifications as notifications;
use identity_notifications::{Memories, Metrics, Notification, Value};
use include_dir::{include_dir, Dir};
use std::cell::RefCell;
use std::time::Duration;

mod channels;
mod names;

type Memory = VirtualMemory<DefaultMemoryImpl>;

/// The library's memories are 0 to 2, 6 and 11. Memories 4 and 5 hold data
/// this version does not read, so nothing here reuses them.
const NAMES_MEMORY: MemoryId = MemoryId::new(3);
/// The channels, written out before an upgrade and read back after it.
const CHANNELS_MEMORY: MemoryId = MemoryId::new(7);
/// Who has signed in before, so only a first sign-in joins the main channel.
const ARRIVED_MEMORY: MemoryId = MemoryId::new(8);
/// Who holds each name, by the key names are compared under.
const NAME_OWNERS_MEMORY: MemoryId = MemoryId::new(9);
/// The next suffix to try for each name, by its key.
const NAME_SUFFIXES_MEMORY: MemoryId = MemoryId::new(10);

/// How often channels and main channel messages a day old are deleted.
const PRUNE_INTERVAL: Duration = Duration::from_secs(60 * 60);

// The endpoints Internet Identity calls: the content of a notification this
// canister sent, and the reports that one was shown and acted on.
notifications::endpoints!();

/// The canisters Internet Identity accepts notifications for this origin from.
/// This canister sends its own, so it lists itself.
const NOTIFICATION_SENDERS_PATH: &str = "/.well-known/ii-notification-senders";

/// What this app is made of, for an agent that wants to use it: one canister,
/// this one. Serving it opts the app into ICP MCP under the App Operator
/// Terms; see the README.
const IC_ARCHITECTURE_PATH: &str = "/.well-known/ic-architecture";

/// The guide an agent reads after the Candid interface: what the types do not
/// say. Kept beside the code so a change to one is a change to the other.
const API_DOC: &str = include_str!("../api_doc.md");

static ASSET_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/dist");

thread_local! {
    static CHANNELS: RefCell<Channels> = RefCell::new(Channels::new(0));
    static ASSETS: RefCell<AssetRouter<'static>> = RefCell::new(AssetRouter::new());
    /// The `ic_env` cookie the page is certified with, to tell when the
    /// canister's variables have changed since.
    static ENV_COOKIE: RefCell<String> = const { RefCell::new(String::new()) };
    static MEMORIES: RefCell<MemoryManager<DefaultMemoryImpl>> =
        RefCell::new(MemoryManager::init(DefaultMemoryImpl::default()));
    /// Who is called what: a name is a fact about an identity, kept for as
    /// long as the canister is.
    static NAMES: RefCell<StableBTreeMap<Principal, String, Memory>> = RefCell::new(
        StableBTreeMap::init(MEMORIES.with_borrow(|manager| manager.get(NAMES_MEMORY))),
    );
    /// The channels as Candid, under one key, between `pre_upgrade` and
    /// `post_upgrade`: they are small enough to write out whole.
    static SAVED_CHANNELS: RefCell<StableBTreeMap<u8, Vec<u8>, Memory>> = RefCell::new(
        StableBTreeMap::init(MEMORIES.with_borrow(|manager| manager.get(CHANNELS_MEMORY))),
    );
    /// When each identity first signed in.
    static ARRIVED: RefCell<StableBTreeMap<Principal, u64, Memory>> = RefCell::new(
        StableBTreeMap::init(MEMORIES.with_borrow(|manager| manager.get(ARRIVED_MEMORY))),
    );
    /// The names taken, so a claim looks a name up rather than reading
    /// every name there is.
    static NAME_OWNERS: RefCell<StableBTreeMap<String, Principal, Memory>> = RefCell::new(
        StableBTreeMap::init(MEMORIES.with_borrow(|manager| manager.get(NAME_OWNERS_MEMORY))),
    );
    /// Where the suffixes for a taken name go on from, so the next Alice is a
    /// lookup or two away however many Alices there are.
    static NAME_SUFFIXES: RefCell<StableBTreeMap<String, u64, Memory>> = RefCell::new(
        StableBTreeMap::init(MEMORIES.with_borrow(|manager| manager.get(NAME_SUFFIXES_MEMORY))),
    );
}

#[init]
fn init() {
    CHANNELS.with_borrow_mut(|channels| *channels = Channels::new(time()));
    start();
}

/// The channels live on the heap and are written to stable memory for the
/// upgrade. The names, who arrived and the notification library's state are
/// in stable memory and only need their handles back.
#[pre_upgrade]
fn pre_upgrade() {
    let saved =
        CHANNELS.with_borrow(|channels| candid::encode_one(channels).expect("the channels encode"));
    SAVED_CHANNELS.with_borrow_mut(|memory| memory.insert(0, saved));
}

#[post_upgrade]
fn post_upgrade() {
    let saved = SAVED_CHANNELS.with_borrow_mut(|memory| memory.remove(&0));
    let channels = match saved.map(|saved| candid::decode_one::<Channels>(&saved)) {
        Some(Ok(channels)) => channels,
        // Channels saved in a form this version does not read start over, and
        // so does who has arrived, so everyone's next sign-in puts them back
        // in the main channel.
        Some(Err(_)) => {
            ARRIVED.with_borrow_mut(|arrived| arrived.clear_new());
            Channels::new(time())
        }
        None => Channels::new(time()),
    };
    CHANNELS.with_borrow_mut(|current| *current = channels);
    index_names();
    start();
}

/// Fills the index of taken names from the names, where it is empty and
/// names are not: it is kept beside them from the first claim on.
fn index_names() {
    if NAME_OWNERS.with_borrow(|owners| !owners.is_empty()) {
        return;
    }
    NAMES.with_borrow(|names| {
        NAME_OWNERS.with_borrow_mut(|owners| {
            for entry in names.iter() {
                owners.insert(names::key(&entry.value()), *entry.key());
            }
        })
    });
}

/// What both a fresh install and an upgrade set up: the frontend, the
/// notification library and the hourly pruning, none of which an upgrade
/// keeps.
fn start() {
    init_assets();
    MEMORIES.with_borrow(|manager| {
        notifications::init(
            manager,
            Memories {
                entries: MemoryId::new(0),
                content: MemoryId::new(1),
                metrics: MemoryId::new(2),
                state: MemoryId::new(6),
                pauses: MemoryId::new(11),
            },
            None,
        )
    });
    ic_cdk_timers::set_timer_interval(PRUNE_INTERVAL, || async {
        prune();
        recertify_if_env_changed();
    });
}

/// Certifies the assets again where the `PUBLIC_` variables changed since
/// they were certified: a settings update changes them without an upgrade.
fn recertify_if_env_changed() {
    if ENV_COOKIE.with_borrow(|certified| *certified != env_cookie()) {
        init_assets();
    }
}

/// Deletes what is a day old, and the notifications about deleted channels.
fn prune() {
    let deleted = CHANNELS.with_borrow_mut(|channels| channels.prune(time()));
    for Deleted { channel, members } in deleted {
        for member in members {
            notifications::dismiss(member, &channel_key(channel));
        }
    }
}

/// A change to the channels by a signed-in caller, after deleting what is a
/// day old, so nothing past its day is joined, written to or counted.
fn change<T>(apply: impl FnOnce(&mut Channels, Principal, u64) -> Result<T, Refused>) -> T {
    let who = signed_in_caller();
    prune();
    CHANNELS
        .with_borrow_mut(|channels| apply(channels, who, time()))
        .unwrap_or_else(|refused| trap(refused.message()))
}

// ===== Signing in and out =====

/// Called by the page on every sign-in. Somebody signing in can be reached
/// again, so a pause Internet Identity's refusal put them in ends. The first
/// one puts the caller in the main channel; later ones change nothing, so
/// somebody who left it stays out.
#[update]
fn arrive() {
    let who = signed_in_caller();
    notifications::resume(who);
    if ARRIVED.with_borrow(|arrived| arrived.contains_key(&who)) {
        return;
    }
    change(|channels, who, now| channels.join(MAIN, who, now));
    ARRIVED.with_borrow_mut(|arrived| arrived.insert(who, time()));
}

/// Called by the page once it has turned notifications on for the caller:
/// they can be reached again, so a pause Internet Identity's refusal put them
/// in ends.
#[update]
fn resume_notifications() {
    notifications::resume(signed_in_caller());
}

/// Takes the caller out of every channel, which is what stops their
/// notifications, and forgets their arrival, so their next sign-in is a first
/// one again.
#[update]
fn leave_all() {
    let left = change(|channels, who, _| Ok(channels.leave_all(who)));
    let who = msg_caller();
    for channel in left {
        notifications::dismiss(who, &channel_key(channel));
    }
    ARRIVED.with_borrow_mut(|arrived| arrived.remove(&who));
}

// ===== Channels =====

/// Creates a public channel with the caller in it, and returns its id.
#[update]
fn create_channel(name: String) -> ChannelId {
    change(|channels, who, now| channels.create(&name, who, now))
}

/// Joins a channel, which is what makes the caller a recipient of what others
/// send there. Nothing happens for somebody already in.
#[update]
fn join(channel: ChannelId) {
    change(|channels, who, now| channels.join(channel, who, now));
}

/// Leaves a channel, so the caller stops being notified of it.
#[update]
fn leave(channel: ChannelId) {
    if change(|channels, who, _| Ok(channels.leave(channel, who))) {
        notifications::dismiss(msg_caller(), &channel_key(channel));
    }
}

/// Posts a message and notifies the channel's other members: at once where
/// they are not looking at it, and after [`VIEWER_DELAY`] where they are, so
/// their page can mark it read and dismiss the notification first.
#[update]
fn send(channel: ChannelId, text: String) {
    let posted = change(|channels, who, now| channels.post(channel, who, &text, now));
    for recipient in &posted.recipients {
        notifications::send(*recipient, notification_of(&posted));
    }
    for viewer in &posted.viewers {
        notifications::send(
            *viewer,
            Notification {
                delay: Some(VIEWER_DELAY),
                ..notification_of(&posted)
            },
        );
    }
}

/// The caller has read the channel up to message `up_to`, by its number, or
/// up to the newest where it is absent. Their notification for the channel is dismissed unless
/// a message from somebody else came in after that. Nothing is recorded for
/// somebody who is not in the channel.
#[update]
fn mark_read(channel: ChannelId, up_to: Option<Seq>) {
    let unread = change(|channels, who, now| Ok(channels.read(channel, who, up_to, now)));
    if unread == Some(0) {
        notifications::dismiss(msg_caller(), &channel_key(channel));
    }
}

/// The caller's page shows the channel. The page calls it every 30 seconds,
/// and at once when it opens a channel or regains focus, while it is visible,
/// focused and had input in the last minute; for [`channels::LOOKING_NS`]
/// after, a notification of a new message there is held for up to
/// [`VIEWER_DELAY`].
/// Nothing is recorded for somebody who is not in the channel.
#[update]
fn looking_at(channel: ChannelId) {
    change(|channels, who, now| {
        channels.look(channel, who, now);
        Ok(())
    });
}

/// A channel as the list of channels shows it, for the caller.
#[derive(Clone, Debug, CandidType, Deserialize)]
pub struct ChannelSummary {
    pub id: ChannelId,
    pub name: String,
    pub created_at: u64,
    /// When the channel is deleted; none for the main channel.
    pub expires_at: Option<u64>,
    pub member_count: u64,
    /// The newest message's number; zero for none yet.
    pub newest_seq: Seq,
    pub is_member: bool,
    /// Messages from others after the caller's read position.
    pub unread: u64,
}

/// Every channel, the main one first, then the newest first.
#[query]
fn channels() -> Vec<ChannelSummary> {
    let caller = msg_caller();
    CHANNELS.with_borrow(|channels| {
        let mut summaries: Vec<ChannelSummary> = channels
            .channels
            .iter()
            .map(|(id, channel)| ChannelSummary {
                id: *id,
                name: channel.name.clone(),
                created_at: channel.created_at,
                expires_at: channels::expires_at(*id, channel),
                member_count: channel.members.len() as u64,
                newest_seq: channel.newest_seq(),
                is_member: channel.is_member(caller),
                unread: channel.unread_by(caller) as u64,
            })
            .collect();
        summaries.sort_by_key(|summary| (summary.id != MAIN, std::cmp::Reverse(summary.id)));
        summaries
    })
}

#[derive(Clone, Debug, CandidType, Deserialize)]
pub struct MemberView {
    pub who: Principal,
    pub joined_at: u64,
}

/// One channel, whole.
#[derive(Clone, Debug, CandidType, Deserialize)]
pub struct ChannelView {
    pub id: ChannelId,
    pub name: String,
    pub created_at: u64,
    pub expires_at: Option<u64>,
    pub members: Vec<MemberView>,
    /// The newest 100, oldest first.
    pub messages: Vec<channels::Message>,
    /// The claimed names of the members and of whoever wrote a message here.
    pub names: Vec<(Principal, String)>,
    /// The number of the newest message the caller has read here; zero for
    /// none.
    pub read_up_to: Seq,
}

/// A channel with the names of everyone in it or heard in it; none for a
/// channel that does not exist, or no longer does.
#[query]
fn channel(id: ChannelId) -> Option<ChannelView> {
    let caller = msg_caller();
    let channel = CHANNELS.with_borrow(|channels| channels.get(id).cloned())?;
    let mut named: Vec<Principal> = channel
        .members
        .keys()
        .copied()
        .chain(channel.messages.iter().map(|message| message.from))
        .collect();
    named.sort();
    named.dedup();
    Some(ChannelView {
        id,
        name: channel.name.clone(),
        created_at: channel.created_at,
        expires_at: channels::expires_at(id, &channel),
        read_up_to: channel
            .member(caller)
            .map(|member| member.read_up_to)
            .unwrap_or(0),
        members: {
            let mut members: Vec<MemberView> = channel
                .members
                .iter()
                .map(|(who, member)| MemberView {
                    who: *who,
                    joined_at: member.joined_at,
                })
                .collect();
            members.sort_by_key(|member| member.joined_at);
            members
        },
        names: named
            .into_iter()
            .filter_map(|who| name_of(who).map(|name| (who, name)))
            .collect(),
        messages: channel.messages,
    })
}

// ===== Names =====

/// Claims a name for the caller, replacing the one they had: the name as
/// written where nobody else has it, else the first free `name_1`, `name_2`,
/// … Returns the name given. Names are kept across upgrades.
#[update]
fn claim_name(wanted: String) -> String {
    let who = signed_in_caller();
    let Some(assigned) = NAME_OWNERS.with_borrow(|owners| {
        NAME_SUFFIXES.with_borrow(|suffixes| {
            names::assign(
                &wanted,
                |key| {
                    owners
                        .get(&key.to_string())
                        .is_some_and(|owner| owner != who)
                },
                |key| suffixes.get(&key.to_string()).unwrap_or(1),
            )
        })
    }) else {
        trap("a name needs at least one character");
    };
    let previous = NAMES.with_borrow_mut(|names| names.insert(who, assigned.name.clone()));
    NAME_OWNERS.with_borrow_mut(|owners| {
        if let Some(previous) = previous {
            let previous = names::key(&previous);
            if owners.get(&previous) == Some(who) {
                owners.remove(&previous);
            }
        }
        owners.insert(names::key(&assigned.name), who);
    });
    if let Some((key, next)) = assigned.next_suffix {
        NAME_SUFFIXES.with_borrow_mut(|suffixes| suffixes.insert(key, next));
    }
    assigned.name
}

fn name_of(who: Principal) -> Option<String> {
    NAMES.with_borrow(|names| names.get(&who))
}

// ===== Notifications =====

/// What every member has one notification per channel under: a new message
/// replaces the notification of the last, and reading the channel dismisses it.
fn channel_key(channel: ChannelId) -> String {
    format!("channel-{channel}")
}

/// Where a channel opens in the app: the main channel at the root, every other
/// one under `/c/`.
fn channel_path(channel: ChannelId) -> String {
    if channel == MAIN {
        "/".to_string()
    } else {
        format!("/c/{channel}")
    }
}

/// How long a message notification is worth delivering: a day, the most
/// Internet Identity keeps one for. It carries the newest message, so a device
/// that was offline still learns the channel moved on.
const MESSAGE_EXPIRY: Duration = Duration::from_nanos(channels::LIFETIME_NS);

/// How long a notification to a member looking at the channel is held: how
/// long they can look away before their other devices are notified. Longer
/// than the page takes to show a message and mark it read, which dismisses
/// the notification while it is held.
const VIEWER_DELAY: Duration = Duration::from_secs(30);

/// The notification about a message, the same for every recipient.
fn notification_of(posted: &Posted) -> Notification {
    let from = posted.message.from;
    let name = name_of(from);
    let author = name.clone().unwrap_or_else(|| short(from));
    let mut metadata = vec![
        // The writer, whose avatar the app's service worker draws as the
        // notification's icon, and the channel a reply from it goes to.
        ("sender".to_string(), Value::Text(from.to_text())),
        (
            "channel".to_string(),
            Value::Text(posted.channel.to_string()),
        ),
        // The message's number: a reply from the notification marks the
        // channel read up to it, and not past what was shown.
        (
            "seq".to_string(),
            Value::Text(posted.message.seq.to_string()),
        ),
    ];
    if let Some(name) = name {
        metadata.push(("name".to_string(), Value::Text(name)));
    }
    Notification {
        // Internet Identity puts this app's name in front of the title, so
        // the title itself names who wrote it and where.
        title: format!("{author} in #{}", posted.channel_name),
        body: Some(posted.message.text.clone()),
        // A path: the library puts the configured origin in front of it.
        url: Some(channel_path(posted.channel)),
        key: Some(channel_key(posted.channel)),
        expires_in: Some(MESSAGE_EXPIRY),
        metadata: Some(metadata),
        ..Default::default()
    }
}

/// The notification library's delivery counts, an hour per bucket. Beside
/// counts they carry only funnel names, and this app names none; the
/// library's recent errors, which hold user data, stay inside.
#[query]
fn notification_stats() -> Metrics {
    notifications::metrics()
}

/// What the notification library is configured with, read from the canister's
/// environment as the library reads it. The library notes a misconfiguration
/// when a send hits one, and clears the note only once Internet Identity
/// accepts a notification, so the note outlasts a fix until then; this is
/// what says whether one still stands.
#[derive(Clone, Debug, CandidType, Deserialize)]
pub struct NotificationConfig {
    /// `notification_origin`, where it is set and not empty.
    pub origin: Option<String>,
    /// `notification_sender`, where it is set and a principal.
    pub sender: Option<Principal>,
}

#[query]
fn notification_config() -> NotificationConfig {
    NotificationConfig {
        origin: configured_origin(),
        sender: environment("notification_sender")
            .and_then(|sender| Principal::from_text(sender).ok()),
    }
}

/// What the Candid interface does not say: units, who may call what, what
/// cannot be undone. For an agent, after the interface and before a call.
#[query]
fn get_api_doc() -> String {
    API_DOC.to_string()
}

/// The variables the page reads, as the asset canister serves them: the
/// network's root key and every variable whose name starts with `PUBLIC_`,
/// in the `ic_env` cookie that `@icp-sdk/core/agent/canister-env` reads.
fn env_cookie() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        use ic_cdk::api::{env_var_count, env_var_name, env_var_value, root_key};

        /// Where the cookie names this canister, as icp-cli names a canister
        /// of the project: by the name `icp.yaml` gives it.
        const OWN_ID_VARIABLE: &str = "PUBLIC_CANISTER_ID:notification_chat";

        let mut public: Vec<(String, String)> = (0..env_var_count())
            .map(env_var_name)
            .filter(|name| name.starts_with("PUBLIC_"))
            .map(|name| {
                let value = env_var_value(&name);
                (name, value)
            })
            .collect();
        // The page's own canister, which icp-cli names here on a deploy; set
        // where it did not, as the page reads it from nowhere else.
        if !public.iter().any(|(name, _)| name == OWN_ID_VARIABLE) {
            public.push((OWN_ID_VARIABLE.to_string(), canister_self().to_text()));
        }
        public.sort();
        ic_env_cookie(&root_key(), &public)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        ic_env_cookie(&[], &[])
    }
}

/// `ic_env=` and the URI-encoded `ic_root_key=<hex>&NAME=value&…`, as the
/// asset canister writes it.
fn ic_env_cookie(root_key: &[u8], public: &[(String, String)]) -> String {
    let hex: String = root_key.iter().map(|byte| format!("{byte:02x}")).collect();
    let entries: Vec<String> = std::iter::once(format!("ic_root_key={hex}"))
        .chain(public.iter().map(|(name, value)| format!("{name}={value}")))
        .collect();
    let encoded: String = entries
        .join("&")
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect();
    // One cookie for every path, so the page at `/c/<id>` reads the one the
    // root sets rather than one of its own.
    format!("ic_env={encoded}; Path=/; SameSite=Lax")
}

/// An environment variable the canister was deployed with, where it is set
/// and not empty.
fn environment(name: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        use ic_cdk::api::{env_var_name_exists, env_var_value};

        if env_var_name_exists(name) {
            let value = env_var_value(name);
            if !value.is_empty() {
                return Some(value);
            }
        }
        None
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = name;
        None
    }
}

fn configured_origin() -> Option<String> {
    environment("notification_origin")
}

fn signed_in_caller() -> Principal {
    let caller = msg_caller();
    if caller == Principal::anonymous() {
        trap("sign in first");
    }
    caller
}

/// A principal as the frontend shows it: its first and last groups.
fn short(principal: Principal) -> String {
    let text = principal.to_text();
    let mut groups = text.split('-');
    match (groups.next(), groups.next_back()) {
        (Some(first), Some(last)) => format!("{first}…{last}"),
        _ => text,
    }
}
// ===== The frontend =====

/// Where a request for nothing the canister has ends up: a certified 404,
/// so a gateway passes it on as one. An uncertified answer it refuses as a
/// 503, which reads as the app being down to whoever asked for a file the
/// app does not have, such as `/.well-known/ii-derivation-origin`.
const NOT_FOUND_PATH: &str = "not-found.txt";

#[query]
fn http_request(request: HttpRequest) -> HttpResponse<'static> {
    ASSETS.with_borrow(|assets| {
        assets
            .serve_asset(
                &data_certificate().expect("a query has a data certificate"),
                &request,
            )
            .unwrap_or_else(|error| trap(format!("could not serve the asset: {error}")))
    })
}

/// Readable from any origin: Internet Identity's service worker reads the
/// well-known files from its own origin before it opens a notification's link.
fn static_headers() -> Vec<(String, String)> {
    vec![("Access-Control-Allow-Origin".to_string(), "*".to_string())]
}

/// Every file under `dir`, with its path relative to the embedded root.
fn files_in(dir: &'static Dir<'static>) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = dir
        .files()
        .map(|file| {
            (
                file.path().to_string_lossy().into_owned(),
                file.contents().to_vec(),
            )
        })
        .collect();
    for subdir in dir.dirs() {
        files.extend(files_in(subdir));
    }
    files
}

fn content_type_of(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") => "text/html",
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("json") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") => "image/jpeg",
        Some("ico") => "image/x-icon",
        Some("txt") => "text/plain",
        _ => "application/octet-stream",
    }
}

/// Everything in `dist/`, the two well-known files that name this canister
/// (the sender list for Internet Identity, the architecture manifest for an
/// agent) and the not-found answer. The files naming the canister are written
/// here rather than committed, since the id is only known once it exists.
fn init_assets() {
    let id = canister_self().to_text();
    let cookie = env_cookie();
    let mut assets = Vec::new();
    let mut configs = Vec::new();

    for (path, content) in files_in(&ASSET_DIR) {
        let is_html = path.ends_with(".html");
        // Vite names everything but the page by its hash, so it never changes
        // under a URL; the page does, and is what names the rest.
        let cache = if path.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "public, no-cache, no-store"
        };
        let mut headers = static_headers();
        headers.push(("Cache-Control".to_string(), cache.to_string()));
        // The page reads the Internet Identity to sign in with from it. Part
        // of the certified response, as any header configured here.
        if is_html {
            headers.push(("Set-Cookie".to_string(), cookie.clone()));
        }
        configs.push(AssetConfig::File {
            path: path.clone(),
            content_type: Some(content_type_of(&path).to_string()),
            headers,
            // A channel's link, `/c/<id>`, is the page, which reads the id
            // from its path.
            fallback_for: if path == "index.html" {
                vec![AssetFallbackConfig {
                    scope: "/c".to_string(),
                    status_code: Some(StatusCode::OK),
                }]
            } else {
                vec![]
            },
            aliased_by: if path == "index.html" {
                vec!["/".to_string()]
            } else {
                vec![]
            },
            encodings: vec![AssetEncoding::Identity.default_config()],
        });
        assets.push(Asset::new(path, content));
    }

    for (path, json) in [
        (
            NOTIFICATION_SENDERS_PATH,
            serde_json::json!({ "senders": [id] }),
        ),
        (
            IC_ARCHITECTURE_PATH,
            serde_json::json!({
                "version": "1.0.0",
                "canisters": [{
                    "id": id,
                    "name": "notification_chat",
                    "role": "the app: its backend and its frontend",
                    "description": "a chat in channels whose messages notify through Internet Identity; call get_api_doc() first",
                }],
            }),
        ),
    ] {
        let path = path.trim_start_matches('/').to_string();
        let mut headers = static_headers();
        headers.push((
            "Cache-Control".to_string(),
            "public, no-cache, no-store".to_string(),
        ));
        configs.push(AssetConfig::File {
            path: path.clone(),
            content_type: Some("application/json".to_string()),
            headers,
            fallback_for: vec![],
            aliased_by: vec![],
            encodings: vec![AssetEncoding::Identity.default_config()],
        });
        assets.push(Asset::new(path, json.to_string().into_bytes()));
    }

    configs.push(AssetConfig::File {
        path: NOT_FOUND_PATH.to_string(),
        content_type: Some("text/plain".to_string()),
        headers: static_headers(),
        fallback_for: vec![AssetFallbackConfig {
            scope: "/".to_string(),
            status_code: Some(StatusCode::NOT_FOUND),
        }],
        aliased_by: vec![],
        encodings: vec![AssetEncoding::Identity.default_config()],
    });
    assets.push(Asset::new(NOT_FOUND_PATH, b"Not found.".to_vec()));

    ASSETS.with_borrow_mut(|router| {
        router.delete_all_assets();
        router
            .certify_assets(assets, configs)
            .unwrap_or_else(|error| trap(format!("could not certify the assets: {error}")));
        certified_data_set(router.root_hash());
    });
    ENV_COOKIE.set(cookie);
}

ic_cdk::export_candid!();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_env_cookie_is_written_as_the_asset_canister_writes_it() {
        let cookie = ic_env_cookie(
            &[0x0a, 0xff],
            &[
                (
                    "PUBLIC_II_AUTHORIZE_URL".to_string(),
                    "https://beta.id.ai/authorize".to_string(),
                ),
                (
                    "PUBLIC_II_CANISTER_ID".to_string(),
                    "fgte5-ciaaa-aaaad-aaatq-cai".to_string(),
                ),
            ],
        );
        assert_eq!(
            cookie,
            "ic_env=ic%5Froot%5Fkey%3D0aff\
             %26PUBLIC%5FII%5FAUTHORIZE%5FURL%3Dhttps%3A%2F%2Fbeta%2Eid%2Eai%2Fauthorize\
             %26PUBLIC%5FII%5FCANISTER%5FID%3Dfgte5%2Dciaaa%2Daaaad%2Daaatq%2Dcai\
             ; Path=/; SameSite=Lax"
        );
    }

    #[test]
    fn a_principal_is_shortened_to_its_ends() {
        let principal = Principal::from_text("rdmx6-jaaaa-aaaaa-aaadq-cai").unwrap();
        assert_eq!(short(principal), "rdmx6…cai");
        assert_eq!(short(Principal::anonymous()), "2vxsx…fae");
    }

    /// Writes `chat.did` beside the crate with `BLESS=1`, so the interface in
    /// the repo is the one the code exports rather than one somebody hand-edited.
    #[test]
    fn candid_is_up_to_date() {
        let exported = __export_service();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("chat.did");

        if std::env::var("BLESS").is_ok() {
            std::fs::write(&path, &exported).expect("writing chat.did");
        }

        let committed = std::fs::read_to_string(&path).expect("chat.did should exist");
        assert_eq!(
            committed.trim(),
            exported.trim(),
            "chat.did is stale: rerun with BLESS=1"
        );
    }
}
