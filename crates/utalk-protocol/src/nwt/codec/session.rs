use super::*;
#[derive(Default)]
pub struct Session {
    pub ready: bool,
    pub chat: bool,
    pub port: Option<u16>,
    pub sent: bool,
    pub(super) early_folders: Vec<FolderOffer>,
    pub(super) initial: bool,
    pub(super) info: NativeInfo,
    pub(super) name: String,
    pub(super) department: String,
}
impl Session {
    pub fn supports(&self, bytes: &[u8], file: bool) -> bool {
        if !file {
            return self.chat;
        }
        let code = bytes
            .get(4..8)
            .map(|p| u32::from_be_bytes(p.try_into().unwrap()));
        match code {
            Some(1013..=1015) => self.info.folder_port.is_some(),
            Some(3011) => {
                self.chat
                    && self.info.groups
                    && (self.port.is_some() || self.info.folder_port.is_some())
            }
            Some(5004 | 5005) => self.chat && self.info.groups && self.port.is_some(),
            Some(5006 | 5007) => self.chat && self.info.groups && self.info.folder_port.is_some(),
            _ => self.port.is_some(),
        }
    }

    pub fn receive(
        &mut self,
        uid: &str,
        mut data: Vec<u8>,
    ) -> Result<Vec<Payload>, MalformedFrame> {
        let code = command(&data).ok_or(MalformedFrame)?;
        if code == 4 {
            if data.len() != wire::SIZE
                || data[62] != 0
                || data[8..16] != [0, 0, 0, 1, 0x5f, 0xc1, 0xd8, 0xec]
                || wire::device_id(&data[30..62]).as_deref() != Some(uid)
            {
                return Err(MalformedFrame);
            }
            return Ok(vec![]);
        }
        let Some(tag) = tag(code) else {
            return Ok(vec![]);
        };
        transform(&mut data[8..], false);
        if code == 1000 {
            // Some Windows Classic builds put a fixed-width binary company ID
            // inside XML. We don't use that field. Leave every other byte intact.
            sanitize_company_id(&mut data[8..]);
        }
        let xml = std::str::from_utf8(&data[8..])
            .map_err(|_| MalformedFrame)?
            .trim_end_matches('\0')
            .replace("&nbsp;", " ");

        // Classic clients use an inconsistent closing tag in group metadata.
        let xml = if (3000..=3012).contains(&code) {
            xml.replace("</GROUP_INFO_VER>", "</QGROUP_INFO_VER>")
        } else {
            xml
        };
        if xml.contains("<!") {
            return Err(MalformedFrame);
        }
        let doc = roxmltree::Document::parse_with_options(
            &xml,
            roxmltree::ParsingOptions {
                nodes_limit: 1800,
                ..Default::default()
            },
        )
        .map_err(|_| MalformedFrame)?;
        let root = doc.root_element();
        if !root.has_tag_name(tag) || root.descendants().filter(Node::is_element).count() > 600 {
            return Err(MalformedFrame);
        }
        match code {
            1018 => {
                if !field(root, "USER_ID").is_some_and(|s| s.eq_ignore_ascii_case(uid)) {
                    return Err(MalformedFrame);
                }
                self.ready = true;
            }
            1001 if self.sent => {
                let Some(next) = status(root) else {
                    return Ok(vec![]);
                };
                if self.info.status == Some(next) {
                    return Ok(vec![]);
                }
                self.info.status = Some(next);
            }
            1000 | 1003 => {
                if code == 1003 && !self.sent {
                    return Ok(vec![]);
                }
                let info = if code == 1000 {
                    child(root, "INFO").ok_or(MalformedFrame)?
                } else {
                    child(root, "INFO").unwrap_or(root)
                };
                if code == 1000 {
                    self.early_folders.clear();
                    self.info = NativeInfo::default();
                    self.name.clear();
                    self.department.clear();
                }
                profile::update_profile(&mut self.info, info);
                if let Some(name) = field(info, "NAME").map(str::trim).filter(|s| {
                    !s.is_empty() && s.chars().count() <= 64 && !s.chars().any(char::is_control)
                }) {
                    self.name = name.to_string()
                }
                if let Some(dept) = child(info, "DEPARTMENT") {
                    let parts: Vec<_> = dept
                        .text()
                        .unwrap_or_default()
                        .split('/')
                        .map(str::trim)
                        .collect();
                    // An empty element explicitly clears the department. A malformed
                    // partial update must not remove the user's last valid group.
                    if parts == [""] {
                        self.department.clear();
                    } else if parts.len() <= 3
                        && parts.iter().all(|s| {
                            !s.is_empty()
                                && s.chars().count() <= 32
                                && !s.chars().any(char::is_control)
                        })
                    {
                        self.department = parts.join("/");
                    }
                }
                if code == 1000 {
                    self.initial = true;
                    // Older peers may omit MAJOR/MINOR/BUILD, NET or any
                    // feature. A missing or zero feature only disables it.
                    let supported = |name| {
                        child(root, "FEATURE")
                            .and_then(|f| field(f, name))
                            .is_some_and(|s| !profile::capability_versions(s).is_empty())
                    };
                    self.chat = supported("MSG");
                    self.info.groups = supported("QGROUP") && supported("QGROUP_MSG");
                    self.info.hide_record = supported("HIDE_RECORD");
                    self.info.folder_port = child(root, "NET")
                        .and_then(|n| field(n, "FOLDER_TRAN_TCP_PORT"))
                        .and_then(|s| s.parse::<u16>().ok())
                        .map(u16::swap_bytes)
                        .filter(|&p| p >= 1024 && supported("FOLDER_TRAN"));
                    // Every port in NET is a byte-swapped u16.
                    let net_port = |name| {
                        child(root, "NET")
                            .and_then(|n| field(n, name))
                            .and_then(|s| s.trim().parse::<u16>().ok())
                            .map(u16::swap_bytes)
                            .filter(|&p| p >= 1024)
                    };
                    self.port = net_port("FILE_TRAN_TCP_PORT").filter(|_| supported("FILE_TRAN"));
                    self.info.file_reverse_port =
                        net_port("FILE_TRAN_TCP_REVERSE_PORT").filter(|_| self.port.is_some());
                    self.info.folder_reverse_port = net_port("FOLDER_TRAN_TCP_REVERSE_PORT")
                        .filter(|_| self.info.folder_port.is_some());
                }
            }
            // On reconnect Classic may replay pending offers between profile
            // and READY. Do not grant a route before the handshake completes.
            1013..=1014 if !self.sent && self.initial && self.info.folder_port.is_some() => {
                match parse_folder(code, root) {
                    Some(Payload::Folder(offer))
                        if self.early_folders.len() < 16
                            && !self.early_folders.iter().any(|o| o.task == offer.task) =>
                    {
                        self.early_folders.push(offer)
                    }
                    Some(Payload::FolderOp { task, op: 1, .. }) => {
                        self.early_folders.retain(|o| o.task != task)
                    }
                    _ => {}
                }
                return Ok(vec![]);
            }
            1002 if self.sent => match cues::signature(root) {
                Some(sign) if sign != self.info.signature => self.info.signature = sign,
                _ => return Ok(vec![]),
            },
            _ if !self.sent => return Ok(vec![]),
            1006 | 1008 | 1022..=1025 if self.chat => {
                return Ok(cues::parse(code, root)
                    .map(Payload::Cue)
                    .into_iter()
                    .collect());
            }
            1016 => return Ok(vec![Payload::Heartbeat]),
            1017 => return Ok(vec![Payload::Quit]),
            1007 if self.chat => return Ok(shake::parse(root).into_iter().collect()),
            5004..=5007 if self.chat && self.info.groups => {
                return Ok(share::parse(code, root)
                    .map(Payload::Share)
                    .into_iter()
                    .collect());
            }
            3000..=3012 if self.chat && self.info.groups => {
                return Ok(group::parse(code, root)
                    .map(Box::new)
                    .map(Payload::Group)
                    .into_iter()
                    .collect());
            }
            1004 | 1005 if self.chat => {
                let Some(id) = field(root, "MSG_ID").and_then(number) else {
                    return Ok(vec![]);
                };
                if code == 1005 {
                    return Ok(vec![Payload::Ack { ack: id }]);
                }
                let mut events: Vec<_> = content(root, id, false)
                    .map(|p| delivered(root, p))
                    .into_iter()
                    .collect();
                if !events.is_empty() && cues::wants_receipt(root) {
                    events.push(Payload::Cue(cues::Cue::ReceiptWanted { message: id }));
                }
                return Ok(events);
            }
            1009 if self.port.is_some() => {
                return Ok(file(root).map(Payload::Offer).into_iter().collect());
            }
            1013..=1015 if self.info.folder_port.is_some() => {
                return Ok(parse_folder(code, root).into_iter().collect());
            }
            1019 if self.port.is_some() => {
                return Ok(field(root, "TASK_ID")
                    .and_then(|s| number(s.trim()))
                    .map(|task| Payload::ReverseFile { task })
                    .into_iter()
                    .collect());
            }
            1020 if self.info.folder_port.is_some() => {
                return Ok(folder::folder_task(root)
                    .map(|task| Payload::ReverseFolder { task: task.into() })
                    .into_iter()
                    .collect());
            }
            1010 | 1011 => {
                if let (Some(task), Some(op @ 1..=3)) = (
                    field(root, "TASK_ID").and_then(number),
                    field(root, "OP").and_then(|s| s.parse().ok()),
                ) {
                    return Ok(vec![Payload::Operation {
                        task,
                        op,
                        from_receiver: code == 1011,
                    }]);
                }
                return Ok(vec![]);
            }
            _ => return Ok(vec![]),
        }
        Ok(self.complete())
    }

    /// A usable 1000 handshake arrived, and READY may still be missing.
    pub fn handshake_received(&self) -> bool {
        self.initial && !self.name.is_empty()
    }

    /// Finish the handshake without 1018 READY.
    ///
    /// Classic 3.4.3055 marks a peer as connected on its handshake alone
    /// (FUN_005bdd30 moves the peer from state 1 to 2). Every later
    /// handler only checks for state 2, so READY is not required. The
    /// caller uses this after its READY grace period.
    pub fn assume_ready(&mut self) -> Vec<Payload> {
        if self.sent || !self.handshake_received() {
            return vec![];
        }
        self.ready = true;
        self.complete()
    }

    fn complete(&mut self) -> Vec<Payload> {
        if !(self.ready && self.handshake_received()) {
            return vec![];
        }
        self.sent = true;
        let mut events = vec![Payload::Profile {
            name: self.name.clone(),
            department: self.department.clone(),
            info: self.info.clone(),
            chat: self.chat,
            port: self.port,
        }];
        events.extend(self.early_folders.drain(..).map(Payload::Folder));
        events
    }
}
