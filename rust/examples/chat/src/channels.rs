//! The channels: who is in each and what was said there, newest last.
//!
//! Everything here is plain state and the rules over it, so it can be tested
//! without a canister. What a change means for notifications is decided by
//! the caller: [`Channels::post`] says who should hear about a message, and
//! [`Channels::prune`] who was in a channel that is gone; the canister sends
//! and dismisses.

use candid::{CandidType, Deserialize, Principal};
use std::collections::BTreeMap;

pub type ChannelId = u64;

/// The channel everyone is put in on their first sign-in. It is never
/// deleted; only its messages age out.
pub const MAIN: ChannelId = 0;

pub const MAIN_NAME: &str = "main";

/// Creating another is refused at this many, until the oldest is deleted.
pub const MAX_CHANNELS: usize = 50;

/// Beyond this a join is refused rather than evicting somebody.
pub const MAX_MEMBERS: usize = 100;

/// Only the newest are kept; a channel is read whole by `channel`.
pub const MAX_MESSAGES: usize = 100;

/// Characters, not bytes. A longer message is cut, not refused.
pub const MAX_TEXT_CHARS: usize = 500;

/// Characters, not bytes. A longer name is cut, not refused.
pub const MAX_NAME_CHARS: usize = 32;

/// How long a channel lives after it is created, and a message in the main
/// channel after it is sent: a day.
pub const LIFETIME_NS: u64 = 24 * 60 * 60 * 1_000_000_000;

/// A member whose page reported looking at a channel this recently is not
/// notified of a new message there. It covers the page's 5 second report
/// interval, the time an update call takes to land, and one late report.
pub const LOOKING_NS: u64 = 10 * 1_000_000_000;

#[derive(Clone, Debug, PartialEq, Eq, CandidType, Deserialize)]
pub struct Member {
    pub who: Principal,
    /// Nanoseconds since the epoch.
    pub joined_at: u64,
    /// The time of the newest message they have read; zero for none.
    pub read_up_to: u64,
    /// When their page last reported looking at the channel.
    pub looked_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, CandidType, Deserialize)]
pub struct Message {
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
    pub members: Vec<Member>,
    pub messages: Vec<Message>,
}

impl Channel {
    fn new(name: String, now: u64) -> Self {
        Channel {
            name,
            created_at: now,
            members: Vec::new(),
            messages: Vec::new(),
        }
    }

    pub fn member(&self, who: Principal) -> Option<&Member> {
        self.members.iter().find(|member| member.who == who)
    }

    fn member_mut(&mut self, who: Principal) -> Option<&mut Member> {
        self.members.iter_mut().find(|member| member.who == who)
    }

    pub fn is_member(&self, who: Principal) -> bool {
        self.member(who).is_some()
    }

    /// Messages from somebody else after `who`'s read position.
    pub fn unread_by(&self, who: Principal) -> usize {
        let Some(member) = self.member(who) else {
            return 0;
        };
        self.messages
            .iter()
            .filter(|message| message.from != who && message.at > member.read_up_to)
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
    ChannelFull,
    NotAMember,
    TooManyChannels,
    BlankName,
    NameTaken,
}

impl Refused {
    pub fn message(self) -> &'static str {
        match self {
            Refused::NoSuchChannel => "no such channel",
            Refused::ChannelFull => "the channel is full",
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
    /// Every member but the author and those looking at the channel.
    pub recipients: Vec<Principal>,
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

    /// Creates a channel named `wanted`, trimmed and cut to
    /// [`MAX_NAME_CHARS`], with its creator as its first member. Names are
    /// unique without regard to case.
    pub fn create(
        &mut self,
        wanted: &str,
        creator: Principal,
        now: u64,
    ) -> Result<ChannelId, Refused> {
        let name: String = wanted.trim().chars().take(MAX_NAME_CHARS).collect();
        let name = name.trim_end().to_string();
        if name.is_empty() {
            return Err(Refused::BlankName);
        }
        if self
            .channels
            .values()
            .any(|channel| channel.name.to_lowercase() == name.to_lowercase())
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
        let channel = self.get_mut(id)?;
        if channel.is_member(who) {
            return Ok(());
        }
        if channel.members.len() >= MAX_MEMBERS {
            return Err(Refused::ChannelFull);
        }
        channel.members.push(Member {
            who,
            joined_at: now,
            read_up_to: 0,
            looked_at: None,
        });
        Ok(())
    }

    /// Whether `who` was in the channel; nothing happens for somebody who
    /// was not.
    pub fn leave(&mut self, id: ChannelId, who: Principal) -> bool {
        let Ok(channel) = self.get_mut(id) else {
            return false;
        };
        let before = channel.members.len();
        channel.members.retain(|member| member.who != who);
        channel.members.len() != before
    }

    /// Takes `who` out of every channel, and returns the ones they were in.
    pub fn leave_all(&mut self, who: Principal) -> Vec<ChannelId> {
        let ids: Vec<ChannelId> = self.channels.keys().copied().collect();
        ids.into_iter().filter(|id| self.leave(*id, who)).collect()
    }

    /// Records that a member's page is showing the channel. Nothing happens
    /// for somebody who is not in it.
    pub fn look(&mut self, id: ChannelId, who: Principal, now: u64) {
        if let Some(member) = self
            .channels
            .get_mut(&id)
            .and_then(|channel| channel.member_mut(who))
        {
            member.looked_at = Some(now);
        }
    }

    /// Moves a member's read position up to `up_to`; it never moves back.
    /// Returns how many messages from others they still have unread there, or
    /// `None` for somebody who is not in the channel.
    pub fn read(&mut self, id: ChannelId, who: Principal, up_to: u64) -> Option<usize> {
        let channel = self.channels.get_mut(&id)?;
        let member = channel.member_mut(who)?;
        member.read_up_to = member.read_up_to.max(up_to);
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
        if !channel.is_member(from) {
            return Err(Refused::NotAMember);
        }

        let message = Message {
            from,
            at: now,
            text: text.chars().take(MAX_TEXT_CHARS).collect(),
        };
        channel.messages.push(message.clone());
        if channel.messages.len() > MAX_MESSAGES {
            let surplus = channel.messages.len() - MAX_MESSAGES;
            channel.messages.drain(..surplus);
        }

        Ok(Posted {
            channel: id,
            channel_name: channel.name.clone(),
            message,
            recipients: channel
                .members
                .iter()
                .filter(|member| member.who != from)
                .filter(|member| {
                    member
                        .looked_at
                        .is_none_or(|looked_at| now.saturating_sub(looked_at) >= LOOKING_NS)
                })
                .map(|member| member.who)
                .collect(),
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
                members: channel
                    .members
                    .into_iter()
                    .map(|member| member.who)
                    .collect(),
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
            .map(|channel| channel.members.iter().map(|member| member.who).collect())
            .unwrap_or_default()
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

        assert!(channels.leave(MAIN, member(1)));
        assert!(!channels.leave(MAIN, member(3)));
        assert!(!channels.leave(42, member(2)));

        assert_eq!(members_of(&channels, MAIN), vec![member(2)]);
    }

    #[test]
    fn a_full_channel_refuses_the_next_member_until_somebody_leaves() {
        let mut channels = Channels::new(0);
        for n in 0..MAX_MEMBERS as u64 {
            assert_eq!(channels.join(MAIN, member(n), n), Ok(()));
        }
        let next = member(MAX_MEMBERS as u64);

        assert_eq!(channels.join(MAIN, next, 1_000), Err(Refused::ChannelFull));
        assert_eq!(channels.join(MAIN, member(0), 1_000), Ok(()), "already in");

        channels.leave(MAIN, member(0));
        assert_eq!(channels.join(MAIN, next, 1_000), Ok(()));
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
    fn a_message_goes_to_every_other_member_not_looking_at_the_channel() {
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

        assert_eq!(posted.recipients, vec![member(1), member(4)]);
        assert_eq!(posted.channel_name, "main");
        assert_eq!(
            channels.get(MAIN).map(|channel| channel.members.len()),
            Some(4),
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
    fn reading_moves_forward_only_and_counts_what_is_left() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();
        channels.join(MAIN, member(2), 0).unwrap();
        channels.post(MAIN, member(2), "a", 10).unwrap();
        channels.post(MAIN, member(1), "mine", 15).unwrap();
        channels.post(MAIN, member(2), "b", 20).unwrap();

        assert_eq!(channels.read(MAIN, member(1), 10), Some(1));
        assert_eq!(channels.read(MAIN, member(1), 5), Some(1), "never back");
        assert_eq!(channels.read(MAIN, member(1), 20), Some(0));
        assert_eq!(channels.read(MAIN, member(3), 20), None);
        assert_eq!(channels.read(7, member(1), 20), None);
    }

    #[test]
    fn reading_one_channel_leaves_another_unread() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();
        channels.join(MAIN, member(2), 0).unwrap();
        let side = channels.create("side", member(2), 0).unwrap();
        channels.join(side, member(1), 0).unwrap();
        channels.post(MAIN, member(2), "in main", 10).unwrap();
        channels.post(side, member(2), "in side", 20).unwrap();

        assert_eq!(channels.read(side, member(1), 20), Some(0));

        let unread = |id| channels.get(id).map(|channel| channel.unread_by(member(1)));
        assert_eq!(unread(side), Some(0));
        assert_eq!(unread(MAIN), Some(1), "reading side leaves main unread");
        assert_eq!(
            channels
                .get(MAIN)
                .and_then(|main| main.member(member(1)))
                .map(|member| member.read_up_to),
            Some(0)
        );
    }

    #[test]
    fn reading_up_to_the_newest_message_leaves_nothing_unread() {
        let mut channels = Channels::new(0);
        channels.join(MAIN, member(1), 0).unwrap();
        channels.join(MAIN, member(2), 0).unwrap();
        channels.post(MAIN, member(2), "a", 10).unwrap();
        let newest = channels.post(MAIN, member(2), "b", 11).unwrap().message.at;

        assert_eq!(channels.read(MAIN, member(1), newest - 1), Some(1));
        assert_eq!(channels.read(MAIN, member(1), newest), Some(0));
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
