use utalk_protocol::*;

fn codec() -> IpMsg {
    IpMsg::new("utalk", "pc").unwrap()
}

#[test]
fn nwt_answer_retains_public_fields_only() {
    // Same layout as the local ShiYeLine answer, all identifying values replaced.
    let raw=b"1@shiyeline:10001:demo:host1:3:\xc0\xee\xc3\xf7A\0test-dept-01\x0000000000000000000000000000000000\0";
    let p = codec().decode(raw).unwrap();
    assert_eq!(p.client, Client::Nwt);
    assert_eq!(p.charset, Charset::Gbk);
    assert_eq!(
        p.body,
        Body::Online {
            kind: Presence::Answer,
            nick: "李明A".into(),
            group: "test-dept-01".into()
        }
    );
}

#[test]
fn gbk_delivery_and_receipt_are_byte_exact() {
    let codec = codec();
    let msg = Body::Text {
        content: "你好:OK\n测试".into(),
        receipt: true,
    };
    let send = b"1:7000:utalk:pc:288:\xc4\xe3\xba\xc3:OK\n\xb2\xe2\xca\xd4\0";
    assert_eq!(codec.encode(7000, &msg, Charset::Gbk).unwrap(), send);
    assert_eq!(codec.decode(&send[..send.len() - 1]).unwrap().body, msg);
    let ack = b"1:7001:utalk:pc:33:7000\0";
    assert_eq!(
        codec.encode(7001, &Body::Ack(7000), Charset::Gbk).unwrap(),
        ack
    );
    assert_eq!(codec.decode(ack).unwrap().body, Body::Ack(7000));
}

#[test]
fn presence_uses_legacy_fields_and_explicit_utf8_extension() {
    let codec = codec();
    let raw =
        b"1:123:u:h:16777217:old\0g\0\nUN:usr\nHN:host\nNN:\xe5\xbc\xa0\xe4\xb8\x89\nGN:new\n\0";
    let p = codec.decode(raw).unwrap();
    assert_eq!(p.charset, Charset::Utf8);
    assert_eq!(p.user, "usr");
    assert_eq!(
        p.body,
        Body::Online {
            kind: Presence::Entry,
            nick: "张三".into(),
            group: "new".into()
        }
    );
    let data = codec.encode(4, &p.body, Charset::Gbk).unwrap();
    assert!(data.starts_with(b"1:4:utalk:pc:16777217:\xd5\xc5\xc8\xfd\0new\0\n"));
    assert_eq!(codec.decode(&data).unwrap().body, p.body);
}

#[test]
fn utf8_only_when_negotiated() {
    let codec = codec();
    let msg = Body::Text {
        content: "中文🛰️".into(),
        receipt: true,
    };
    assert_eq!(codec.encode(3, &msg, Charset::Gbk), Err(Error::Encoding));
    let data = codec.encode(3, &msg, Charset::Utf8).unwrap();
    assert!(data.starts_with(b"1:3:utalk:pc:8388896:"));
    assert_eq!(codec.decode(&data).unwrap().body, msg);
}

#[test]
fn reject_malformed_and_unsupported_messages() {
    let codec = codec();
    for bad in [
        b"".as_slice(),
        b"1:2:a:b:32",
        b"1:a:u:h:32:bad",
        b"1:1:u:h:33:no",
        b"1:1:u:h:32:\x81",
        b"1:1:u:h:4194336:private",
        b"1:1:u:h:2097184:files",
        b"1:1:u:h:544:sealed",
        b"1:1:u:h:4294967296:bad",
        b"1:1:u:h:8388640:\xff",
    ] {
        assert!(codec.decode(bad).is_err(), "{bad:?}");
    }
    assert_eq!(codec.decode(&[b'a'; MAX_PACKET + 1]), Err(Error::TooLong));
    for bad in ["\0bad", "", "   ", &"a".repeat(MAX_PACKET)] {
        let msg = Body::Text {
            content: bad.into(),
            receipt: false,
        };
        assert!(codec.encode(4, &msg, Charset::Gbk).is_err());
    }
    assert!(IpMsg::new("a:b", "h").is_err());
    assert!(IpMsg::validate_nick("abc\nxyz").is_err());
}

#[test]
fn device_login_survives_legacy_and_utf8_headers_with_a_custom_nickname() {
    let device = "前台-PC";
    let sender = IpMsg::new(device, device).unwrap();
    let receiver = codec();
    for body in [
        Body::Online {
            kind: Presence::Entry,
            nick: "张三".into(),
            group: "研发".into(),
        },
        Body::Text {
            content: "测试".into(),
            receipt: true,
        },
        Body::Ack(1),
        Body::Exit,
    ] {
        for encoding in [Charset::Gbk, Charset::Utf8] {
            let bytes = sender.encode(42, &body, encoding).unwrap();
            if matches!(body, Body::Online { .. }) {
                assert!(bytes.starts_with(b"1:42:\xc7\xb0\xcc\xa8-PC:\xc7\xb0\xcc\xa8-PC:"));
            }
            let p = receiver.decode(&bytes).unwrap();
            assert_eq!((p.user.as_str(), p.host.as_str()), (device, device));
            assert_eq!(p.body, body);
        }
    }
    assert!(IpMsg::new("😁", "pc").is_err());
}

#[test]
fn vendor_uid_is_only_read_from_a_valid_presence() {
    let uid = "AB".repeat(16);
    for (version, mode, raw, accept) in [
        ("1@ShiYeLine", 1, uid.clone(), true),
        ("1@shiyeline", 3, uid.clone(), true),
        ("1@shiyeline", 4, uid.clone(), false),
        ("1", 1, uid.clone(), false),
        ("1@shiyeline", 3, "0".repeat(32), false),
        ("1@shiyeline", 3, "z".repeat(32), false),
        ("1@shiyeline", 3, "a".repeat(33), false),
    ] {
        let raw = format!("{version}:15:user:host:{mode}:nick\0dept\0{raw}\0ignored");
        let packet = codec().decode(raw.as_bytes()).unwrap();
        assert_eq!(packet.nwt_uid, accept.then(|| uid.to_lowercase()));
    }
}

#[test]
fn a_utalk_marked_like_nwt_is_still_a_utalk() {
    let codec = IpMsg::new("utalk", "pc")
        .unwrap()
        .with_node(Some("0123456789abcdef0123456789abcdef".into()))
        .unwrap()
        .with_key([7; 32])
        .enable_transfers();
    let online = Body::Online {
        kind: Presence::Entry,
        nick: "测试".into(),
        group: "实验室".into(),
    };
    let plain = codec
        .decode(&codec.encode(1, &online, Charset::Gbk).unwrap())
        .unwrap();
    let raw = ipmsg::shiyeline(codec.encode(1, &online, Charset::Gbk).unwrap()).unwrap();
    assert!(raw.starts_with(b"1@shiyeline:1:utalk:pc:"));
    let tagged = codec.decode(&raw).unwrap();
    // Its extension lines, not the mark, decide what it is.
    assert_eq!(tagged.client, Client::IpMsg);
    assert!(tagged.fingerprint.is_some() && tagged.replies);
    assert_eq!(
        (
            tagged.body,
            tagged.fingerprint,
            tagged.node,
            tagged.replies,
            tagged.folders
        ),
        (
            plain.body,
            plain.fingerprint,
            plain.node,
            plain.replies,
            plain.folders
        )
    );
    // Only presence is marked: a marked reply would read as 内网通 text.
    let reply = Body::Reply {
        content: "好".into(),
        quote: Quote {
            packet: 9,
            mine: false,
            excerpt: "早".into(),
            local: None,
        },
        receipt: true,
    };
    let raw = ipmsg::shiyeline(codec.encode(2, &reply, Charset::Utf8).unwrap()).unwrap();
    let marked = codec.decode(&raw).unwrap();
    assert_eq!(marked.client, Client::Nwt);
    assert!(matches!(marked.body, Body::Text { .. }));
    // Only a plain packet can be marked, and never past the size limit.
    assert!(ipmsg::shiyeline(b"2:1:a:b:1:".to_vec()).is_err());
    let mut full = b"1:".to_vec();
    full.resize(MAX_PACKET, b'x');
    assert_eq!(ipmsg::shiyeline(full), Err(Error::TooLong));
}
