//! What a flush decides, with no `await` in sight: the canister layer builds a
//! batch, makes the call, and hands the answer back here.

use super::ii;
use super::store::{Entry, Event, Occurrence, Store};
use crate::types::ErrorKind;
use std::collections::HashMap;

/// How long a batch the application's configuration refused waits before it is
/// tried again. Only its operator can fix that, so a call every coalesce window
/// would spend cycles on the same answer until they do.
pub const MISCONFIGURED_RETRY_NS: u64 = 60 * 1_000_000_000;

#[derive(Clone, Debug)]
pub enum Outcome {
    /// Sent, with whatever Internet Identity would not take.
    Answered(Vec<ii::NotAccepted>),
    /// The batch was too large, and nothing in it was enqueued.
    TooMany(usize),
    /// The application does not publish this canister as one of its senders.
    NotAuthorized,
    /// The application at the derivation origin does not list the frontend
    /// among its alternative origins.
    FrontendNotListed,
    /// The call itself failed, with the reject code and message.
    CallFailed(String),
    /// Internet Identity answered with an internal error, and its message.
    InternalError(String),
}

pub fn arg(
    origin: &str,
    derivation_origin: Option<&str>,
    batch: &[Entry],
) -> ii::SendNotificationArg {
    ii::SendNotificationArg {
        origin: origin.to_string(),
        derivation_origin: derivation_origin.map(str::to_string),
        notifications: batch
            .iter()
            .map(|entry| ii::Notification {
                id: entry.id,
                recipient: entry.recipient,
                expires_at: Some(entry.expires_at),
                urgency: Some(urgency_of(entry.lane)),
            })
            .collect(),
    }
}

/// Applies an outcome to the batch that produced it.
pub fn apply(store: &mut Store, batch: Vec<Entry>, outcome: Outcome, now: u64) {
    use ii::NotAcceptedReason::*;
    use Outcome::*;

    match outcome {
        Answered(not_accepted) => {
            let refused: HashMap<u64, ii::NotAcceptedReason> = not_accepted
                .iter()
                .map(|entry| (entry.id, entry.reason))
                .collect();

            for entry in batch {
                match refused.get(&entry.id) {
                    None => {
                        store.record_for(&entry, Event::Accepted, 1);
                        store.resume(entry.recipient);
                        store.settle(&entry);
                    }
                    Some(Deferred { retry_after }) => {
                        store.record_for(&entry, Event::Deferred, 1);
                        store.defer(entry, *retry_after, now);
                    }
                    // No such recipient, or no channel: the recipient is
                    // paused and the notification dropped. A send after the
                    // pause tests them again.
                    Some(NoSuchRecipient) => {
                        store.record_error(
                            now,
                            ErrorKind::NoSuchRecipient,
                            Occurrence::for_recipient(
                                entry.recipient,
                                "refused: no such recipient",
                            ),
                        );
                        store.refuse(entry, now);
                    }
                    Some(NoChannel) => {
                        store.record_error(
                            now,
                            ErrorKind::NoChannel,
                            Occurrence::for_recipient(entry.recipient, "refused: no channel"),
                        );
                        store.refuse(entry, now);
                    }
                }
            }
        }

        CallFailed(detail) => park_all(store, batch, ErrorKind::CallFailed, detail, now),
        InternalError(detail) => {
            park_all(store, batch, ErrorKind::InternalCanisterError, detail, now)
        }

        TooMany(limit) => {
            store.record_error(
                now,
                ErrorKind::BatchTooLarge,
                Occurrence {
                    detail: format!("{} sent, Internet Identity takes {limit}", batch.len()),
                    ..Occurrence::default()
                },
            );
            for entry in batch {
                store.requeue(entry, now);
            }
        }

        // Nothing was enqueued, and nothing will be until the application's
        // configuration changes: later, without spending the second attempt.
        NotAuthorized | FrontendNotListed => {
            for entry in batch {
                store.defer(entry, now + MISCONFIGURED_RETRY_NS, now);
            }
        }
    }
    store.end_batch();
}

/// A call that failed as a whole: counted once, and every notification in it
/// gets its later attempt, or is given up on where it has had it.
fn park_all(store: &mut Store, batch: Vec<Entry>, kind: ErrorKind, detail: String, now: u64) {
    store.record_error(
        now,
        kind,
        Occurrence {
            detail,
            ..Occurrence::default()
        },
    );
    for entry in batch {
        store.park(entry, now);
    }
}

/// Whether Internet Identity accepted any notification of the batch, which is
/// what confirms the application's configuration. It answers with every entry
/// deferred while it is still fetching the application's sender list, which
/// confirms nothing.
pub fn has_accepted(batch: &[Entry], not_accepted: &[ii::NotAccepted]) -> bool {
    batch
        .iter()
        .any(|entry| !not_accepted.iter().any(|refused| refused.id == entry.id))
}

/// What Internet Identity's answer to a send means for the batch.
pub fn outcome_of(result: ii::SendNotificationResult) -> Outcome {
    use ii::SendNotificationError::*;

    match result {
        Ok(response) => Outcome::Answered(response.not_accepted),
        Err(error) => match error {
            TooManyNotifications { limit } => Outcome::TooMany(limit as usize),
            NoSuchSender => Outcome::NotAuthorized,
            NoSuchFrontend => Outcome::FrontendNotListed,
            InternalCanisterError(message) => Outcome::InternalError(message),
        },
    }
}

fn urgency_of(lane: u8) -> ii::Urgency {
    match lane {
        0 => ii::Urgency::High,
        1 => ii::Urgency::Normal,
        2 => ii::Urgency::Low,
        _ => ii::Urgency::VeryLow,
    }
}
