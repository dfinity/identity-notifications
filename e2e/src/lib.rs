//! Drives the latest Internet Identity release and a test app in PocketIC.
//!
//! Internet Identity is reached through the handful of its methods a
//! notification passes through, with the types copied from its candid
//! interface: only the fields these tests read or must send, which candid
//! subtyping lets a reply carry more of. The flows (sign-in, consent, Web Push
//! subscription, outcall answers) follow Internet Identity's own integration
//! tests.

use candid::{CandidType, Deserialize, Principal};
use pocket_ic::common::rest::{
    CanisterHttpMethod, CanisterHttpReply, CanisterHttpResponse, MockCanisterHttpResponse,
    RawEffectivePrincipal, RawSenderInfo,
};
use pocket_ic::{call_candid_as, query_candid_as, PocketIc, PocketIcBuilder};
use serde_bytes::ByteBuf;
use std::path::PathBuf;
use std::sync::Once;
use std::time::Duration;

pub type CanisterId = Principal;
pub type AnchorNumber = u64;

/// Where `prepare.sh` puts what the tests run.
fn cache() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".cache")
}

fn read_cached(name: &str) -> Vec<u8> {
    let path = cache().join(name);
    std::fs::read(&path)
        .unwrap_or_else(|_| panic!("{} is missing: run e2e/prepare.sh first", path.display()))
}

/// Which library a test app is built on.
#[derive(Clone, Copy, Debug)]
pub enum Library {
    Rust,
    Motoko,
    /// The published Motoko 0.3.2, which kept its state as stable fields of
    /// the actor.
    Motoko03,
    /// [`Library::Motoko`]'s app with the migration that drops 0.3's fields.
    MotokoFrom03,
}

impl Library {
    pub fn wasm(self) -> Vec<u8> {
        read_cached(match self {
            Library::Rust => "rust_app.wasm",
            Library::Motoko => "motoko_app.wasm",
            Library::Motoko03 => "motoko_03_app.wasm",
            Library::MotokoFrom03 => "motoko_from_03_app.wasm",
        })
    }
}

static PRINT_RELEASE: Once = Once::new();

/// A PocketIC instance with the subnets Internet Identity runs on: its own,
/// which holds the threshold keys its Web Push signatures need, and the NNS.
pub fn env() -> PocketIc {
    PRINT_RELEASE.call_once(|| {
        let tag = std::fs::read_to_string(cache().join("internet_identity.tag"))
            .unwrap_or_else(|_| "unknown".into());
        println!("Internet Identity release: {}", tag.trim());
    });
    std::env::set_var("POCKET_IC_BIN", cache().join("pocket-ic"));
    PocketIcBuilder::new()
        .with_ii_subnet()
        .with_nns_subnet()
        .build()
}

// ---------------------------------------------------------------------------
// Internet Identity's candid types, as far as these tests use them.

#[derive(CandidType, Default)]
struct InternetIdentityInit {
    captcha_config: Option<CaptchaConfig>,
    notifications_enabled: Option<bool>,
}

#[derive(CandidType)]
struct CaptchaConfig {
    max_unsolved_captchas: u64,
    captcha_trigger: CaptchaTrigger,
}

#[derive(CandidType)]
enum CaptchaTrigger {
    Static(StaticCaptchaTrigger),
}

#[derive(CandidType)]
enum StaticCaptchaTrigger {
    CaptchaDisabled,
}

#[derive(CandidType, Deserialize)]
struct Challenge {
    challenge_key: String,
}

#[derive(CandidType)]
struct ChallengeResult {
    key: String,
    chars: String,
}

#[derive(CandidType)]
#[allow(non_camel_case_types)]
enum Purpose {
    authentication,
}

#[derive(CandidType)]
#[allow(non_camel_case_types)]
enum KeyType {
    unknown,
}

#[derive(CandidType)]
#[allow(non_camel_case_types)]
enum DeviceProtection {
    unprotected,
}

#[derive(CandidType)]
struct DeviceData {
    pubkey: ByteBuf,
    alias: String,
    credential_id: Option<ByteBuf>,
    aaguid: Option<ByteBuf>,
    purpose: Purpose,
    key_type: KeyType,
    protection: DeviceProtection,
    origin: Option<String>,
    metadata: Option<Vec<(String, MetadataValue)>>,
}

#[derive(CandidType)]
#[allow(non_camel_case_types, dead_code)]
enum MetadataValue {
    string(String),
}

#[derive(CandidType, Deserialize, Debug)]
#[allow(non_camel_case_types)]
enum RegisterResponse {
    registered { user_number: AnchorNumber },
    canister_full,
    bad_challenge,
    device_already_used,
}

#[derive(CandidType)]
enum BrowserBrand {
    Chrome,
}

#[derive(CandidType)]
enum OperatingSystem {
    Macos,
}

#[derive(CandidType)]
enum FormFactor {
    Desktop,
}

#[derive(CandidType)]
struct BrowserDescription {
    brand: BrowserBrand,
    os: OperatingSystem,
    form_factor: FormFactor,
    model: Option<String>,
}

#[derive(CandidType)]
struct PrepareAccountSessionRequest {
    identity_number: AnchorNumber,
    origin: String,
    account_number: Option<u64>,
    session_key: ByteBuf,
    browser_description: BrowserDescription,
    current_browser_key: ByteBuf,
    next_browser_key: ByteBuf,
    current_browser_key_signature: ByteBuf,
    next_browser_key_signature: ByteBuf,
    permissions: Option<Vec<String>>,
    valid_for: Option<u64>,
    max_idle: Option<u64>,
}

#[derive(CandidType, Deserialize, Debug)]
struct PrepareAccountSessionResponse {
    account_principal: Principal,
}

#[derive(CandidType)]
struct NotificationGrantConsentRequest {
    anchor_number: AnchorNumber,
    origin: String,
}

#[derive(CandidType, Deserialize, Debug)]
struct PrepareWebPushSubscriptionResponse {
    transport_public_key: ByteBuf,
}

#[derive(CandidType, Deserialize, Debug)]
enum PrepareWebPushSubscriptionResult {
    Ok(PrepareWebPushSubscriptionResponse),
    Pending,
    Err(candid::Reserved),
}

#[derive(CandidType)]
struct SetWebPushSubscriptionRequest {
    anchor_number: AnchorNumber,
    endpoint: String,
    p256dh: ByteBuf,
    transport_key: ByteBuf,
    sealed_auth: ByteBuf,
}

#[derive(CandidType)]
struct PrepareNotificationDelegationRequest {
    anchor_number: AnchorNumber,
    origin: String,
    account_number: Option<u64>,
    session_key: ByteBuf,
}

#[derive(CandidType, Deserialize, Debug)]
struct PrepareNotificationDelegationResponse {
    user_key: ByteBuf,
    sender_info: ByteBuf,
}

#[derive(CandidType)]
struct GetNotificationRequest {
    anchor_number: AnchorNumber,
    browser_id: u32,
    inbox_notification_id: u64,
}

#[derive(CandidType, Deserialize, Debug)]
struct GetNotificationResponse {
    notification: Option<NotificationToShow>,
}

/// An entry of a browser's inbox: the app notification a wake-up names.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct NotificationToShow {
    pub origin: Option<String>,
    pub canister_id: Principal,
    pub id: u64,
}

/// What a test app answers a content pull with.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Content {
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub dismissed: bool,
}

/// An error a test app's handler kept: its kind in lower case, without
/// Motoko's `#`.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub kind: String,
    pub value: Option<String>,
}

/// What a test app reports of its outbox.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub backlog: u64,
    pub misconfigured: Option<String>,
    /// Sends not queued because their recipient is paused, over every hour.
    pub paused: u64,
}

// ---------------------------------------------------------------------------
// Keys a browser holds.

/// The SPKI header WebCrypto emits for an `ECDSA` P-256 public key, ahead of
/// the 65-byte uncompressed point.
const P256_SPKI_HEADER: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
const BROWSER_KEY_SIGNATURE_DOMAIN: &[u8] = b"ii-session-browser-key";
const SUCCESSOR_KEY_SIGNATURE_DOMAIN: &[u8] = b"ii-session-browser-successor";

/// A browser key of the kind `prepare_account_session` demands a proof from.
struct BrowserKey {
    signing_key: p256::ecdsa::SigningKey,
}

impl BrowserKey {
    fn new(seed: u8) -> Self {
        Self {
            signing_key: p256::ecdsa::SigningKey::from_bytes(&[seed; 32].into())
                .expect("a browser key"),
        }
    }

    /// The key a browser rotates to after this one.
    fn successor(&self) -> Self {
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&self.signing_key.to_bytes());
        seed[0] = seed[0].wrapping_add(1);
        Self {
            signing_key: p256::ecdsa::SigningKey::from_bytes(&seed.into()).expect("a browser key"),
        }
    }

    fn public_key(&self) -> ByteBuf {
        let point = p256::ecdsa::VerifyingKey::from(&self.signing_key).to_encoded_point(false);
        let mut der = P256_SPKI_HEADER.to_vec();
        der.extend_from_slice(point.as_bytes());
        ByteBuf::from(der)
    }

    fn principal(&self) -> Principal {
        Principal::self_authenticating(self.public_key())
    }

    fn sign_with(&self, domain: &[u8], session_key: &[u8], other: &[u8]) -> ByteBuf {
        use p256::ecdsa::signature::Signer;
        let message = [domain, session_key, other].concat();
        let signature: p256::ecdsa::Signature = self.signing_key.sign(&message);
        ByteBuf::from(signature.to_bytes().to_vec())
    }
}

/// A subscription's own public key, an uncompressed SEC1 point on P-256.
fn p256dh(seed: u8) -> ByteBuf {
    use p256::elliptic_curve::sec1::ToEncodedPoint;
    let key = p256::SecretKey::from_bytes(&[seed; 32].into()).expect("a scalar");
    ByteBuf::from(key.public_key().to_encoded_point(false).as_bytes().to_vec())
}

/// `auth` encrypted to `transport_public_key` as a browser does it: ECDH over
/// P-256 against a pair the browser mints, HKDF binding both public keys, then
/// AES-128-GCM. Answers the browser's public key alongside the ciphertext.
fn seal_auth(transport_public_key: &[u8], auth: &[u8]) -> (ByteBuf, ByteBuf) {
    use aes_gcm::aead::{Aead, KeyInit};
    use aes_gcm::{Aes128Gcm, Nonce};
    use hkdf::Hkdf;
    use p256::ecdh::diffie_hellman;
    use p256::elliptic_curve::sec1::ToEncodedPoint;
    use sha2::Sha256;

    let browser = p256::SecretKey::from_bytes(&[13u8; 32].into()).expect("a scalar");
    let browser_public = browser
        .public_key()
        .to_encoded_point(false)
        .as_bytes()
        .to_vec();
    let theirs = p256::PublicKey::from_sec1_bytes(transport_public_key).expect("a point");
    let shared = diffie_hellman(browser.to_nonzero_scalar(), theirs.as_affine());

    let info = [
        b"II webpush transport\0".as_slice(),
        transport_public_key,
        &browser_public,
    ]
    .concat();
    let derived = Hkdf::<Sha256>::new(None, &shared.raw_secret_bytes()[..]);
    let mut key = [0u8; 16];
    let mut iv = [0u8; 12];
    derived
        .expand(&[info.as_slice(), b"key\0"].concat(), &mut key)
        .expect("the key");
    derived
        .expand(&[info.as_slice(), b"iv\0"].concat(), &mut iv)
        .expect("the nonce");
    let ciphertext = Aes128Gcm::new_from_slice(&key)
        .expect("a key")
        .encrypt(&Nonce::from(iv), auth)
        .expect("sealing");
    (ByteBuf::from(browser_public), ByteBuf::from(ciphertext))
}

// ---------------------------------------------------------------------------
// Internet Identity.

/// The identity's access method, a device key registered with the anchor.
const DEVICE_KEY: &str = "test";
/// Where the browser's Web Push subscription points.
pub const PUSH_ENDPOINT: &str = "https://push.example.com/device";
/// The browser the identity signs in from.
const BROWSER_SEED: u8 = 1;
/// The key Internet Identity's service worker asks a pull delegation for.
const PULL_SESSION_KEY: &[u8] = b"notification session public key";

fn owner() -> Principal {
    Principal::self_authenticating(DEVICE_KEY)
}

/// The latest Internet Identity release with notifications on.
pub fn install_ii(env: &PocketIc) -> CanisterId {
    let arg = Some(InternetIdentityInit {
        captcha_config: Some(CaptchaConfig {
            max_unsolved_captchas: 500,
            captcha_trigger: CaptchaTrigger::Static(StaticCaptchaTrigger::CaptchaDisabled),
        }),
        notifications_enabled: Some(true),
    });
    let ii = env.create_canister();
    env.add_cycles(ii, 100_000_000_000_000);
    env.install_canister(
        ii,
        read_cached("internet_identity.wasm.gz"),
        candid::encode_one(arg).expect("the init arg"),
        None,
    );
    // Every seed is hashed against the salt, so nothing signs in before it is set.
    let _: Result<(), _> = call_candid_as(
        env,
        ii,
        RawEffectivePrincipal::None,
        Principal::anonymous(),
        "init_salt",
        (),
    );
    ii
}

/// One identity, signed in at an app from one browser that is subscribed for
/// Web Push and has allowed that app to notify it.
pub struct User {
    pub anchor: AnchorNumber,
    /// Who the identity is at the app: the principal the app sends to.
    pub principal: Principal,
    /// The browser's current key, which reads its inbox.
    browser: Principal,
    /// Where the identity signed in, which is where a pull delegation is for.
    sign_in_origin: String,
}

/// Registers an identity and signs it in at `sign_in_origin`, the origin its
/// principal at the app is derived from: the derivation origin where the app
/// has one.
pub fn sign_up(env: &PocketIc, ii: CanisterId, sign_in_origin: &str) -> User {
    let (challenge,): (Challenge,) = call_candid_as(
        env,
        ii,
        RawEffectivePrincipal::None,
        Principal::anonymous(),
        "create_challenge",
        (),
    )
    .expect("create_challenge");
    let device = DeviceData {
        pubkey: ByteBuf::from(DEVICE_KEY),
        alias: "My Device".into(),
        credential_id: Some(ByteBuf::from("credential id 1")),
        aaguid: None,
        purpose: Purpose::authentication,
        key_type: KeyType::unknown,
        protection: DeviceProtection::unprotected,
        origin: Some("https://identity.internetcomputer.org".into()),
        metadata: None,
    };
    let (registered,): (RegisterResponse,) = call_candid_as(
        env,
        ii,
        RawEffectivePrincipal::None,
        owner(),
        "register",
        (
            device,
            ChallengeResult {
                key: challenge.challenge_key,
                chars: "a".into(),
            },
            None::<Principal>,
        ),
    )
    .expect("register");
    let RegisterResponse::registered {
        user_number: anchor,
    } = registered
    else {
        panic!("could not register: {registered:?}");
    };

    let browser = BrowserKey::new(BROWSER_SEED);
    let next = browser.successor();
    let session_key = vec![1u8; 32];
    let (session,): (Result<PrepareAccountSessionResponse, candid::Reserved>,) = call_candid_as(
        env,
        ii,
        RawEffectivePrincipal::None,
        owner(),
        "prepare_account_session",
        (PrepareAccountSessionRequest {
            identity_number: anchor,
            origin: sign_in_origin.into(),
            account_number: None,
            session_key: ByteBuf::from(session_key.clone()),
            browser_description: BrowserDescription {
                brand: BrowserBrand::Chrome,
                os: OperatingSystem::Macos,
                form_factor: FormFactor::Desktop,
                model: None,
            },
            current_browser_key: browser.public_key(),
            current_browser_key_signature: browser.sign_with(
                BROWSER_KEY_SIGNATURE_DOMAIN,
                &session_key,
                &next.public_key(),
            ),
            next_browser_key_signature: next.sign_with(
                SUCCESSOR_KEY_SIGNATURE_DOMAIN,
                &session_key,
                &browser.public_key(),
            ),
            next_browser_key: next.public_key(),
            permissions: None,
            valid_for: None,
            max_idle: None,
        },),
    )
    .expect("prepare_account_session");
    let principal = session
        .expect("prepare_account_session refused")
        .account_principal;

    let (granted,): (Result<(), candid::Reserved>,) = call_candid_as(
        env,
        ii,
        RawEffectivePrincipal::None,
        owner(),
        "notification_grant_consent",
        (NotificationGrantConsentRequest {
            anchor_number: anchor,
            origin: sign_in_origin.into(),
        },),
    )
    .expect("notification_grant_consent");
    granted.expect("notification_grant_consent refused");

    // A browser is recognised by the successor key its sign-in announced.
    let browser = next.principal();
    subscribe(env, ii, browser, anchor);
    User {
        anchor,
        principal,
        browser,
        sign_in_origin: sign_in_origin.into(),
    }
}

/// Subscribes the browser for Web Push the way a browser does: fetch the keys,
/// asking again while Internet Identity is still drawing their randomness, and
/// seal the subscription's `auth` secret to the transport key.
fn subscribe(env: &PocketIc, ii: CanisterId, browser: Principal, anchor: AnchorNumber) {
    let mut keys = None;
    for _ in 0..10 {
        let (prepared,): (PrepareWebPushSubscriptionResult,) = call_candid_as(
            env,
            ii,
            RawEffectivePrincipal::None,
            browser,
            "prepare_webpush_subscription",
            (anchor,),
        )
        .expect("prepare_webpush_subscription");
        match prepared {
            PrepareWebPushSubscriptionResult::Ok(prepared) => {
                keys = Some(prepared);
                break;
            }
            PrepareWebPushSubscriptionResult::Pending => env.tick(),
            PrepareWebPushSubscriptionResult::Err(_) => {
                panic!("prepare_webpush_subscription refused")
            }
        }
    }
    let keys = keys.expect("the Web Push keys never came");
    let (transport_key, sealed_auth) = seal_auth(&keys.transport_public_key, &[4u8; 16]);
    let (subscribed,): (Result<(), candid::Reserved>,) = call_candid_as(
        env,
        ii,
        RawEffectivePrincipal::None,
        browser,
        "set_webpush_subscription",
        (SetWebPushSubscriptionRequest {
            anchor_number: anchor,
            endpoint: PUSH_ENDPOINT.into(),
            p256dh: p256dh(7),
            transport_key,
            sealed_auth,
        },),
    )
    .expect("set_webpush_subscription");
    subscribed.expect("set_webpush_subscription refused");
}

/// The entry of the browser's inbox a wake-up names, which Internet Identity's
/// service worker reads first.
pub fn inbox_entry(
    env: &PocketIc,
    ii: CanisterId,
    user: &User,
    inbox_notification_id: u64,
) -> Option<NotificationToShow> {
    let (entry,): (Result<GetNotificationResponse, candid::Reserved>,) = query_candid_as(
        env,
        ii,
        user.browser,
        "browser_get_notification",
        (GetNotificationRequest {
            anchor_number: user.anchor,
            browser_id: 0,
            inbox_notification_id,
        },),
    )
    .expect("browser_get_notification");
    entry
        .expect("browser_get_notification refused")
        .notification
}

/// What the browser's pull of `id` from `app` answers, the way Internet
/// Identity's service worker makes it: as the principal of a pull delegation,
/// with the sender info Internet Identity signed for this user's account.
pub fn pull_through_ii(
    env: &PocketIc,
    ii: CanisterId,
    user: &User,
    app: CanisterId,
    id: u64,
) -> Option<Content> {
    let (prepared,): (Result<PrepareNotificationDelegationResponse, candid::Reserved>,) =
        call_candid_as(
            env,
            ii,
            RawEffectivePrincipal::None,
            user.browser,
            "prepare_notification_delegation",
            (PrepareNotificationDelegationRequest {
                anchor_number: user.anchor,
                origin: user.sign_in_origin.clone(),
                account_number: None,
                session_key: ByteBuf::from(PULL_SESSION_KEY),
            },),
        )
        .expect("prepare_notification_delegation");
    let prepared = prepared.expect("prepare_notification_delegation refused");
    let reply = env
        .query_call_with_sender_info(
            app,
            Principal::self_authenticating(&prepared.user_key),
            "_internet_identity_notification_content",
            candid::encode_one(id).expect("the id"),
            RawSenderInfo {
                info: prepared.sender_info.into_vec(),
                signer: ii.as_slice().to_vec(),
            },
        )
        .expect("the content pull");
    candid::decode_one(&reply).expect("the content")
}

// ---------------------------------------------------------------------------
// The web: what Internet Identity's outcalls reach.

/// What the app's origins publish, and what the push service answers.
#[derive(Clone, Debug, Default)]
pub struct Web {
    /// Each origin that publishes `/.well-known/ii-notification-senders`, and
    /// the senders it names.
    pub sender_lists: Vec<(String, Vec<Principal>)>,
    /// Each origin that publishes `/.well-known/ii-alternative-origins`, and
    /// the frontends it names.
    pub alternative_origins: Vec<(String, Vec<String>)>,
}

const SENDERS_PATH: &str = "/.well-known/ii-notification-senders";
const ALTERNATIVE_ORIGINS_PATH: &str = "/.well-known/ii-alternative-origins";

impl Web {
    /// Answers every outcall waiting: a published list with its JSON, an
    /// unpublished one with 404, a push with 201 and any other `GET`, a relay
    /// probe, with 200. Answers the URLs pushed to.
    pub fn answer(&self, env: &PocketIc) -> Vec<String> {
        let mut pushed = Vec::new();
        for request in env.get_canister_http() {
            let (status, body) = if let Some(origin) = request.url.strip_suffix(SENDERS_PATH) {
                match self.sender_lists.iter().find(|(at, _)| at == origin) {
                    Some((_, senders)) => {
                        let senders: Vec<String> = senders
                            .iter()
                            .map(|sender| format!("\"{sender}\""))
                            .collect();
                        (
                            200,
                            format!(r#"{{"senders":[{}]}}"#, senders.join(",")).into_bytes(),
                        )
                    }
                    None => (404, vec![]),
                }
            } else if let Some(origin) = request.url.strip_suffix(ALTERNATIVE_ORIGINS_PATH) {
                match self.alternative_origins.iter().find(|(at, _)| at == origin) {
                    Some((_, frontends)) => {
                        let frontends: Vec<String> = frontends
                            .iter()
                            .map(|frontend| format!("\"{frontend}\""))
                            .collect();
                        (
                            200,
                            format!(r#"{{"alternativeOrigins":[{}]}}"#, frontends.join(","))
                                .into_bytes(),
                        )
                    }
                    None => (404, vec![]),
                }
            } else if request.http_method == CanisterHttpMethod::POST {
                pushed.push(request.url.clone());
                (201, vec![])
            } else {
                (200, vec![])
            };
            env.mock_canister_http_response(MockCanisterHttpResponse {
                subnet_id: request.subnet_id,
                request_id: request.request_id,
                response: CanisterHttpResponse::CanisterHttpReply(CanisterHttpReply {
                    status,
                    headers: vec![],
                    body,
                }),
                additional_responses: vec![],
            });
        }
        pushed
    }

    /// Lets `seconds` pass a second at a time, so the app's outbox flushes and
    /// retries and Internet Identity's dispatcher runs, answering every outcall
    /// on the way. Answers the URLs pushed to.
    pub fn run_for(&self, env: &PocketIc, seconds: u64) -> Vec<String> {
        let mut pushed = Vec::new();
        for _ in 0..seconds {
            env.advance_time(Duration::from_secs(1));
            env.tick();
            pushed.extend(self.answer(env));
            env.tick();
            pushed.extend(self.answer(env));
        }
        pushed
    }
}

// ---------------------------------------------------------------------------
// The test app.

/// How a test app is configured: its canister environment variables.
pub struct AppConfig<'a> {
    pub sender: CanisterId,
    pub origin: &'a str,
    pub derivation_origin: Option<&'a str>,
}

/// Creates a test app with its environment variables set, then installs it.
/// Set before the install, because the Motoko library reads them when the
/// actor starts.
pub fn install_app(env: &PocketIc, library: Library, config: &AppConfig) -> CanisterId {
    use pocket_ic::{CanisterSettings, EnvironmentVariable};

    let mut variables = vec![
        EnvironmentVariable {
            name: "notification_sender".into(),
            value: config.sender.to_text(),
        },
        EnvironmentVariable {
            name: "notification_origin".into(),
            value: config.origin.into(),
        },
    ];
    if let Some(derivation_origin) = config.derivation_origin {
        variables.push(EnvironmentVariable {
            name: "notification_derivation_origin".into(),
            value: derivation_origin.into(),
        });
    }
    let app = env.create_canister_with_settings(
        None,
        Some(CanisterSettings {
            environment_variables: Some(variables),
            ..CanisterSettings::default()
        }),
    );
    env.add_cycles(app, 100_000_000_000_000);
    env.install_canister(app, library.wasm(), candid::encode_args(()).unwrap(), None);
    app
}

/// Upgrades the app to `library`'s wasm, which has to come back sending. A
/// Motoko actor keeps its heap across the upgrade, which enhanced orthogonal
/// persistence asks for explicitly.
pub fn upgrade_app(env: &PocketIc, library: Library, app: CanisterId) {
    let (wasm, arg) = (library.wasm(), candid::encode_args(()).unwrap());
    match library {
        Library::Rust => env.upgrade_canister(app, wasm, arg, None),
        Library::Motoko | Library::Motoko03 | Library::MotokoFrom03 => {
            env.upgrade_eop_canister(app, wasm, arg, None)
        }
    }
    .unwrap_or_else(|reject| panic!("the {library:?} app trapped on upgrade: {reject:?}"));
}

pub fn send(
    env: &PocketIc,
    app: CanisterId,
    to: Principal,
    key: &str,
    title: &str,
    body: Option<&str>,
) {
    let () = call_candid_as(
        env,
        app,
        RawEffectivePrincipal::None,
        Principal::anonymous(),
        "send",
        (to, key, title, body),
    )
    .unwrap_or_else(|reject| panic!("send trapped: {reject:?}"));
}

/// Sends `to` a notification without a body, held `delay` before it goes
/// out.
pub fn send_held(
    env: &PocketIc,
    app: CanisterId,
    to: Principal,
    key: &str,
    title: &str,
    delay: Duration,
) {
    let () = call_candid_as(
        env,
        app,
        RawEffectivePrincipal::None,
        Principal::anonymous(),
        "send_held",
        (to, key, title, delay.as_secs()),
    )
    .unwrap_or_else(|reject| panic!("send_held trapped: {reject:?}"));
}

/// Ends `to`'s pause, so the next send to them is queued.
pub fn resume(env: &PocketIc, app: CanisterId, to: Principal) {
    let () = call_candid_as(
        env,
        app,
        RawEffectivePrincipal::None,
        Principal::anonymous(),
        "resume",
        (to,),
    )
    .unwrap_or_else(|reject| panic!("resume trapped: {reject:?}"));
}

pub fn dismiss(env: &PocketIc, app: CanisterId, to: Principal, key: &str) {
    let () = call_candid_as(
        env,
        app,
        RawEffectivePrincipal::None,
        Principal::anonymous(),
        "dismiss",
        (to, key),
    )
    .unwrap_or_else(|reject| panic!("dismiss trapped: {reject:?}"));
}

pub fn status(env: &PocketIc, app: CanisterId) -> Status {
    let (status,): (Status,) =
        query_candid_as(env, app, Principal::anonymous(), "status", ()).expect("status");
    status
}

/// The errors the app's handler kept, oldest first.
pub fn reports(env: &PocketIc, app: CanisterId) -> Vec<Report> {
    let (reports,): (Vec<Report>,) =
        query_candid_as(env, app, Principal::anonymous(), "handled", ()).expect("handled");
    reports
        .into_iter()
        .map(|report| Report {
            kind: report.kind.trim_start_matches('#').to_lowercase(),
            ..report
        })
        .collect()
}

/// What the app answers `caller` asking for notification `id` without caller
/// info, as an app's own service worker does with the user's sign-in.
pub fn pull_as(env: &PocketIc, app: CanisterId, caller: Principal, id: u64) -> Option<Content> {
    let (content,): (Option<Content>,) = query_candid_as(
        env,
        app,
        caller,
        "_internet_identity_notification_content",
        (id,),
    )
    .expect("the content pull");
    content
}
