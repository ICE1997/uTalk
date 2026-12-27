//! JSON envelopes exchanged by uTalk group members.
use super::{Error, MAX_PACKET};
use serde::{Deserialize, Serialize};
use utalk_domain::rooms::{Post, Room};
#[derive(Serialize, Deserialize)]
pub struct Envelope {
    pub from: String,
    pub to: String,
    pub body: Wire,
}
#[derive(Serialize, Deserialize)]
pub enum Wire {
    Roster(Room),
    Removed {
        id: String,
        version: u32,
    },
    Join(String),
    Leave(String),
    Sync(String),
    Post(Post),
    Recall {
        room: Option<String>,
        target: String,
    },
}

impl Envelope {
    pub fn encode(&self) -> Result<String, Error> {
        let data = serde_json::to_string(self).map_err(|_| Error::Invalid)?;
        if data.len() > MAX_PACKET - 200 {
            return Err(Error::TooLong);
        }
        Ok(data)
    }

    pub fn decode(data: &str) -> Result<Self, Error> {
        serde_json::from_str(data).map_err(|_| Error::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_shape_and_byte_limit_match_existing_clients() {
        let data = r#"{"from":"a","to":"b","body":{"Sync":"c"}}"#;
        let mut envelope = Envelope::decode(data).unwrap();
        assert_eq!(envelope.encode().unwrap(), data);
        envelope.body = Wire::Join("群".repeat(MAX_PACKET / 2));
        assert_eq!(envelope.encode(), Err(Error::TooLong));
    }
}
