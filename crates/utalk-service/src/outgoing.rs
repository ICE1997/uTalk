//! Shared room handoff. Scope and payload are explicit so an empty selection
//! cannot turn into a broadcast, and a retry cannot create a second card.
use crate::{Error, Result};
use std::path::PathBuf;
use utalk_core::{
    CheckedOffer, Handle,
    rooms::{Inline, Post, Seat},
};

pub enum Content {
    Text,
    File { path: PathBuf, image: bool },
    Rich(Vec<Inline>),
}

#[derive(Clone, Copy)]
pub enum Audience<'a> {
    All,
    Selected(&'a [String]),
}

impl Audience<'_> {
    pub async fn publish(self, handle: &Handle, post: Post, content: Content) -> Result<()> {
        if matches!(self, Self::Selected([])) {
            return Err(Error::IncompleteRecipients);
        }
        let file = match content {
            Content::Text => None,
            Content::File { path, image } => Some((path, image)),
            Content::Rich(parts) => {
                match self {
                    Self::All => handle.post_rich(post, parts).await?,
                    Self::Selected(ids) => {
                        handle.post_rich_selected(post, parts, ids.to_vec()).await?
                    }
                }
                return Ok(());
            }
        };
        match self {
            Self::All => handle.post(post, file).await?,
            Self::Selected(ids) => handle.post_selected(post, file, ids.to_vec()).await?,
        }
        Ok(())
    }
}

/// A durable plan creates one job per joined member. An approved submission
/// must still cover that entire original roster, and have no previous card.
pub enum Share<'a> {
    Card,
    Individual {
        automatic: bool,
    },
    Approved {
        seat: &'a Seat,
        selected: &'a [String],
        existing_card: bool,
    },
}

impl Share<'_> {
    fn options(self, post: &Post) -> Result<(bool, bool)> {
        match self {
            Self::Card => Ok((false, false)),
            Self::Individual { automatic } => Ok((true, automatic)),
            Self::Approved {
                seat,
                selected,
                existing_card,
            } => {
                if existing_card
                    || post.room != seat.room.id
                    || post.version != seat.room.version
                    || selected.len()
                        != seat
                            .room
                            .members
                            .iter()
                            .filter(|m| m.joined && m.id != seat.me)
                            .count()
                    || seat.recipients(Some(selected)).is_err()
                {
                    return Err(Error::IncompleteRecipients);
                }
                Ok((false, false))
            }
        }
    }

    pub async fn submit(self, handle: &Handle, post: Post, checked: CheckedOffer) -> Result<()> {
        let (individual, automatic) = self.options(&post)?;
        checked
            .plan_group(handle, post, individual, automatic)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, Share};
    use crate::compose::RoomTarget;
    use utalk_core::rooms::{Member, Room, Seat, State};

    #[test]
    fn an_approved_card_requires_every_original_member_and_a_fresh_room_version() {
        let seat = Seat {
            me: "me".into(),
            state: State::Active,
            native: Some(Default::default()),
            room: Room {
                id: "nwt:room".into(),
                version: 7,
                owner: "me".into(),
                name: "group".into(),
                announcement: String::new(),
                members: ["me", "a", "b", "pending"]
                    .map(|id| Member {
                        id: id.into(),
                        nick: id.into(),
                        joined: id != "pending",
                    })
                    .into(),
            },
        };
        let check = |members: &[&str], version, existing_card| {
            let post = RoomTarget {
                id: seat.room.id.clone(),
                version,
            }
            .post();
            let selected: Vec<_> = members.iter().map(|s| s.to_string()).collect();
            Share::Approved {
                seat: &seat,
                selected: &selected,
                existing_card,
            }
            .options(&post)
        };
        assert_eq!(check(&["b", "a"], 7, false).unwrap(), (false, false));
        for ids in [&["a"][..], &["a", "a"], &["a", "pending"], &["a", "me"]] {
            assert!(matches!(
                check(ids, 7, false),
                Err(Error::IncompleteRecipients)
            ));
        }
        assert!(check(&["a", "b"], 6, false).is_err());
        assert!(check(&["a", "b"], 7, true).is_err());
    }
}
