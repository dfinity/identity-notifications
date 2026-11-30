//! Notification ids, which Internet Identity scopes to the recipient and the
//! sending canister.
//!
//! A keyed id is derived, not remembered: the same `(recipient, key)` always
//! yields the same id, so an update supersedes its predecessor even after an
//! upgrade or a sweep.

use candid::Principal;
use sha2::{Digest, Sha256};

/// Separates derived ids from unkeyed ids, so the two spaces cannot collide.
const KEYED: u64 = 1 << 63;

pub fn keyed(recipient: Principal, key: &str) -> u64 {
    let mut hasher = Sha256::new();
    let who = recipient.as_slice();
    // Length-prefixed, so no pair of (recipient, key) can be spelled two ways
    // and land on one id.
    hasher.update([who.len() as u8]);
    hasher.update(who);
    hasher.update(key.as_bytes());

    let digest = hasher.finalize();
    let leading = u64::from_be_bytes(digest[..8].try_into().expect("sha256 is 32 bytes"));
    KEYED | (leading & (KEYED - 1))
}

/// `next` as an id of the keyless space, which wraps within it.
pub fn keyless(next: u64) -> u64 {
    next & (KEYED - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alice() -> Principal {
        Principal::from_text("un4fu-tqaaa-aaaab-qadjq-cai").unwrap()
    }

    fn bob() -> Principal {
        Principal::from_text("ryjl3-tyaaa-aaaaa-aaaba-cai").unwrap()
    }

    #[test]
    fn the_same_key_is_the_same_notification() {
        assert_eq!(keyed(alice(), "chat-7"), keyed(alice(), "chat-7"));
    }

    #[test]
    fn keys_and_recipients_are_distinct() {
        assert_ne!(keyed(alice(), "chat-7"), keyed(alice(), "chat-8"));
        assert_ne!(keyed(alice(), "chat-7"), keyed(bob(), "chat-7"));
    }

    #[test]
    fn a_length_prefix_stops_two_spellings_meeting() {
        assert_ne!(keyed(alice(), "b-chat"), keyed(alice(), "bchat"));
    }

    #[test]
    fn derived_and_unkeyed_ids_never_collide() {
        assert_eq!(keyed(alice(), "chat-7") & KEYED, KEYED);
        assert_eq!(keyless(0) & KEYED, 0);
        assert_eq!(keyless(u64::MAX) & KEYED, 0);
        assert_eq!(
            keyless(u64::MAX.wrapping_add(1)),
            0,
            "wraps within its space"
        );
    }
}
