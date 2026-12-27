use super::{Journal, Notice, Recipient};
use crate::{Extra, Result, room_text::Authorization};
use utalk_core::{
    Transfer,
    rooms::{Seat, TextPlan, TextResult, Update},
};
use utalk_domain::rooms::Details;

impl Journal {
    pub(super) async fn room_update(&mut self, update: Update) -> Result<Option<Notice>> {
        match update {
            Update::Roster(seat) => {
                self.db.roster(&seat).await?;
                Ok(Some(Notice::Room { seat }))
            }
            Update::Text(plan) => self.plan_text(*plan).await.map(Some),
            Update::TextResult(result) => self.text_result(result).await,
            Update::Message {
                seat,
                packet,
                text,
                details,
                file,
            } => self.room_message(seat, packet, text, details, file).await,
            Update::Recall {
                addr,
                room,
                author,
                target,
                outgoing,
            } => {
                let (key, device) = match room {
                    Some(room) => (format!("room:{room}"), author),
                    None => {
                        let Some(sender) = self.direct_author(addr, author, outgoing) else {
                            return Ok(None);
                        };
                        sender
                    }
                };
                let mut messages = self.db.redact(&key, &device, &target, outgoing).await?;
                if messages.len() == 1 {
                    return Ok(messages
                        .pop()
                        .map(|message| Notice::Revised { key, message }));
                }
                Ok((!messages.is_empty()).then_some(Notice::Revisions { key, messages }))
            }
        }
    }

    async fn plan_text(&mut self, plan: TextPlan) -> Result<Notice> {
        let key = plan.seat.key();
        let peer = plan.seat.peer();
        let grant = Authorization {
            owner: plan.seat.room.owner,
            automatic: plan.automatic,
            identities: plan.identities,
        };
        let extra = Extra::RoomText(plan.details, grant);
        let message = self
            .db
            .append(&key, &peer, plan.packet, plan.text, true, Some(extra))
            .await?;
        if let Some(details) = &message.details {
            for (index, delivery) in details.deliveries.iter().enumerate() {
                if let Some(route) = delivery.route {
                    self.receipts
                        .insert(route, Recipient::new(&key, message.id, index));
                }
            }
        }
        Ok(Notice::Message { key, message })
    }

    async fn text_result(&mut self, result: TextResult) -> Result<Option<Notice>> {
        let route = result.route;
        let Some((key, message, index)) = self.db.text_result(result).await? else {
            return Ok(None);
        };
        if let Some(route) = route {
            self.receipts
                .insert(route, Recipient::new(&key, message.id, index));
        }
        Ok(Some(Notice::Revised { key, message }))
    }

    async fn room_message(
        &mut self,
        seat: Seat,
        packet: u64,
        text: String,
        details: Box<Details>,
        file: Option<Box<Transfer>>,
    ) -> Result<Option<Notice>> {
        let key = seat.key();
        let outgoing = details.author.id == seat.me;
        // The in-memory replay window may have expired, or the app restarted.
        if !outgoing
            && self
                .db
                .has_received_post(&key, &details.author.id, &details.id)
                .await?
        {
            return Ok(None);
        }
        let message = self
            .db
            .append(
                &key,
                &seat.peer(),
                packet,
                text,
                outgoing,
                Some(Extra::Room(details, file)),
            )
            .await?;
        if let Some(details) = &message.details {
            for (index, delivery) in details.deliveries.iter().enumerate() {
                if matches!(delivery.status.as_str(), "queued" | "offline") {
                    continue;
                }
                if let Some(uid) = &delivery.uid {
                    self.uploads
                        .insert(uid.clone(), Recipient::new(&key, message.id, index));
                } else if let Some(route) = delivery.route {
                    self.receipts
                        .insert(route, Recipient::new(&key, message.id, index));
                }
            }
        }
        if !outgoing && let Some(file) = &message.transfer {
            self.transfers.insert(file.uid.clone(), key.clone());
        }
        Ok(Some(Notice::Message { key, message }))
    }
}
