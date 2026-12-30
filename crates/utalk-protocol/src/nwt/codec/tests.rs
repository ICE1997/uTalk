use super::*;
#[test]
fn classic_document_fixtures_and_control_boundaries() {
    let samples: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/nwt-3055-documents.json"
    ))
    .unwrap();
    let mut session = Session {
        chat: true,
        sent: true,
        ..Default::default()
    };
    let mut decode = |msg: &Value| {
        let buf = encode(
            1004,
            format!(
                "<MSG_ID>14</MSG_ID><MSG>{}</MSG><HIDE_RECORD>0</HIDE_RECORD>",
                escape(&msg.to_string())
            ),
        );
        session.receive("", buf).unwrap()
    };
    let target = "0123456789abcdef0123456789abcdef";
    assert!(
        matches!(&decode(&samples["direct"])[..],[Payload::Message{message:14,document:Some(doc),..}] if doc==target)
    );
    let mut msg = samples["retrieve"].clone();
    assert_eq!(
        retrieve(target)[1]["retrieve"]["v"],
        msg["dt"][1]["retrieve"]["v"]
    );
    for original in [None, Some(samples["direct"].to_string())] {
        if let Some(o) = original {
            msg["dt"][1]["retrieve"]["m"] = json!(o);
        }
        assert!(
            matches!(&decode(&msg)[..],[Payload::Retrieve{message:14,target:doc}] if doc==target)
        );
    }
    for invalid in [
        json!([{"retrieve":{"v":"14"}}]),
        json!([{"retrieve":{"v":target,"m":samples["mention"].to_string()}}]),
        json!([{"retrieve":{"v":target}},{"txt":"extra"}]),
        json!([{"retrieve":{"v":target},"file2":{}}]),
        json!([{"retrieve":{"v":target}},{"retrieve":{"v":target}}]),
    ] {
        msg["dt"] = invalid;
        assert!(decode(&msg).is_empty());
    }
    msg = samples["retrieve"].clone();
    msg["type"] = json!("0");
    assert!(decode(&msg).is_empty());
    let frame = group::document(
        &format!("nwt:{}", "f".repeat(32)),
        17,
        samples["mention"]["dt"].clone(),
        samples["mention"]["id"].as_str().unwrap(),
    );
    session.info.groups = true;
    let recall = group::document(
        &format!("nwt:{}", "f".repeat(32)),
        18,
        retrieve(target),
        samples["retrieve"]["id"].as_str().unwrap(),
    );
    assert!(
        matches!(&session.receive("",recall).unwrap()[..],[Payload::Group(g)] if matches!(&g.body,group::Body::Retrieve(id) if id==target))
    );
    assert!(
        matches!(&session.receive("",frame).unwrap()[..],[Payload::Group(g)] if matches!(&g.body,group::Body::Message(17,Some(_),parts) if parts==&[Part::Text("@测试成员 QG015".into())]))
    );
}

// Structure observed in a disposable Classic 3.4.3055 profile with IPMsg
// disabled. The fixture contains only synthetic identifiers and names.
#[test]
fn classic_handshake_and_live_card_changes() {
    let fixture = include_str!("../../../tests/fixtures/nwt-3055-profile.xml").trim();
    let fixture = roxmltree::Document::parse(fixture).unwrap();
    let expected = fixture.root_element();
    let uid = "b".repeat(32);
    let [mut ours, ready] = hello(&uid, "A & B", "部门/测试", 9013);
    transform(&mut ours[8..], false);
    let sent = roxmltree::Document::parse(std::str::from_utf8(&ours[8..]).unwrap()).unwrap();
    let actual = sent.root_element();
    let names = |node: Node| {
        node.descendants()
            .filter(Node::is_element)
            .map(|n| n.tag_name().name().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(actual), names(expected));
    assert_eq!(
        child(child(actual, "INFO").unwrap(), "USER_FACE")
            .unwrap()
            .attribute("id"),
        Some("0")
    );
    assert_eq!(
        field(child(actual, "NET").unwrap(), "FILE_TRAN_TCP_PORT"),
        Some("13603")
    );
    // The same listener takes reverse streams for files and folders.
    assert_eq!(
        field(child(actual, "NET").unwrap(), "FILE_TRAN_TCP_REVERSE_PORT"),
        Some("13603")
    );
    assert_eq!(
        field(
            child(actual, "NET").unwrap(),
            "FOLDER_TRAN_TCP_REVERSE_PORT"
        ),
        Some("13603")
    );
    let mut session = Session::default();
    let change = |value: &str| encode(1001, format!("<STATUS>{value}</STATUS>"));
    assert!(session.receive(&uid, change("1")).unwrap().is_empty());
    let body = expected
        .children()
        .filter(Node::is_element)
        .map(|e| &fixture.input_text()[e.range()])
        .collect::<String>();
    assert!(
        session
            .receive(&uid, encode(1000, body))
            .unwrap()
            .is_empty()
    );
    assert!(
        matches!(&session.receive(&uid,ready).unwrap()[..],[Payload::Profile{ name,department,chat:true,port:Some(9013),info }] if name=="测试设备" && department=="总部/设计/一组" && info.folder_port==Some(9014) && info.file_reverse_port==Some(43373) && info.status==Some(NativeStatus::Available) && info.active_send)
    );
    for (id, state) in [
        ("1", NativeStatus::Busy),
        ("2", NativeStatus::Meeting),
        ("3", NativeStatus::Away),
        ("0", NativeStatus::Available),
    ] {
        assert!(
            matches!(&session.receive(&uid,change(id)).unwrap()[..],[Payload::Profile{info,..}] if info.status==Some(state))
        );
        assert!(session.receive(&uid, change(id)).unwrap().is_empty());
    }
    assert!(session.receive(&uid, change("9")).unwrap().is_empty());
    let patch = encode(
            1003,
            r#"<SIGN>设计 &amp; 研发</SIGN><USER_FACE id="123">aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa</USER_FACE><STATUS>1</STATUS>"#.into(),
        );
    assert!(
        matches!(&session.receive(&uid,patch).unwrap()[..],[Payload::Profile{info,department,..}] if department=="总部/设计/一组" && info.signature=="设计 & 研发" && info.custom_avatar && info.status==Some(NativeStatus::Busy))
    );
    for dept in ["总部 / 研发 / 平台", "总部//平台", "总部/研发/平台/第四层"] {
        let patch = encode(
            1003,
            format!("<NAME>新设备</NAME><DEPARTMENT>{dept}</DEPARTMENT>"),
        );
        assert!(
            matches!(&session.receive(&uid,patch).unwrap()[..],[Payload::Profile{name,department,..}] if name=="新设备" && department=="总部/研发/平台")
        );
    }
    // 3.4.3055 reads ACTIVE_SEND with atoi: non-zero allows a push.
    for (value, allowed) in [
        ("0", false),
        ("2", true),
        (" 1x", true),
        ("abc", false),
        ("", false),
        ("1", true),
    ] {
        let patch = encode(1003, format!("<ACTIVE_SEND>{value}</ACTIVE_SEND>"));
        assert!(
            matches!(&session.receive(&uid, patch).unwrap()[..], [Payload::Profile { info, .. }] if info.active_send == allowed),
            "{value:?}"
        );
    }
    // A card without the element keeps the last value.
    let keep = encode(1003, "<SIGN>x</SIGN>".into());
    assert!(
        matches!(&session.receive(&uid,keep).unwrap()[..],[Payload::Profile{info,..}] if info.active_send)
    );
    let reset = encode(1003, r#"<SIGN/><DEPARTMENT/><USER_FACE id="0"/>"#.into());
    assert!(
        matches!(&session.receive(&uid,reset).unwrap()[..],[Payload::Profile{info,department,..}] if department.is_empty() && info.signature.is_empty() && !info.custom_avatar && info.status==Some(NativeStatus::Busy))
    );
}

#[test]
fn own_card_advertises_active_send() {
    let field_of = |mut bytes: Vec<u8>| {
        transform(&mut bytes[8..], false);
        let text = std::str::from_utf8(&bytes[8..]).unwrap().to_owned();
        let doc = roxmltree::Document::parse(&text).unwrap();
        let root = doc.root_element();
        let info = child(root, "INFO").unwrap_or(root);
        field(info, "ACTIVE_SEND").map(str::to_owned)
    };
    let uid = "b".repeat(32);
    for (allowed, value) in [(false, "0"), (true, "1")] {
        let card = OwnCard {
            active_send: allowed,
            ..OwnCard::default()
        };
        let [hello, _] = hello_card(&uid, "A", "", 9013, &card);
        assert_eq!(field_of(hello).as_deref(), Some(value));
        assert_eq!(
            field_of(changed_card("A", "", &card)).as_deref(),
            Some(value)
        );
    }
}

#[test]
fn legacy_fixture_and_session_gates() {
    let mut old=hex::decode("0000003d000003ed69e9b754d98ba061ca62f3adf3e714e4f8ca7b8a5b67be1474f62a31bc582f40429761ace28e52eea8324cf6624946ba5f41434b3e").unwrap();
    let mut s = Session::default();
    let uid = "b".repeat(32);
    assert!(s.receive(&uid, old.clone()).unwrap().is_empty());
    let [card, ready] = hello(&uid, "A & B", "开发 / 一组", 41234);
    assert!(s.receive(&uid, ready).unwrap().is_empty());
    assert!(
        matches!(&s.receive(&uid,card).unwrap()[..],[Payload::Profile{port:Some(41234),name,department,..}] if name=="A & B" && department=="开发/一组")
    );
    assert_eq!(
        s.receive(&uid, old.clone()),
        Ok(vec![Payload::Ack { ack: 123 }])
    );
    transform(&mut old[8..], false);
    assert_eq!(
        &old[8..],
        b"<X_SEND_MSG_ACK><MSG_ID>123</MSG_ID></X_SEND_MSG_ACK>"
    );
    assert!(
        s.receive(&uid, hello(&"a".repeat(32), "", "", 0)[1].clone())
            .is_err()
    );
    assert!(s.receive(&uid, vec![0; 7]).is_err());
}
#[test]
fn profile_updates_and_disabled_features() {
    let mut s = Session::default();
    let uid = "a".repeat(32);
    let [card, ready] = hello(&uid, "小林", "一级/二级", 80);
    let text = message(12, json!({"txt":"早上好"}));
    assert!(s.receive(&uid, card).unwrap().is_empty());
    assert!(s.receive(&uid, text.clone()).unwrap().is_empty());
    assert!(matches!(
        &s.receive(&uid, ready).unwrap()[..],
        [Payload::Profile { port: None, .. }]
    ));
    assert!(
        matches!(&s.receive(&uid,encode(1003,"<INFO><NAME>林工</NAME><DEPARTMENT>总部/研发/平台</DEPARTMENT></INFO>".into())).unwrap()[..],
            [Payload::Profile{name,department,..}] if name=="林工"&&department=="总部/研发/平台")
    );
    let unadvertised = encode(
        1000,
        "<INFO><NAME>林工</NAME></INFO><NET><FILE_TRAN_TCP_PORT>5555</FILE_TRAN_TCP_PORT></NET>"
            .into(),
    );
    assert!(matches!(
        &s.receive(&uid, unadvertised).unwrap()[..],
        [Payload::Profile {
            chat: false,
            port: None,
            ..
        }]
    ));
    assert!(s.receive(&uid, text).unwrap().is_empty());
    assert!(s.receive(&uid, receipt(12)).unwrap().is_empty());
    assert_eq!(
        s.receive(&uid, encode(1017, String::new())),
        Ok(vec![Payload::Quit])
    );
}

#[test]
fn secret_and_replayed_messages_keep_their_delivery() {
    let mut s = Session {
        chat: true,
        sent: true,
        ..Default::default()
    };
    let json = escape(
        &json!({"app":"shiyeline","type":"0","id":"d".repeat(32),"dt":[{"txt":"hello"}]})
            .to_string(),
    );
    let send = |tail: &str| encode(1004, format!("<MSG_ID>8</MSG_ID><MSG>{json}</MSG>{tail}"));
    let hello = || vec![Part::Text("hello".into())];
    let document = Some("d".repeat(32));
    assert_eq!(
        s.receive("", send("<HIDE_RECORD>1</HIDE_RECORD>")).unwrap(),
        [Payload::Secret {
            message: 8,
            parts: hello()
        }]
    );
    // A queued 密聊 message is still 密聊.
    assert_eq!(
        s.receive(
            "",
            send("<MSG_TIME>1767000000</MSG_TIME><OFFLINE>1</OFFLINE><HIDE_RECORD>1</HIDE_RECORD>")
        )
        .unwrap(),
        [Payload::Secret {
            message: 8,
            parts: hello()
        }]
    );
    assert_eq!(
        s.receive(
            "",
            send("<MSG_TIME>1767000000</MSG_TIME><OFFLINE>1</OFFLINE><HIDE_RECORD>0</HIDE_RECORD>")
        )
        .unwrap(),
        [Payload::Replay {
            message: 8,
            document: document.clone(),
            parts: hello(),
            sent_at: 1767000000
        }]
    );
    // A live message, or a replay without a time, is an ordinary message.
    for tail in [
        "<MSG_TIME>0</MSG_TIME><OFFLINE>1</OFFLINE>",
        "<MSG_TIME>1767000000</MSG_TIME><OFFLINE>0</OFFLINE>",
        "<MSG_TIME>x</MSG_TIME><OFFLINE>1</OFFLINE>",
        "",
    ] {
        assert_eq!(
            s.receive("", send(tail)).unwrap(),
            [Payload::Message {
                message: 8,
                document: document.clone(),
                parts: hello()
            }],
            "{tail}"
        );
    }
}

#[test]
fn reject_protected_files() {
    let mut s = Session {
        chat: true,
        sent: true,
        port: Some(43333),
        ..Default::default()
    };
    for extra in ["<PWD>locked</PWD>", "<OFFLINE>1</OFFLINE>"] {
        let packet = encode(
            1009,
            format!("<TASK_ID>4</TASK_ID><FILE_ID>5</FILE_ID><NAME>a</NAME><SIZE>32</SIZE>{extra}"),
        );
        assert!(s.receive("", packet).unwrap().is_empty());
    }
    let mut malformed = receipt(76);
    malformed[3] ^= 1;
    assert!(s.receive("", malformed).is_err());
}

#[test]
fn supported_parts_only() {
    let mut s = Session {
        sent: true,
        chat: true,
        ..Default::default()
    };
    let raw = |dt: Value| {
        encode(
            1004,
            format!(
                "<MSG_ID>3</MSG_ID><MSG>{}</MSG>",
                escape(&json!({"app":"shiyeline","type":1,"dt":dt}).to_string())
            ),
        )
    };
    assert_eq!(
        s.receive(
            "",
            raw(json!([{"txt":"Hi "},{"fmt":"br"},{"link":{"href":"https://test.local"}}]))
        )
        .unwrap(),
        [Payload::Message {
            message: 3,
            document: None,
            parts: vec![Part::Text("Hi \nhttps://test.local".into())]
        }]
    );
    assert_eq!(
        s.receive(
            "",
            raw(json!([{"txt":{"t":"normal","v":"「同事：@李川 资料」\r收到\r\n谢谢"}}]))
        )
        .unwrap(),
        [Payload::Message {
            message: 3,
            document: None,
            parts: vec![Part::Text("「同事：@李川 资料」\n收到\n谢谢".into())]
        }]
    );
    // Built-in faces arrive as "feihu" images carrying only their Id, or
    // their file name when they have none (both seen from 3.4.3055), or
    // "sys" named by file; saved faces as "md5". Keep the message so it is acknowledged instead of reported as
    // lost; a face outside the imported library reads [表情].
    library();
    assert_eq!(
        s.receive(
            "",
            raw(json!([{"img":{"t":"feihu","v":"1251"}},{"img":{"t":"feihu","v":"1326"}},{"img":{"t":"feihu","v":"101.GIF"}},{"img":{"t":"feihu","v":"2017.gif"}},{"img":{"t":"sys","v":"101.gif"}},{"img":{"t":"md5","v":"0123456789ABCDEF0123456789abcdef"}},{"txt":"好"},{"img":{"t":"p2p","v":"x"}},{"img":{"t":"md5","v":"101.gif"}},{"img":{"t":"sys","v":"999.gif"}}]))
        )
        .unwrap(),
        [Payload::Message {
            message: 3,
            document: None,
            parts: vec![Part::Text(
                "[表情:9192084c38f8edfb1579381efd8ad654][表情][表情:9192084c38f8edfb1579381efd8ad654][表情][表情:9192084c38f8edfb1579381efd8ad654][表情:0123456789abcdef0123456789abcdef]好[图片][表情][表情]".into()
            )]
        }]
    );
    // A face alone is a message too, and counts as one character.
    let many = vec![json!({"img":{"t":"md5","v":"0123456789abcdef0123456789abcdef"}}); 200];
    assert!(matches!(
        &s.receive("", raw(json!(many))).unwrap()[..],
        [Payload::Message { parts, .. }] if matches!(&parts[..], [Part::Text(t)] if t.len() > MAX_TEXT)
    ));
    let picture = json!({"img":{"t":"feihu","v":"4|0123456789abcdef0123456789abcdef"}});
    for invalid in [
        json!([{"txt":"前文"},picture,picture]),
        json!([{"txt":"x".repeat(3000)},picture,{"txt":"x".repeat(2000)}]),
        json!([{"txt":"前文"},{"img":{"t":"feihu","v":"bad"}}]),
    ] {
        assert!(s.receive("", raw(invalid)).unwrap().is_empty());
    }
    for bad in [
        json!({"img":{"t":"feihu","v":"1|00"}}),
        json!({"retrieve":true}),
        json!({"url":"file:///xxx"}),
    ] {
        assert!(s.receive("", message(2, bad)).unwrap().is_empty())
    }
}
#[test]
fn classic_replays_folders_between_binary_profile_and_ready() {
    let uid = "a".repeat(32);
    let [mut card, ready] = hello(&uid, "Lab", "研发", 9014);
    transform(&mut card[8..], false);
    let pos = card.windows(9).position(|b| b == b"<CORP_ID>").unwrap() + 9;
    card[pos] = 1;
    transform(&mut card[8..], true);
    let mut s = Session::default();
    assert!(s.receive(&uid, card).unwrap().is_empty());
    let b=encode(1013,r"<TASK_ID>abc</TASK_ID><FOLDER_NAME>D:\private\文件夹</FOLDER_NAME><FOLDER_SIZE>3</FOLDER_SIZE><MAX_ITEM_PATH>8</MAX_ITEM_PATH><MAX_ITEM_SIZE>3</MAX_ITEM_SIZE><OFFLINE>0</OFFLINE>".into());
    for _ in 0..2 {
        assert!(s.receive(&uid, b.clone()).unwrap().is_empty());
    }
    assert!(
        matches!(&s.receive(&uid,ready).unwrap()[..],[Payload::Profile{..},Payload::Folder(o)] if o.name=="文件夹")
    );
}

#[test]
fn folder_control_is_separate_and_requires_capability() {
    let mut session = Session::default();
    let uid = "c".repeat(32);
    let [card, ready] = hello(&uid, "Lab", "", 9014);
    let offer = FolderOffer {
        task: "test-id".into(),
        name: "项目 & 样本".into(),
        size: 4,
        max_file: 4,
        max_path: 12,
    };
    let b = folder_offer(&offer);
    assert_eq!(&b[4..8], &1013u32.to_be_bytes());
    assert!(session.receive(&uid, b.clone()).unwrap().is_empty());
    session.receive(&uid, card).unwrap();
    session.receive(&uid, ready).unwrap();
    assert_eq!(
        session.receive(&uid, b.clone()).unwrap(),
        [Payload::Folder(offer.clone())]
    );
    for (receiver, op, code) in [(true, 2, 1015u32), (true, 3, 1015), (false, 1, 1014)] {
        let message = folder_op(&offer.task, receiver, op);
        assert_eq!(&message[4..8], &code.to_be_bytes());
        assert_eq!(
            session.receive(&uid, message).unwrap(),
            [Payload::FolderOp {
                task: offer.task.clone(),
                from_receiver: receiver,
                op
            }]
        );
    }
    let bad = FolderOffer {
        max_file: 5,
        ..offer
    };
    assert!(
        session
            .receive(&uid, folder_offer(&bad))
            .unwrap()
            .is_empty()
    );
    session.info.folder_port = None;
    assert!(!session.supports(&b, true));
    assert!(session.receive(&uid, b).unwrap().is_empty());
}

#[test]
fn reverse_file_requests_round_trip_and_need_a_file_route() {
    let uid = "c".repeat(32);
    let frame = reverse_file(7_000_000_001);
    assert_eq!(command(&frame), Some(1019));
    let mut plain = frame.clone();
    transform(&mut plain[8..], false);
    assert_eq!(
        &plain[8..],
        br#"<X_REVERSE_FILE_REQ docver="1"><TASK_ID>7000000001</TASK_ID></X_REVERSE_FILE_REQ>"#
    );
    let mut s = Session {
        chat: true,
        sent: true,
        ..Default::default()
    };
    // Without a file port the peer has no transfer to ask about.
    assert!(s.receive(&uid, frame.clone()).unwrap().is_empty());
    s.port = Some(43333);
    assert_eq!(
        s.receive(&uid, frame.clone()),
        Ok(vec![Payload::ReverseFile {
            task: 7_000_000_001
        }])
    );
    for task in ["0", "", "-1", "abc", "123456789012345678901"] {
        let bad = encode(1019, format!("<TASK_ID>{task}</TASK_ID>"));
        assert!(s.receive(&uid, bad).unwrap().is_empty(), "{task}");
    }
    // Heartbeats keep the session alive, in either spelling.
    assert_eq!(
        s.receive(&uid, encode(1016, String::new())),
        Ok(vec![Payload::Heartbeat])
    );
    assert_eq!(s.receive(&uid, heartbeat()), Ok(vec![Payload::Heartbeat]));
    let mut plain = heartbeat();
    transform(&mut plain[8..], false);
    assert_eq!(&plain[8..], br#"<X_HEARTBEAT docver="1" />"#);
    // A folder request needs a folder route.
    let folder = reverse_folder("{A1B2}");
    assert!(s.receive(&uid, folder.clone()).unwrap().is_empty());
    s.info.folder_port = Some(43334);
    assert_eq!(
        s.receive(&uid, folder),
        Ok(vec![Payload::ReverseFolder {
            task: "{A1B2}".into()
        }])
    );
    for task in ["", "a b", "<x>", &"a".repeat(129)] {
        let bad = encode(1020, format!("<TASK_ID>{}</TASK_ID>", escape(task)));
        assert!(s.receive(&uid, bad).unwrap().is_empty(), "{task}");
    }
    // Before the handshake nothing is granted.
    let mut early = Session {
        port: Some(43333),
        ..Default::default()
    };
    assert!(early.receive(&uid, frame).unwrap().is_empty());
}

#[test]
fn reverse_port_needs_a_file_port() {
    let uid = "d".repeat(32);
    let mut s = Session::default();
    let card = encode(
        1000,
        "<FEATURE><MSG>2:1</MSG></FEATURE><INFO><NAME>甲</NAME></INFO>\
         <NET><FILE_TRAN_TCP_PORT>13603</FILE_TRAN_TCP_PORT>\
         <FILE_TRAN_TCP_REVERSE_PORT>28073</FILE_TRAN_TCP_REVERSE_PORT>\
         <FOLDER_TRAN_TCP_REVERSE_PORT>28329</FOLDER_TRAN_TCP_REVERSE_PORT></NET>"
            .into(),
    );
    assert!(s.receive(&uid, card).unwrap().is_empty());
    let ready = encode(1018, format!("<USER_ID>{uid}</USER_ID><PARAM>0</PARAM>"));
    assert!(matches!(
        &s.receive(&uid, ready).unwrap()[..],
        [Payload::Profile { port: None, info, .. }]
            if info.file_reverse_port.is_none() && info.folder_reverse_port.is_none()
    ));
}

#[test]
fn folder_reverse_port_needs_a_folder_port() {
    let uid = "e".repeat(32);
    let mut s = Session::default();
    let card = encode(
        1000,
        "<FEATURE><MSG>2:1</MSG><FOLDER_TRAN>2:1</FOLDER_TRAN></FEATURE><INFO><NAME>甲</NAME></INFO>\
         <NET><FOLDER_TRAN_TCP_PORT>13859</FOLDER_TRAN_TCP_PORT>\
         <FOLDER_TRAN_TCP_REVERSE_PORT>28329</FOLDER_TRAN_TCP_REVERSE_PORT></NET>"
            .into(),
    );
    assert!(s.receive(&uid, card).unwrap().is_empty());
    let ready = encode(1018, format!("<USER_ID>{uid}</USER_ID><PARAM>0</PARAM>"));
    assert!(matches!(
        &s.receive(&uid, ready).unwrap()[..],
        [Payload::Profile { info, .. }]
            if info.folder_port == Some(9014) && info.folder_reverse_port == Some(43374)
    ));
}

/// The imported library as these tests see it: 微笑 is 101.gif.
fn library() {
    use std::collections::HashMap;
    let d = "9192084c38f8edfb1579381efd8ad654".to_owned();
    utalk_domain::faces::set_files(HashMap::from([(d.clone(), "101.gif".to_owned())]));
    utalk_domain::faces::set_ids(HashMap::from([(1251, d.clone())]));
    utalk_domain::faces::set_names(HashMap::from([(d, "微笑".to_owned())]));
}

#[test]
fn faces_parse_and_encode() {
    let d = "9192084c38f8edfb1579381efd8ad654";
    for raw in [
        d.to_owned(),
        d.to_uppercase(),
        format!("{d}|101.gif"),
        format!("1251|{d}|0"),
    ] {
        let face = Face::parse(&raw).unwrap();
        assert_eq!((face.digest.as_str(), face.raw.as_str()), (d, raw.as_str()));
        assert_eq!(face.token(), format!("[表情:{d}]"));
    }
    for bad in ["", "101.gif", &d[1..], &format!("{d}0")] {
        assert_eq!(Face::parse(bad), None);
    }
    library();
    assert_eq!(face_part(d), json!({"img":{"t":"sys","v":"101.gif"}}));
    assert_eq!(
        text_parts(&format!("早[表情:{d}]好")),
        json!([{"txt":{"t":"normal","v":"早"}},{"img":{"t":"sys","v":"101.gif"}},{"txt":{"t":"normal","v":"好"}}])
    );
    // A face 内网通 cannot name goes as text.
    assert_eq!(
        face_part(&"0".repeat(32)),
        json!({"txt":{"t":"normal","v":"[表情]"}})
    );
    assert_eq!(
        text_parts("[表情:x]"),
        json!([{"txt":{"t":"normal","v":"[表情:x]"}}])
    );
    // What uTalk sends, it reads back as the same token.
    let mut s = Session {
        sent: true,
        chat: true,
        ..Default::default()
    };
    let text = format!("[表情:{d}]收到[表情:{d}]");
    let frame = message(9, text_parts(&text));
    assert!(matches!(
        &s.receive("", frame).unwrap()[..],
        [Payload::Message { parts, .. }] if parts == &[Part::Text(text.clone())]
    ));
}

#[test]
fn a_direct_offline_file_is_a_share_without_its_upgrade_hint() {
    let mut s = Session {
        chat: true,
        sent: true,
        ..Default::default()
    };
    let id = "0123456789abcdef0123456789abcdef";
    let card = |kind: &str, size: &str| {
        let dt = json!([
            {"txt":{"t":"compatible","v":"对方给您发送了一个离线文件，当前版本不支持。"}},
            {"file2":{"a":"false","i":id,"s":size,"t":kind,"v":"C:\\资料\\报告.docx"}}
        ]);
        encode(
            1004,
            format!(
                "<MSG_ID>5</MSG_ID><MSG>{}</MSG><HIDE_RECORD>0</HIDE_RECORD>",
                escape(&json!({"app":"shiyeline","type":1,"dt":dt}).to_string())
            ),
        )
    };
    let share = |folder, size| {
        vec![Payload::Message {
            message: 5,
            document: None,
            parts: vec![Part::Share(share::Attachment {
                id: id.into(),
                name: "报告.docx".into(),
                size,
                folder,
            })],
        }]
    };
    assert_eq!(
        s.receive("", card("offline_file", "2048")).unwrap(),
        share(false, 2048)
    );
    assert_eq!(
        s.receive("", card("offline_folder", "0")).unwrap(),
        share(true, 0)
    );
    // Any other card still drops the whole message.
    assert!(
        s.receive("", card("online_file", "2048"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_queued_text_is_received_as_a_replay_at_its_time() {
    let mut s = Session {
        chat: true,
        sent: true,
        ..Default::default()
    };
    let doc = "e".repeat(32);
    let frame = direct_document(7, text_parts("稍后"), &doc, Some(1_767_000_000));
    assert_eq!(
        s.receive("", frame).unwrap(),
        [Payload::Replay {
            message: 7,
            document: Some(doc.clone()),
            parts: vec![Part::Text("稍后".into())],
            sent_at: 1_767_000_000
        }]
    );
    let live = direct_document(8, text_parts("现在"), &doc, None);
    assert!(matches!(
        &s.receive("", live).unwrap()[..],
        [Payload::Message { .. }]
    ));
}

#[test]
fn a_sent_secret_is_received_as_one() {
    let mut s = Session {
        chat: true,
        sent: true,
        ..Default::default()
    };
    let frame = secret_document(9, text_parts("只看一次"), &"f".repeat(32));
    assert_eq!(
        s.receive("", frame).unwrap(),
        [Payload::Secret {
            message: 9,
            parts: vec![Part::Text("只看一次".into())],
        }]
    );
}
