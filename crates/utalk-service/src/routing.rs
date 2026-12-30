//! Outbound text intent shared by the CLI, desktop and MCP. Keep the selected
//! peer (including device identity) until the actor verifies its live route.
use tokio::sync::oneshot;
use utalk_core::{Error, Handle};
use utalk_domain::{Peer, Quote};

pub struct DirectText<'a> {
    peer: &'a Peer,
    text: String,
    quote: Option<Quote>,
    queued: Option<u64>,
}

impl<'a> DirectText<'a> {
    pub fn new(peer: &'a Peer, text: String, quote: Option<Quote>) -> Self {
        Self {
            peer,
            text,
            quote,
            queued: None,
        }
    }

    /// The text waited for its recipient since then (Unix seconds).
    pub fn queued(mut self, at: Option<u64>) -> Self {
        self.queued = at;
        self
    }

    fn check(&self) -> Result<(), Error> {
        if self.peer.changed {
            return Err(Error::Identity);
        }
        if self.peer.native_chat && self.peer.nwt_uid.is_none() {
            return Err(Error::Offline);
        }
        Ok(())
    }

    /// Confirmation here is local handoff. The journal tracks delivery.
    pub async fn submit(self, handle: &Handle) -> Result<(), Error> {
        self.check()?;
        match self.queued {
            Some(at) => {
                handle
                    .queued_text_for(self.peer, self.text, self.quote, at)
                    .await
            }
            None => handle.text_for(self.peer, self.text, self.quote).await,
        }
    }

    #[cfg(feature = "history")]
    pub(crate) async fn batch(
        peer: &'a Peer,
        text: String,
        handle: &Handle,
    ) -> Result<String, Error> {
        let message = Self::new(peer, text, None);
        message.check()?;
        handle.batch_text_for(peer, message.text).await
    }

    /// Return the receipt for this packet, including for repeated identical text.
    pub async fn track(self, handle: &Handle) -> Result<oneshot::Receiver<()>, Error> {
        self.check()?;
        handle
            .tracked_text_for(self.peer, self.text, self.quote)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::DirectText;
    use utalk_core::Error;
    use utalk_domain::Peer;

    #[test]
    fn changed_identity_or_incomplete_native_route_cannot_fall_back_to_an_address() {
        let mut peer = Peer::nwt_device("127.0.0.1:2425".parse().unwrap());
        let check = |p: &Peer| DirectText::new(p, "test".into(), None).check();
        peer.native_chat = true;
        assert!(matches!(check(&peer), Err(Error::Offline)));
        peer.nwt_uid = Some("x".repeat(32));
        assert!(check(&peer).is_ok());
        peer.changed = true;
        assert!(matches!(check(&peer), Err(Error::Identity)));
    }
}
