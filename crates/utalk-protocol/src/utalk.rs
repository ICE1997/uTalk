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
    /// A post whose attachment is a folder. Its own variant, so a client
    /// that predates it rejects the envelope instead of taking a file.
    Folder(Post),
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

    #[test]
    fn a_folder_post_is_a_variant_older_clients_reject() {
        let data = r#"{"from":"a","to":"b","body":{"Folder":{"room":"r","version":1,"id":"p","text":"[文件夹] 资料","reply":null,"mentions":[]}}}"#;
        let envelope = Envelope::decode(data).unwrap();
        assert!(matches!(&envelope.body, Wire::Folder(post) if post.text == "[文件夹] 资料"));
        assert_eq!(envelope.encode().unwrap(), data);
        // What a client without the variant sees: an unknown one, not a post.
        #[derive(serde::Deserialize)]
        #[allow(dead_code)]
        enum Before {
            Post(Post),
        }
        #[derive(serde::Deserialize)]
        #[allow(dead_code)]
        struct Old {
            body: Before,
        }
        assert!(serde_json::from_str::<Old>(data).is_err());
    }
}
