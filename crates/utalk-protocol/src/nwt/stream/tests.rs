//! Byte fixtures derived from Windows Classic captures used by the core
//! transport tests. No frame here is produced by the encoder under test.
use super::{Mismatch, Opening, PREFIX, Prefix, file, folder, opening};

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}
fn prefix(b: &[u8]) -> [u8; PREFIX] {
    b[..PREFIX].try_into().unwrap()
}

#[test]
fn file_request_layout() {
    let b = file::request(0x3000_0000_0000_0123);
    assert_eq!(b.len(), 500);
    assert_eq!(&b[..12], &hex("000001f4 00000001 00000001"));
    assert_eq!(&b[52..60], &hex("30000000 00000123"));
    assert!(b[12..52].iter().chain(&b[60..]).all(|x| *x == 0));
    assert_eq!(opening(&prefix(&b)), Ok((Opening::File, 500)));
    assert_eq!(file::parse_request(&b), Ok(0x3000_0000_0000_0123));
    assert_eq!(file::parse_request(&vec![0; 500]), Err(Mismatch));
}

// Captured from Windows Classic 3.4.3055 dialing our reverse port: kind 100,
// our task number at 52. The bytes after it were not zero and mean nothing.
#[test]
fn reverse_hello_layout() {
    let b = file::hello(4242);
    assert_eq!(b.len(), 560);
    assert_eq!(&b[..12], &hex("00000230 00000001 00000064"));
    assert_eq!(&b[52..60], &hex("00000000 00001092"));
    assert!(b[12..52].iter().chain(&b[60..]).all(|x| *x == 0));
    assert_eq!(opening(&prefix(&b)), Ok((Opening::Reverse, 560)));
    assert_eq!(file::parse_hello(&b), Ok(4242));
    let mut junk = b.clone();
    junk[60..].fill(0xcd);
    junk[12..52].fill(0x11);
    assert_eq!(file::parse_hello(&junk), Ok(4242));
    assert_eq!(file::parse_hello(&vec![0; 560]), Err(Mismatch));
    assert_eq!(file::parse_hello(&b[..500]), Err(Mismatch));
}

// Static layout from Windows Classic 3.4.3055: FUN_006561c0 allocates 0x46c
// bytes, zeroes them, writes family 2, kind 100 and copies the task string
// (at most 300 UTF-16 units) to offset 32. FUN_0064aa60 accepts length
// >= 0x46c and kind 100, then looks the string up among folder sends.
#[test]
fn folder_reverse_hello_layout() {
    let task = "{6F9619FF-8B86-D011-B42D-00C04FC964FF}";
    let b = folder::reverse_hello(task);
    assert_eq!(b.len(), 1132);
    assert_eq!(&b[..12], &hex("0000046c 00000002 00000064"));
    assert_eq!(&b[32..36], &[b'{', 0, b'6', 0]);
    assert!(b[12..32].iter().all(|x| *x == 0));
    assert!(b[32 + 2 * task.len()..].iter().all(|x| *x == 0));
    assert_eq!(opening(&prefix(&b)), Ok((Opening::FolderReverse, 1132)));
    assert_eq!(folder::reverse_task(&b).as_deref(), Ok(task));
    assert_eq!(folder::reverse_task(&b[..1131]), Err(Mismatch));
    assert_eq!(folder::reverse_task(&vec![0; 1132]), Err(Mismatch));
}

#[test]
fn openings_accept_only_known_family_and_length_pairs() {
    let folder = hex("000002ac 00000002 00000001");
    assert_eq!(opening(&prefix(&folder)), Ok((Opening::Folder, 684)));
    for bad in [
        "000001f4 00000002 00000001", // file length, folder family
        "000002ac 00000001 00000001", // folder length, file family
        "000001f4 00000001 00000002", // wrong kind
        "0000006c 00000001 00000001", // control length
        "00000230 00000001 00000001", // hello length, request kind
        "000001f4 00000001 00000064", // request length, hello kind
        "00000230 00000002 00000064", // hello in the folder family
        "0000046c 00000001 00000064", // folder reverse length, file family
        "0000046c 00000002 00000001", // folder reverse length, hello kind
        "000002ac 00000002 00000064", // folder hello length, reverse kind
    ] {
        assert_eq!(opening(&prefix(&hex(bad))), Err(Mismatch), "{bad}");
    }
}

#[test]
fn file_meta_and_windows_resume_request() {
    let meta = file::Meta {
        fid: 7,
        size: 75007,
        modified: 55,
    };
    let b = file::meta(meta);
    assert_eq!(
        b[..76],
        hex(
            "0000006c 00000001 00000002 00000000 00000000 00000000 00000000 00000000
             00000000 00000000 00000000 00000000 00000000
             00000000 00000007 00000000 000124ff 00000000 00000037"
        )[..]
    );
    assert_eq!(file::parse_meta(&b), Ok(meta));
    assert_eq!(
        file::check_prefix(&prefix(&b), file::Kind::Meta, 108),
        Ok(108)
    );
    assert_eq!(
        file::check_prefix(&prefix(&b), file::Kind::Resume, 108),
        Err(Mismatch)
    );

    // Windows Classic sends the saved length in a type 3 request and fills
    // the rest with junk that is not data.
    let mut request = [0x5a; 108];
    request[..12].copy_from_slice(&hex("0000006c 00000001 00000003"));
    request[52..60].copy_from_slice(&hex("30000000 00000123"));
    request[60..68].copy_from_slice(&hex("00000000 00c00000"));
    assert_eq!(
        file::check_prefix(&prefix(&request), file::Kind::Resume, 108),
        Ok(108)
    );
    assert_eq!(
        file::parse_resume(&request),
        Ok((0x3000_0000_0000_0123, 12 * 1024 * 1024))
    );
    assert_eq!(&file::resume(7, 9)[..12], &request[..12]);
}

#[test]
fn file_data_frames_must_continue_the_same_file() {
    let mut b = hex(
        "0000006c 00000001 00000004 00000000 00000000 00000000 00000000 00000000
         00000000 00000000 00000000 00000000 00000000
         00000000 00000007 00000000 00000008 00000000 00000000 00000008
         00000000 00000000 00000000 00000000 00000000",
    );
    b.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    assert_eq!(b.len(), 108);
    assert_eq!(
        file::check_prefix(&prefix(&b), file::Kind::Data, 0),
        Ok(108)
    );
    assert_eq!(file::parse_data(&b, 7, 8, 0), Ok(&b"\x89PNG\r\n\x1a\n"[..]));
    let mut encoded = file::data(7, 8, 0, 8);
    encoded[file::DATA..].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    assert_eq!(encoded, b);
    // Same faults as the core download test: file ID, size, offset, length
    // word, truncated payload.
    for (at, value) in [(59, 6), (67, 7), (75, 1), (79, 9)] {
        let mut bad = b.clone();
        bad[at] = value;
        assert_eq!(file::parse_data(&bad, 7, 8, 0), Err(Mismatch), "{at}");
    }
    assert_eq!(file::parse_data(&b[..105], 7, 8, 0), Err(Mismatch));
    // A payload past the announced size.
    assert_eq!(file::parse_data(&b, 7, 8, 1), Err(Mismatch));
    assert_eq!(file::parse_data(&b, 7, 4, 0), Err(Mismatch));
    for len in ["00000063", "00080001"] {
        let p = hex(&format!("{len} 00000001 00000004"));
        assert_eq!(
            file::check_prefix(&prefix(&p), file::Kind::Data, 0),
            Err(Mismatch)
        );
    }
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

#[test]
fn folder_hello_and_reply() {
    let mut b = [0u8; 684];
    b[..12].copy_from_slice(&[0, 0, 2, 172, 0, 0, 0, 2, 0, 0, 0, 1]);
    b[32..38].copy_from_slice(b"a\0b\0c\0");
    b[635] = 1;
    b[643] = 3;
    let hello = folder::Hello {
        task: "abc".into(),
        entries: 1,
        total: 3,
    };
    assert_eq!(folder::Hello::parse(&b), Ok(hello.clone()));
    assert_eq!(hello.encode(), b);
    folder::check(&b, folder::Kind::Hello, 684, 684).unwrap();
    assert_eq!(
        folder::check(&b, folder::Kind::Reply, 684, 684),
        Err(Mismatch)
    );
    assert_eq!(Prefix::parse(&prefix(&b)).len, 684);

    let reply = folder::reply("abc");
    assert_eq!(reply.len(), 672);
    assert_eq!(&reply[..12], &[0, 0, 2, 160, 0, 0, 0, 2, 0, 0, 0, 2]);
    assert_eq!(&reply[32..38], b"a\0b\0c\0");
    assert_eq!(folder::reply_task(&reply), Ok("abc".into()));

    // Empty and unterminated paths are both invalid.
    let mut empty = b;
    empty[32..38].fill(0);
    assert_eq!(folder::Hello::parse(&empty), Err(Mismatch));
    let mut full = b;
    full[32..632].fill(b'x');
    assert_eq!(folder::Hello::parse(&full), Err(Mismatch));
}

#[test]
fn folder_list_rows() {
    let mut list = [0u8; 711];
    list[..12].copy_from_slice(&[0, 0, 2, 199, 0, 0, 0, 2, 0, 0, 0, 3]);
    list[35] = 1;
    let name = utf16(r"子\x");
    list[76..76 + name.len()].copy_from_slice(&name);
    list[676] = 1;
    list[688] = 3;
    let entry = folder::Entry {
        path: r"子\x".into(),
        directory: false,
        index: 0,
        size: 3,
        modified: 0,
    };
    assert_eq!(folder::parse_list(&list, 0, 1), Ok(vec![entry.clone()]));
    assert_eq!(folder::list(std::slice::from_ref(&entry)), list);
    // Wrong index, more rows than announced, bad type byte, empty flag
    // inconsistent with size.
    let mut wrong = list;
    wrong[680] = 1;
    assert_eq!(folder::parse_list(&wrong, 0, 1), Err(Mismatch));
    assert_eq!(folder::parse_list(&list, 1, 1), Err(Mismatch));
    assert_eq!(folder::parse_list(&list, 0, 0), Err(Mismatch));
    let mut kind = list;
    kind[676] = 3;
    assert_eq!(folder::parse_list(&kind, 0, 1), Err(Mismatch));
    let mut flag = list;
    flag[700] = 1;
    assert_eq!(folder::parse_list(&flag, 0, 1), Err(Mismatch));
    let mut directory = list;
    directory[676] = 2;
    assert_eq!(folder::parse_list(&directory, 0, 1), Err(Mismatch));
}

#[test]
fn folder_request_marker_data_and_ack() {
    // Windows Classic skips a nonempty file at offset zero, then requests the
    // rest of the next one from 5 MiB.
    let mut request = vec![0u8; 128];
    request[..12].copy_from_slice(&[0, 0, 0, 128, 0, 0, 0, 2, 0, 0, 0, 4]);
    request[35] = 2;
    request[76 + 15] = 1;
    request[102 + 3] = 1;
    request[106..114].copy_from_slice(&(5u64 << 20).to_be_bytes());
    let rows = vec![
        folder::Request {
            index: 0,
            offset: 0,
            skip: true,
        },
        folder::Request {
            index: 1,
            offset: 5 << 20,
            skip: false,
        },
    ];
    assert_eq!(folder::parse_request(&request, 2), Ok(rows.clone()));
    assert_eq!(folder::request(&rows), request);
    assert_eq!(folder::parse_request(&request, 1), Err(Mismatch));
    let mut skip = request.clone();
    skip[76 + 15] = 2;
    assert_eq!(folder::parse_request(&skip, 2), Err(Mismatch));

    // Classic family 2 carries the length at +36 and the operation at +40.
    let mut marker = [0u8; 55];
    marker[3] = 55;
    marker[7] = 2;
    marker[11] = 5;
    marker[39] = 1;
    marker[43] = 2;
    assert_eq!(folder::data(0, folder::Op::Start, 1), marker);
    assert_eq!(
        folder::parse_data(&marker),
        Ok(folder::DataHeader {
            index: 0,
            len: 1,
            op: 2
        })
    );
    let mut data = folder::data(0, folder::Op::Bytes, 3);
    data[folder::DATA..].copy_from_slice(b"abc");
    assert_eq!(
        &data[..12],
        &[0, 0, 0, 57, 0, 0, 0, 2, 0, 0, 0, 5],
        "54-byte header plus payload"
    );
    assert_eq!((data[39], data[43]), (3, 0));

    let mut ack = [0u8; 58];
    ack[..12].copy_from_slice(&[0, 0, 0, 58, 0, 0, 0, 2, 0, 0, 0, 6]);
    ack[35] = 1;
    ack[43] = 3;
    ack[47] = 1;
    let parsed = folder::Ack {
        index: 1,
        done: 3,
        skip: 1,
    };
    assert_eq!(folder::parse_ack(&ack), Ok(parsed));
    assert_eq!(folder::ack(parsed), ack);
    assert_eq!(&folder::end()[..12], &[0, 0, 0, 72, 0, 0, 0, 2, 0, 0, 0, 7]);
    assert_eq!(
        &folder::finish()[..12],
        &[0, 0, 0, 72, 0, 0, 0, 2, 0, 0, 0, 8]
    );
}
