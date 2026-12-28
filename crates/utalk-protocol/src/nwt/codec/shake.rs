//! X_SEND_FLASH_SCREEN (1007): 振屏. 3.4.3055 sends it with TYPE 1 only
//! (encoder FUN_0065e2b0) and expects no receipt or reply.
use super::*;

/// The 振屏 document, written exactly as 3.4.3055 does.
pub fn shake() -> Vec<u8> {
    encode(1007, "<TYPE>1</TYPE>".into())
}

/// FUN_0065e3c0 reads TYPE with atoi and drops the document when TYPE is
/// empty. Accept any decimal TYPE; anything else is not a shake.
pub(super) fn parse(root: Node) -> Option<Payload> {
    let kind = field(root, "TYPE")?.trim();
    let digits = kind.strip_prefix(['-', '+']).unwrap_or(kind);
    (!digits.is_empty() && digits.len() <= 10 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then_some(Payload::Shake)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session {
            chat: true,
            sent: true,
            ..Default::default()
        }
    }

    #[test]
    fn shake_round_trips_in_the_exact_3055_spelling() {
        let frame = shake();
        assert_eq!(command(&frame), Some(1007));
        let mut plain = frame.clone();
        transform(&mut plain[8..], false);
        let text = std::str::from_utf8(&plain[8..])
            .unwrap()
            .trim_end_matches('\0');
        assert_eq!(
            text,
            r#"<X_SEND_FLASH_SCREEN docver="1"><TYPE>1</TYPE></X_SEND_FLASH_SCREEN>"#
        );
        assert_eq!(session().receive("", frame), Ok(vec![Payload::Shake]));
    }

    #[test]
    fn shake_accepts_any_numeric_type_and_ignores_the_rest() {
        for kind in ["1", "0", "2", " 7 ", "-1"] {
            let frame = raw(
                1007,
                format!(
                    r#"<X_SEND_FLASH_SCREEN docver="2" extra="x"><TYPE>{kind}</TYPE><MORE/></X_SEND_FLASH_SCREEN>"#
                ),
            );
            assert_eq!(
                session().receive("", frame),
                Ok(vec![Payload::Shake]),
                "{kind}"
            );
        }
        for body in [
            "",
            "<TYPE></TYPE>",
            "<TYPE>abc</TYPE>",
            "<TYPE>1x</TYPE>",
            "<KIND>1</KIND>",
        ] {
            let frame = encode(1007, body.into());
            assert_eq!(session().receive("", frame), Ok(vec![]), "{body}");
        }
        // Another root under the same command is malformed, as for every document.
        let wrong = raw(1007, "<X_HEARTBEAT><TYPE>1</TYPE></X_HEARTBEAT>".into());
        assert!(session().receive("", wrong).is_err());
        // Before the handshake completes, or without chat, nothing is raised.
        let mut early = Session {
            chat: true,
            ..Default::default()
        };
        assert_eq!(early.receive("", shake()), Ok(vec![]));
        let mut mute = Session {
            sent: true,
            ..Default::default()
        };
        assert_eq!(mute.receive("", shake()), Ok(vec![]));
    }
}
