//! The channels: who is in each and what was said there, newest last.
//!
//! Everything here is plain state and the rules over it, so it can be tested
//! without a canister. What a change means for notifications is decided by
//! the caller: [`Channels::post`] says who should hear about a message, and
//! [`Channels::prune`] who was in a channel that is gone; the canister sends
//! and dismisses.

use crate::names::{key, visible, MAX_NAME_CHARS};
use candid::{CandidType, Deserialize, Principal};
use std::cmp::Reverse;
use std::collections::BTreeMap;

pub type ChannelId = u64;

/// A message's place in its channel: 1 for the first, one more for each
/// after it. Read positions are kept in these, not in times, since several
/// messages can share a time.
pub type Seq = u64;

/// The channel everyone is put in on their first sign-in. It is never
/// deleted; only its messages age out.
pub const MAIN: ChannelId = 0;

pub const MAIN_NAME: &str = "main";

/// Creating another is refused at this many, until the oldest is deleted.
pub const MAX_CHANNELS: usize = 50;

/// Only the newest are kept; a channel is read whole by `channel`.
pub const MAX_MESSAGES: usize = 100;

/// Characters, not bytes. A longer message is cut, not refused.
pub const MAX_TEXT_CHARS: usize = 500;

/// The most members a message notifies, the most recently active first. Each
/// notification is a push Internet Identity sends out, and a channel has no
/// limit on its members.
pub const MAX_RECIPIENTS: usize = 1000;

/// How long a channel lives after it is created, and a message in the main
/// channel after it is sent: a day.
pub const LIFETIME_NS: u64 = 24 * 60 * 60 * 1_000_000_000;

/// A member whose page reported looking at a channel this recently is looking
/// at it, and their notification of a new message there is held for a while.
/// It covers the page's 30 second report interval, the time an update call
/// takes to land, and some slack; a longer one only holds more notifications
/// after they leave.
pub const LOOKING_NS: u64 = 40 * 1_000_000_000;

#[derive(Clone, Debug, PartialEq, Eq, CandidType, Deserialize)]
pub struct Member {
    /// Nanoseconds since the epoch.
    pub joined_at: u64,
    /// The newest message they have read; zero for none.
    pub read_up_to: Seq,
    /// When their page last reported looking at the channel.
    pub looked_at: Option<u64>,
    /// When they last joined, wrote, read or looked at the channel.
    pub active_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, CandidType, Deserialize)]
pub struct Message {
    pub seq: Seq,
    pub from: Principal,
    /// Nanoseconds since the epoch.
    pub at: u64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, CandidType, Deserialize)]
pub struct Channel {
    pub name: String,
    /// Nanoseconds since the epoch.
    pub created_at: u64,
    pub members: BTreeMap<Principal, Member>,
    pub messages: Vec<Message>,
    /// The number the next message gets.
    pub next_seq: Seq,
}

impl Channel {
    fn new(name: String, now: u64) -> Self {
        Channel {
            name,
            created_at: now,
            members: BTreeMap::new(),
            messages: Vec::new(),
            next_seq: 1,
        }
    }

    pub fn member(&self, who: Principal) -> Option<&Member> {
        self.members.get(&who)
    }

    pub fn is_member(&self, who: Principal) -> bool {
        self.members.contains_key(&who)
    }

    /// The newest message's number; zero for none yet.
    pub fn newest_seq(&self) -> Seq {
        self.next_seq - 1
    }

    /// Messages from somebody else after `who`'s read position.
    pub fn unread_by(&self, who: Principal) -> usize {
        let Some(member) = self.member(who) else {
            return 0;
        };
        self.messages
            .iter()
            .filter(|message| message.from != who && message.seq > member.read_up_to)
            .count()
    }
}

/// When a channel other than the main one is deleted; the main one never is.
pub fn expires_at(id: ChannelId, channel: &Channel) -> Option<u64> {
    (id != MAIN).then(|| channel.created_at.saturating_add(LIFETIME_NS))
}

/// Why a change was not made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    NoSuchChannel,
    NotAMember,
    TooManyChannels,
    BlankName,
    NameTaken,
}

impl Refused {
    pub fn message(self) -> &'static str {
        match self {
            Refused::NoSuchChannel => "no such channel",
            Refused::NotAMember => "join the channel first",
            Refused::TooManyChannels => "there are 50 channels already",
            Refused::BlankName => "a channel name needs at least one character",
            Refused::NameTaken => "a channel with that name exists",
        }
    }
}

/// A message a channel took, and who should hear about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Posted {
    pub channel: ChannelId,
    pub channel_name: String,
    pub message: Message,
    /// The other members not looking at the channel, the most recently
    /// active first.
    pub recipients: Vec<Principal>,
    /// The other members looking at the channel, the most recently active
    /// first. With `recipients`, at most [`MAX_RECIPIENTS`] of them.
    pub viewers: Vec<Principal>,
}

/// A channel that was deleted, and who was in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deleted {
    pub channel: ChannelId,
    pub members: Vec<Principal>,
}

#[derive(Clone, Debug, PartialEq, Eq, CandidType, Deserialize)]
pub struct Channels {
    pub channels: BTreeMap<ChannelId, Channel>,
    /// The id the next channel gets: ids are never reused, so a link to a
    /// deleted channel never opens a newer one.
    pub next_id: ChannelId,
}

impl Channels {
    /// The main channel alone, created at `now`.
    pub fn new(now: u64) -> Self {
        Channels {
            channels: BTreeMap::from([(MAIN, Channel::new(MAIN_NAME.to_string(), now))]),
            next_id: MAIN + 1,
        }
    }

    pub fn get(&self, id: ChannelId) -> Option<&Channel> {
        self.channels.get(&id)
    }

    fn get_mut(&mut self, id: ChannelId) -> Result<&mut Channel, Refused> {
        self.channels.get_mut(&id).ok_or(Refused::NoSuchChannel)
    }

    fn member_mut(&mut self, id: ChannelId, who: Principal) -> Option<&mut Member> {
        self.channels.get_mut(&id)?.members.get_mut(&who)
    }

    /// Creates a channel named `wanted`, as [`visible`] keeps it, with its
    /// creator as its first member. Names are unique under [`key`].
    pub fn create(
        &mut self,
        wanted: &str,
        creator: Principal,
        now: u64,
    ) -> Result<ChannelId, Refused> {
        let name = visible(wanted, MAX_NAME_CHARS);
        if name.is_empty() {
            return Err(Refused::BlankName);
        }
        if self
            .channels
            .values()
            .any(|channel| key(&channel.name) == key(&name))
        {
            return Err(Refused::NameTaken);
        }
        if self.channels.len() >= MAX_CHANNELS {
            return Err(Refused::TooManyChannels);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.channels.insert(id, Channel::new(name, now));
        self.join(id, creator, now)?;
        Ok(id)
    }

    /// Joins, or does nothing for somebody already in.
    pub fn join(&mut self, id: ChannelId, who: Principal, now: u64) -> Result<(), Refused> {
        self.get_mut(id)?.members.entry(who).or_insert(Member {
            joined_at: now,
            read_up_to: 0,
            looked_at: None,
            active_at: now,
        });
        Ok(())
    }

    /// Whether `who` was in the channel; nothing happens for somebody who
    /// was not.
    pub fn leave(&mut self, id: ChannelId, who: Principal) -> bool {
        self.get_mut(id)
            .is_ok_and(|channel| channel.members.remove(&who).is_some())
    }

    /// Takes `who` out of every channel, and returns the ones they were in.
    pub fn leave_all(&mut self, who: Principal) -> Vec<ChannelId> {
        let ids: Vec<ChannelId> = self.channels.keys().copied().collect();
        ids.into_iter().filter(|id| self.leave(*id, who)).collect()
    }

    /// Records that a member's page is showing the channel. Nothing happens
    /// for somebody who is not in it.
    pub fn look(&mut self, id: ChannelId, who: Principal, now: u64) {
        if let Some(member) = self.member_mut(id, who) {
            member.looked_at = Some(now);
            member.active_at = now;
        }
    }

    /// Moves a member's read position up to message `up_to`, or to the newest
    /// where it is `None`; it never moves back. Returns how many messages
    /// from others they still have unread there, or `None` for somebody who
    /// is not in the channel.
    pub fn read(
        &mut self,
        id: ChannelId,
        who: Principal,
        up_to: Option<Seq>,
        now: u64,
    ) -> Option<usize> {
        let channel = self.channels.get_mut(&id)?;
        let newest = channel.newest_seq();
        let member = channel.members.get_mut(&who)?;
        member.read_up_to = member.read_up_to.max(up_to.unwrap_or(newest).min(newest));
        member.active_at = now;
        Some(channel.unread_by(who))
    }

    /// Takes a message from a member. Long messages are cut to
    /// [`MAX_TEXT_CHARS`], and only the newest [`MAX_MESSAGES`] are kept.
    pub fn post(
        &mut self,
        id: ChannelId,
        from: Principal,
        text: &str,
        now: u64,
    ) -> Result<Posted, Refused> {
        let channel = self.get_mut(id)?;
        let Some(author) = channel.members.get_mut(&from) else {
            return Err(Refused::NotAMember);
        };
        author.active_at = now;

        let message = Message {
            seq: channel.next_seq,
            from,
            at: now,
            text: text.chars().take(MAX_TEXT_CHARS).collect(),
        };
        channel.next_seq += 1;
        channel.messages.push(message.clone());
        if channel.messages.len() > MAX_MESSAGES {
            let surplus = channel.messages.len() - MAX_MESSAGES;
            channel.messages.drain(..surplus);
        }

        let mut others: Vec<(&Principal, &Member)> = channel
            .members
            .iter()
            .filter(|(who, _)| **who != from)
            .collect();
        others.sort_by_key(|(_, member)| Reverse(member.active_at));
        others.truncate(MAX_RECIPIENTS);
        let (viewers, recipients): (Vec<_>, Vec<_>) =
            others.into_iter().partition(|(_, member)| {
                member
                    .looked_at
                    .is_some_and(|looked_at| now.saturating_sub(looked_at) < LOOKING_NS)
            });

        Ok(Posted {
            channel: id,
            channel_name: channel.name.clone(),
            message,
            recipients: recipients.into_iter().map(|(who, _)| *who).collect(),
            viewers: viewers.into_iter().map(|(who, _)| *who).collect(),
        })
    }

    /// Deletes every channel a day old, and every message in the main channel
    /// a day old. Returns the channels deleted.
    pub fn prune(&mut self, now: u64) -> Vec<Deleted> {
        if let Some(main) = self.channels.get_mut(&MAIN) {
            main.messages
                .retain(|message| now.saturating_sub(message.at) < LIFETIME_NS);
        }
        let expired: Vec<ChannelId> = self
            .channels
            .iter()
            .filter(|(id, channel)| expires_at(**id, channel).is_some_and(|at| at <= now))
            .map(|(id, _)| *id)
            .collect();
        expired
            .into_iter()
            .filter_map(|id| self.channels.remove(&id).map(|channel| (id, channel)))
            .map(|(id, channel)| Deleted {
                channel: id,
                members: channel.members.into_keys().collect(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(n: u64) -> Principal {
        Principal::from_slice(&n.to_be_bytes())
    }

    fn members_of(channels: &Channels, id: ChannelId) -> Vec<Principal> {
        channels
            .get(id)
            .map(|channel| channel.members.keys().copied().collect())
            .unwrap_or_default()
    }

    fn unread(channels: &Channels, id: ChannelId, who: Principal) -> Option<usize> {
        channels.get(id).map(|channel| channel.unread_by(who))
    }

    #[test]
    fn there_is_always_a_main_channel() {
        let channels = Channels::new(0);
        assert_eq!(
            channels.get(MAIN).map(|channel| channel.name.as_str()),
            Some("main")
        );
    }

    #[test]
    fn joining_again_changes_nothing_and_leaving_takes_only_the_caller_out() {
        let mut channels = Channels::new(0);
        assert_eq!(channels.join(MAIN, member(1), 10), Ok(()));
        assert_eq!(channels.join(MAIN, member(1), 20), Ok(()));
        channels.join(MAIN, member(2), 30).unwrap();

        assert_eq!(
            channels
                .get(MAIN)
                .and_then(|main| main.member(member(1)))
                .map(|member| member.joined_at),
            Some(10)
        );
        assert!(channels.leave(MAIN, member(1)));
        assert!(!channels.leave(MAIN, member(3)));
        assert!(!channels.leave(42, member(2)));

        assert_eq!(members_of(&channels, MAIN), vec![member(2)]);
    }

    #[test]
    fn anyone_can_join_however_many_are_in() {
        let mut channels = Channels::new(0);
        for n in 0..5_000 {
            assert_eq!(channels.join(MAIN, member(n), n), Ok(()));
        }
        assert_eq!(members_of(&channels, MAIN).len(), 5_000);
    }

    #[test]
    fn a_message_notifies_the_most_recently_active_members_up_to_the_limit() {
        let mut channels = Channels::new(0);
        let total = MAX_RECIPIENTS as u64 + 200;
        for n in 1..=total {
            channels.join(MAIN, member(n), n).unwrap();
        }
        // The oldest joiners come back: they are now the most recently active.
        for n in 1..=100 {
            channels.read(MAIN, member(n), None, 10_000 + n);
        }

        let posted = channels.post(MAIN, member(total), "hi", 20_000).unwrap();

        assert_eq!(posted.recipients.len(), MAX_RECIPIENTS);
        assert_eq!(posted.recipients.first(), Some(&member(100)));
        assert!(posted.recipients.contains(&member(1)));
        assert!(
            !posted.recipients.contains(&member(total)),
            "not the author"
        );
        assert!(
            !posted.recipients.contains(&member(101)),
            "the least recently active are left out"
        );
    }

    #[test]
    fn a_created_channel_has_its_creator_in_it_and_a_unique_name() {
        let mut channels = Channels::new(0);
        let id = channels.create("  Rust talk ", member(1), 10).unwrap();

        assert_ne!(id, MAIN);
        assert_eq!(members_of(&channels, id), vec![member(1)]);
        assert_eq!(
            channels.get(id).map(|channel| channel.name.as_str()),
            Some("Rust talk")
        );
        assert_eq!(
            channels.create("rust TALK", member(2), 20),
            Err(Refused::NameTaken)
        );
        assert_eq!(
            channels.create("Main", member(2), 20),
            Err(Refused::NameTaken)
        );
        assert_eq!(
            channels.create("   ", member(2), 20),
            Err(Refused::BlankName)
        );

        let long = "x".repeat(MAX_NAME_CHARS + 5);
        let id = channels.create(&long, member(2), 20).unwrap();
        assert_eq!(
            channels.get(id).map(|channel| channel.name.chars().count()),
            Some(MAX_NAME_CHARS)
        );
    }

    #[test]
    fn hidden_characters_do_not_make_a_channel_name_another() {
        let mut channels = Channels::new(0);
        channels.create("design", member(1), 0).unwrap();

        assert_eq!(
            channels.create("design\u{200B}", member(2), 0),
            Err(Refused::NameTaken)
        );
        assert_eq!(
            channels.create("\u{202E}DESIGN", member(2), 0),
            Err(Refused::NameTaken)
        );
        assert_eq!(
            channels.create("\u{200B}\u{2066}", member(2), 0),
            Err(Refused::BlankName)
        );
    }

    #[test]
    fn creating_is_refused_at_fifty_channels_and_ids_are_never_reused() {
        let mut channels = Channels::new(0);
        let mut last = MAIN;
        for n in 1..MAX_CHANNELS {
            last = channels.create(&format!("c{n}"), member(1), 0).unwrap();
        }
        assert_eq!(
            channels.create("one more", member(1), 0),
            Err(Refused::TooManyChannels)
        );

        channels.prune(LIFETIME_NS);
        let id = channels.create("one more", member(1), LIFETIME_NS).unwrap();
        assert!(id > last);
    }

    #[test]
    fn a_message_tells_apart_the_other_members_looking_at_the_channel() {
        let mut channels = Channels::new(0);
        for n in 1..=4 {
            channels.join(MAIN, member(n), 10).unwrap();
        }
        channels.look(MAIN, member(1), 1_000);
        channels.look(MAIN, member(3), 1_000 + LOOKING_NS);
        channels.look(MAIN, member(9), 1_000 + LOOKING_NS);

        let posted = channels
            .post(MAIN, member(2), "hello", 1_000 + LOOKING_NS)
            .unwrap();

        let mut recipients = posted.recipients.clone();
        recipients.sort();
        assert_eq!(recipients, vec![member(1), member(4)]);
        assert_eq!(posted.viewers, vec![member(3)]);
        assert_eq!(posted.channel_name, "main");
        assert_eq!(
            members_of(&channels, MAIN).len(),
            4,
            "a report from somebody who is not in adds nobody"
        );
    }

    #[test]
    fn only_a_member_can_post() {
        let mut channels = Channels::new(0);
        let id = channels.create("side", member(1), 0).unwrap();

        assert_eq!(
            channels.post(id, member(2), "hi", 1),
            Err(Refused::NotAMember)
        );
        assert_eq!(
            channels.post(99, member(1), "hi", 1),
            Err(Refused::NoSuchChannel)
        );
        assert!(channels
            .get(id)
            .is_some_and(|channel| channel.messages.is_empty()));
    }

    #[test]
    fn a_long_message_is_cut_and_old_ones_fall_off() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();

        let long = "x".repeat(MAX_TEXT_CHARS + 1);
        let posted = channels.post(MAIN, member(1), &long, 1).unwrap();
        assert_eq!(posted.message.text.chars().count(), MAX_TEXT_CHARS);

        for n in 0..MAX_MESSAGES as u64 {
            channels
                .post(MAIN, member(1), &n.to_string(), 2 + n)
                .unwrap();
        }
        let messages = channels
            .get(MAIN)
            .map(|channel| channel.messages.clone())
            .unwrap_or_default();
        assert_eq!(messages.len(), MAX_MESSAGES);
        assert_eq!(
            messages.first().map(|message| message.text.as_str()),
            Some("0"),
            "the cut message was the oldest, and went"
        );
    }

    #[test]
    fn messages_are_numbered_in_order_whatever_their_times() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();
        let side = channels.create("side", member(1), 0).unwrap();

        let first = channels.post(MAIN, member(1), "a", 5).unwrap().message.seq;
        let second = channels.post(MAIN, member(1), "b", 5).unwrap().message.seq;
        let elsewhere = channels.post(side, member(1), "c", 5).unwrap().message.seq;

        assert_eq!((first, second), (1, 2));
        assert_eq!(elsewhere, 1, "each channel counts its own");
    }

    #[test]
    fn a_message_at_the_same_time_as_a_read_is_still_unread() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();
        channels.join(MAIN, member(2), 0).unwrap();
        let seen = channels
            .post(MAIN, member(2), "seen", 100)
            .unwrap()
            .message
            .seq;
        channels.read(MAIN, member(1), Some(seen), 100);

        channels.post(MAIN, member(2), "new", 100).unwrap();

        assert_eq!(unread(&channels, MAIN, member(1)), Some(1));
    }

    #[test]
    fn reading_moves_forward_only_and_counts_what_is_left() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();
        channels.join(MAIN, member(2), 0).unwrap();
        channels.post(MAIN, member(2), "a", 10).unwrap();
        channels.post(MAIN, member(1), "mine", 15).unwrap();
        channels.post(MAIN, member(2), "b", 20).unwrap();

        assert_eq!(channels.read(MAIN, member(1), Some(1), 30), Some(1));
        assert_eq!(
            channels.read(MAIN, member(1), Some(0), 30),
            Some(1),
            "never back"
        );
        assert_eq!(channels.read(MAIN, member(1), Some(3), 30), Some(0));
        assert_eq!(channels.read(MAIN, member(3), Some(3), 30), None);
        assert_eq!(channels.read(7, member(1), Some(3), 30), None);
    }

    #[test]
    fn reading_up_to_now_or_past_the_newest_stops_at_the_newest() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();
        channels.join(MAIN, member(2), 0).unwrap();
        channels.post(MAIN, member(2), "a", 10).unwrap();

        assert_eq!(channels.read(MAIN, member(1), Some(99), 20), Some(0));
        channels.post(MAIN, member(2), "b", 30).unwrap();
        assert_eq!(
            unread(&channels, MAIN, member(1)),
            Some(1),
            "a read past the newest does not cover what comes next"
        );
        assert_eq!(channels.read(MAIN, member(1), None, 40), Some(0));
    }

    #[test]
    fn reading_one_channel_leaves_another_unread() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();
        channels.join(MAIN, member(2), 0).unwrap();
        let side = channels.create("side", member(2), 0).unwrap();
        channels.join(side, member(1), 0).unwrap();
        channels.post(MAIN, member(2), "in main", 10).unwrap();
        let in_side = channels
            .post(side, member(2), "in side", 20)
            .unwrap()
            .message
            .seq;

        assert_eq!(channels.read(side, member(1), Some(in_side), 30), Some(0));

        assert_eq!(unread(&channels, side, member(1)), Some(0));
        assert_eq!(
            unread(&channels, MAIN, member(1)),
            Some(1),
            "reading side leaves main unread"
        );
    }

    #[test]
    fn reading_up_to_the_newest_message_leaves_nothing_unread() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();
        channels.join(MAIN, member(2), 0).unwrap();
        channels.post(MAIN, member(2), "a", 10).unwrap();
        let newest = channels.post(MAIN, member(2), "b", 11).unwrap().message.seq;

        assert_eq!(
            channels.read(MAIN, member(1), Some(newest - 1), 20),
            Some(1)
        );
        assert_eq!(channels.read(MAIN, member(1), Some(newest), 20), Some(0));
    }

    #[test]
    fn a_day_deletes_channels_and_main_messages_but_not_main() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();
        let old = channels.create("old", member(1), 0).unwrap();
        let young = channels.create("young", member(2), 100).unwrap();
        channels.post(MAIN, member(1), "old", 0).unwrap();
        channels.post(MAIN, member(1), "young", 100).unwrap();

        let deleted = channels.prune(LIFETIME_NS);

        assert_eq!(
            deleted,
            vec![Deleted {
                channel: old,
                members: vec![member(1)]
            }]
        );
        assert!(channels.get(young).is_some());
        let main = channels.get(MAIN).cloned().map(|main| main.messages);
        assert_eq!(
            main.unwrap_or_default()
                .into_iter()
                .map(|message| message.text)
                .collect::<Vec<_>>(),
            vec!["young".to_string()]
        );
    }

    #[test]
    fn leaving_everything_returns_where_they_were() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();
        let side = channels.create("side", member(1), 0).unwrap();
        channels.create("other", member(2), 0).unwrap();

        assert_eq!(channels.leave_all(member(1)), vec![MAIN, side]);
        assert!(channels
            .channels
            .values()
            .all(|channel| !channel.is_member(member(1))));
    }
}
