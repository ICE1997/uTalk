//! Synthetic documents in the shapes that 3.4.3055 itself accepts from
//! older peers. Evidence is in docs/compatibility.md (旧版内网通兼容).
use super::*;

/// Encode a document verbatim, with any `docver` or none.
fn raw(code: u32, xml: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(xml.len() + 8);
    bytes.extend(((xml.len() + 8) as u32).to_be_bytes());
    bytes.extend(code.to_be_bytes());
    bytes.extend(xml.as_bytes());
    transform(&mut bytes[8..], true);
    bytes
}

fn ready(uid: &str, docver: &str) -> Vec<u8> {
    raw(
        1018,
        &format!("<X_READY{docver}><USER_ID>{uid}</USER_ID><PARAM>0</PARAM></X_READY>"),
    )
}

#[test]
fn capability_values_follow_the_classic_list_parser() {
    for (value, expected) in [
        ("2:1", vec![2, 1]),
        ("1", vec![1]),
        ("1:2", vec![1, 2]),
        ("0:1", vec![1]),
        ("2:2:1", vec![2, 1]),
        (" 3x:+1", vec![3, 1]),
        ("", vec![]),
        ("0", vec![]),
        ("0:0", vec![]),
        ("abc", vec![]),
        ("-1", vec![]),
    ] {
        assert_eq!(capability_versions(value), expected, "{value:?}");
    }
}

#[test]
fn older_handshake_without_version_or_net_degrades_features() {
    let uid = "e".repeat(32);
    let mut s = Session::default();
    // No docver, no MAJOR/MINOR/BUILD, only version 1 features, no folder,
    // group or reverse port.
    let card = raw(
        1000,
        "<X_HANDSHARK><FEATURE><APP>1</APP><MSG>1</MSG><FILE_TRAN>1</FILE_TRAN></FEATURE>\
         <INFO><CORP_ID>x</CORP_ID><NAME>旧版</NAME></INFO>\
         <NET><FILE_TRAN_TCP_PORT>13603</FILE_TRAN_TCP_PORT></NET></X_HANDSHARK>",
    );
    assert!(s.receive(&uid, card).unwrap().is_empty());
    assert!(matches!(
        &s.receive(&uid, ready(&uid, r#" docver="0""#)).unwrap()[..],
        [Payload::Profile { name, chat: true, port: Some(9013), info, .. }]
            if name == "旧版" && info.folder_port.is_none() && !info.groups
                && info.file_reverse_port.is_none()
    ));
    // Folder and group documents stay disabled without the feature.
    let folder = raw(
        1013,
        r"<X_SEND_FOLDER><TASK_ID>t</TASK_ID><FOLDER_NAME>D:\a</FOLDER_NAME><FOLDER_SIZE>1</FOLDER_SIZE><MAX_ITEM_PATH>4</MAX_ITEM_PATH><MAX_ITEM_SIZE>1</MAX_ITEM_SIZE><OFFLINE>0</OFFLINE></X_SEND_FOLDER>",
    );
    assert!(s.receive(&uid, folder).unwrap().is_empty());
    // Any docver is accepted, as 3.4.3055 never reads it. The JSON envelope
    // may also lack ver, app, id and type.
    for (docver, envelope) in [
        ("", r#"{"dt":[{"txt":"你好"}]}"#),
        (
            r#" docver="2""#,
            r#"{"app":"shiyeline","type":"0","dt":[{"txt":"你好"}]}"#,
        ),
        (
            r#" docver="x""#,
            r#"{"ver":"5.0","type":1,"dt":[{"txt":"你好"}]}"#,
        ),
    ] {
        let doc = format!(
            "<X_SEND_MSG{docver}><MSG_ID>7</MSG_ID><RECEIPT>0</RECEIPT><MSG>{}</MSG>\
             <MSG_TIME>0</MSG_TIME><OFFLINE>0</OFFLINE><HIDE_RECORD>0</HIDE_RECORD></X_SEND_MSG>",
            escape(envelope)
        );
        assert!(
            matches!(
                &s.receive(&uid, raw(1004, &doc)).unwrap()[..],
                [Payload::Message { message: 7, parts, .. }] if parts == &[Part::Text("你好".into())]
            ),
            "{envelope}"
        );
    }
    // Another application, an unknown type or a non-JSON body stays ignored.
    for envelope in [
        r#"{"app":"other","dt":[{"txt":"x"}]}"#,
        r#"{"type":"2","dt":[{"txt":"x"}]}"#,
        "plain text",
    ] {
        let doc = format!(
            "<X_SEND_MSG><MSG_ID>8</MSG_ID><MSG>{}</MSG></X_SEND_MSG>",
            escape(envelope)
        );
        assert!(
            s.receive(&uid, raw(1004, &doc)).unwrap().is_empty(),
            "{envelope}"
        );
    }
}

#[test]
fn zero_or_garbage_features_are_absent() {
    let uid = "f".repeat(32);
    for (msg, groups, chat, folders) in [
        ("0", "2:1", false, true),
        ("abc", "0:0", false, false),
        ("0:1", "1", true, true),
        ("2:1", "x", true, false),
    ] {
        let mut s = Session::default();
        let card = raw(
            1000,
            &format!(
                "<X_HANDSHARK docver=\"1\"><FEATURE><APP>1</APP><MSG>{msg}</MSG>\
                 <FOLDER_TRAN>{groups}</FOLDER_TRAN><QGROUP>{groups}</QGROUP><QGROUP_MSG>{groups}</QGROUP_MSG>\
                 </FEATURE><INFO><NAME>甲</NAME></INFO>\
                 <NET><FOLDER_TRAN_TCP_PORT>13859</FOLDER_TRAN_TCP_PORT></NET></X_HANDSHARK>"
            ),
        );
        assert!(s.receive(&uid, card).unwrap().is_empty());
        let events = s.receive(&uid, ready(&uid, "")).unwrap();
        assert!(
            matches!(&events[..], [Payload::Profile { chat: c, info, .. }]
                if *c == chat && info.groups == folders && info.folder_port.is_some() == folders),
            "{msg} {groups}"
        );
    }
}

#[test]
fn missing_ready_completes_after_the_grace_period() {
    let uid = "a".repeat(32);
    let mut s = Session::default();
    // Nothing to complete before a handshake.
    assert!(s.assume_ready().is_empty());
    assert!(!s.handshake_received());
    let [card, _] = hello(&uid, "旧版", "", 9014);
    assert!(s.receive(&uid, card).unwrap().is_empty());
    let offer = encode(
        1013,
        r"<TASK_ID>abc</TASK_ID><FOLDER_NAME>D:\文件夹</FOLDER_NAME><FOLDER_SIZE>3</FOLDER_SIZE><MAX_ITEM_PATH>8</MAX_ITEM_PATH><MAX_ITEM_SIZE>3</MAX_ITEM_SIZE><OFFLINE>0</OFFLINE>".into(),
    );
    assert!(s.receive(&uid, offer).unwrap().is_empty());
    // Chat before completion is still withheld.
    let text = message(5, serde_json::json!({"txt":"早"}));
    assert!(s.receive(&uid, text.clone()).unwrap().is_empty());
    assert!(s.handshake_received() && !s.sent);
    assert!(matches!(
        &s.assume_ready()[..],
        [Payload::Profile { name, chat: true, .. }, Payload::Folder(o)]
            if name == "旧版" && o.name == "文件夹"
    ));
    assert!(s.sent && s.assume_ready().is_empty());
    assert!(matches!(
        &s.receive(&uid, text).unwrap()[..],
        [Payload::Message { message: 5, .. }]
    ));
    // A late READY only refreshes the profile.
    assert!(matches!(
        &s.receive(&uid, ready(&uid, r#" docver="1""#)).unwrap()[..],
        [Payload::Profile { .. }]
    ));
}
