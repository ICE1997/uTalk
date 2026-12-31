use utalk_protocol::{Body, Charset, Codec, FileMeta, IpMsg, Presence};

fn codec() -> IpMsg {
    IpMsg::new("a", "b").unwrap().enable_transfers()
}

#[test]
fn legacy_attachment_and_getfile_use_different_number_bases() {
    let packet = b"1:31:a:b:2097440:\0\x31\x37:\xd6\xd0.txt:100000001:ab:1:\x07\0";
    let codec = codec();
    let parsed = codec.decode(packet).unwrap();
    let Body::Files { files, .. } = &parsed.body else {
        panic!()
    };
    assert_eq!(
        files[0],
        FileMeta {
            id: 17,
            name: "中.txt".into(),
            size: 4_294_967_297,
            modified: 171,
            image: false
        }
    );
    assert_eq!(
        codec.encode(31, &parsed.body, Charset::Gbk).unwrap(),
        packet
    );
    let request = Body::GetFile {
        packet: 31,
        file: 17,
        offset: 65535,
    };
    assert_eq!(
        codec.encode(3, &request, Charset::Gbk).unwrap(),
        b"1:3:a:b:96:1f:11:ffff:\0"
    );
    assert_eq!(
        codec
            .decode(b"1@shiyeline:3:a:b:96:1f:11:ffff:\0")
            .unwrap()
            .body,
        request
    );
    assert_eq!(
        codec.decode(b"1:4:a:b:97:31\0").unwrap().body,
        Body::Release(31)
    );
}

#[test]
fn clipboard_and_multiple_files() {
    let codec = codec();
    let bytes = codec
        .encode(
            4,
            &Body::Online {
                kind: Presence::Entry,
                nick: "abc".into(),
                group: String::new(),
            },
            Charset::Gbk,
        )
        .unwrap();
    let packet = codec.decode(&bytes).unwrap();
    assert!(packet.files && packet.clipboard);
    let wire =
        "1:19:a:b:10486048:说明\0\x31:图片.png:10:0:20:8=0:\x07\x32:x:1:0:1:\x07\0".as_bytes();
    let body = codec.decode(wire).unwrap().body;
    let Body::Files { files, content, .. } = &body else {
        panic!()
    };
    assert_eq!(content, "说明");
    assert!(files[0].image && !files[1].image);
    assert_eq!(codec.encode(19, &body, Charset::Utf8).unwrap(), wire);
}

#[test]
fn rejects_unsafe_names_unsupported_types_and_ambiguous_offers() {
    for name in [
        "../x",
        "..\\x",
        "a:b",
        "NUL.txt",
        "COM1",
        "lpt2.zip",
        "test.",
        "bad\nfile",
        "..",
        "X | Y",
        ".utalk-0123456789abcdef0123456789abcdef-x.part",
        ".UTALK-A.PART",
    ] {
        assert!(
            codec()
                .decode(format!("1:2:a:b:2097184:\0\x31:{name}:2:0:1:\x07\0").as_bytes())
                .is_err(),
            "{name}"
        );
    }
    for entry in [
        "1:dir:0:1:2:",
        "1:x:1:1:1:\x071:y:1:1:1:",
        "1:x:-1:1:1:",
        "1:x:ffffffffffffffff:1:1:",
    ] {
        assert!(
            codec()
                .decode(format!("1:2:a:b:2097184:\0{entry}\x07\0").as_bytes())
                .is_err()
        );
    }
}

#[test]
fn nwt_per_file_rejection_has_two_hex_fields() {
    let codec = codec();
    let frame = b"1:8:a:b:230:10ab\0\x31f\0";
    let body = Body::RejectFile {
        packet: 0x10ab,
        file: 31,
    };
    assert_eq!(codec.decode(frame).unwrap().body, body);
    assert_eq!(codec.encode(8, &body, Charset::Gbk).unwrap(), frame);
    for invalid in [
        b"1@shiyeline:8:a:b:230:426731:\0".as_slice(),
        b"1:8:a:b:230:10ab\0\0",
        b"1:8:a:b:230:10ab\0fffffffff\0",
        b"1:8:a:b:230:10ab\0z\0",
        b"1:8:a:b:230:10ab\0f\0tail",
    ] {
        assert!(codec.decode(invalid).is_err())
    }
}

#[test]
fn reverse_requests_are_utalk_only_and_announced_with_secure_transfers() {
    let codec = codec();
    let request = Body::Reverse {
        packet: 31,
        file: 17,
        ticket: 0xbeef,
    };
    let bytes = codec.encode(3, &request, Charset::Utf8).unwrap();
    assert_eq!(bytes, b"1:3:a:b:8388855:UTV1:1f:11:beef:\0");
    assert_eq!(codec.decode(&bytes).unwrap().body, request);
    // 内网通's tag, another flag set or a zero ticket: not ours.
    for bad in [
        &b"1@shiyeline:3:a:b:8388855:UTV1:1f:11:beef:\0"[..],
        b"1:3:a:b:8389111:UTV1:1f:11:beef:\0",
        b"1:3:a:b:8388855:UTV1:1f:11:0:\0",
        b"1:3:a:b:8388855:1f:11:beef:\0",
    ] {
        assert!(
            codec.decode(bad).is_err(),
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
    let zero = Body::Reverse {
        packet: 1,
        file: 1,
        ticket: 0,
    };
    assert!(codec.encode(3, &zero, Charset::Utf8).is_err());

    // Only a secure presence that offers transfers announces it.
    let online = Body::Online {
        kind: Presence::Entry,
        nick: "a".into(),
        group: String::new(),
    };
    let secure = codec.clone().with_key([7; 32]);
    let peer = codec
        .decode(&secure.encode(1, &online, Charset::Utf8).unwrap())
        .unwrap();
    assert!(peer.reverse && peer.resume && peer.folders);
    // Group folders also need groups.
    assert!(!peer.room_folders);
    let grouped = secure
        .with_node(Some("0123456789abcdef0123456789abcdef".into()))
        .unwrap();
    let member = codec
        .decode(&grouped.encode(1, &online, Charset::Utf8).unwrap())
        .unwrap();
    assert!(member.room_folders && member.node.is_some());
    let plain = codec
        .decode(&codec.encode(1, &online, Charset::Utf8).unwrap())
        .unwrap();
    assert!(!plain.reverse);
    let quiet = IpMsg::new("a", "b").unwrap().with_key([7; 32]);
    let quiet = codec
        .decode(&quiet.encode(1, &online, Charset::Utf8).unwrap())
        .unwrap();
    assert!(!quiet.reverse);
}
