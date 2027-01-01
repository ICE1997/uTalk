// Playwright 会把此函数序列化到每个新页面。请将测试数据与命令处理留在函数内，避免依赖 Node 作用域。
export function desktop() {
  window.isTauri = true;
  const peers = {
    a: {
      node: "a".repeat(32),
      fingerprint:
        "9b35dc61c88b41eab332fa0ad4e9b6aabf6c79757628497240e0abb391ec832a",
      nick: "林清",
      addr: "192.0.2.11:2425",
      user: "qing",
      host: "pc-a",
      group: "设计",
      charset: "Utf8",
      replies: true,
      clipboard: true,
      client: "IPMsg",
    },
    b: {
      nick: "陈松",
      addr: "192.0.2.12:2425",
      user: "song",
      host: "pc-b",
      group: "研发",
      charset: "Gbk",
      replies: false,
      clipboard: false,
      client: "内网通",
    },
  };
  const at = Date.now() - 900000;
  const msg = (id, text, mine = false) => ({
    id,
    text,
    status: mine ? "delivered" : null,
    at: at + id * 4500,
    packet: String(id),
  });
  const doc = {
    uid: "f1",
    file: { name: "排期.xlsx", size: 20387, image: false },
    stage: "completed",
    done: 20387,
    outgoing: false,
    path: "D:/Files/排期.xlsx",
  };
  const messages = {
    a: [
      msg(1, "明天上午十点开会，可以吗？"),
      msg(2, "可以，我把排期发给你。", true),
      { ...msg(3, "[文件] 排期.xlsx"), transfer: doc },
      msg(4, "周五可以发第一版吗？"),
    ],
    b: [msg(5, "今天先确定评审时间。"), msg(6, "收到", true)],
  };
  // Rejected commands carry src-tauri's CommandError: a code and the message.
  const rejection = (code, message) => ({ code, message });
  const handlers = {};
  const marks = new Map();
  let phrases = [{ id: 1, category: "日常", body: "收到，谢谢！" }];
  window.fireReminders = () => {
    for (const m of marks.values()) if (m.due) m.notified = true;
    handlers["utalk-reminder"]();
  };
  let currentListener = 0;
  let seat;
  const announce = (event) => handlers["utalk-event"](event);
  const idle = {
    waiting: "",
    bound: "",
    tcp: false,
    nwt: false,
    profiles: false,
  };
  let networkStatus = idle;
  window.loseNetwork = () => {
    networkStatus = { ...idle, waiting: "网卡不可用" };
    handlers["utalk-link"](networkStatus);
  };
  const queueListeners = new Map();
  handlers["utalk-outbox"] = (payload) => {
    for (const fn of queueListeners.values()) fn({ payload });
  };
  window.openUnread = () => handlers["utalk-unread"]();
  window.queueChanged = (key = "a") => handlers["utalk-outbox"](key);
  window.peerOffline = (key = "a") => announce({ type: "offline", key });
  window.notice = announce;
  window.peerOnline = (key = "a") =>
    announce({ type: "online", key, peer: peers[key] });
  // The live 内网通 card says whether the peer takes pushed files.
  window.allowPush = (active_send) =>
    announce({
      type: "online",
      key: "a",
      peer: {
        ...peers.a,
        native_info: {
          groups: false,
          status: null,
          signature: "",
          custom_avatar: false,
          active_send,
        },
      },
    });
  window.echoOnline = () =>
    announce({
      type: "online",
      key: "local:echo",
      peer: { ...peers.a, nick: "回声助手", addr: "127.0.0.1:31000" },
    });
  window.echoMessage = () =>
    announce({
      type: "message",
      key: "local:echo",
      message: msg(34, "回声测试"),
    });
  window.mockProgress = (item) =>
    announce({ type: "transfer", key: "a", item });
  // Cards announced by mockTransfer, by transfer UID, for receive_again.
  const mockedCards = new Map();
  window.mockTransfer = ({ id, item }) => {
    const message = {
      ...msg(id, "[文件] " + item.file.name, item.outgoing),
      transfer: item,
    };
    mockedCards.set(item.uid, message);
    announce({ type: "message", key: "a", message });
  };
  window.mockRecall = (id) =>
    announce({
      type: "revised",
      key: "a",
      message: { ...msg(id, "消息已撤回"), recalled: true },
    });
  window.receiveNwt = (raw) => {
    const message = {
      ...msg(75 + messages.b.length, raw === "2" ? "2" : "1"),
      original_text: raw,
    };
    messages.b.push(message);
    announce({ type: "message", key: "b", message });
  };
  window.directDocument = (mine = true) => {
    const key = "192.0.2.13:2425";
    const document = "e".repeat(32);
    const device = "nwt:" + "a".repeat(32) + ":" + document;
    const photo = {
      ...doc,
      outgoing: mine,
      classic_document: document,
      uid: "direct-image",
      file: { name: "样图.png", size: 80, image: true },
    };
    for (const [i, text] of [
      "看一下这份设计稿",
      "[图片] 样图.png",
      "边距已经调整了",
    ].entries()) {
      const message = {
        ...msg(90 + i, text, mine),
        at: Date.now(),
        transfer: i === 1 ? photo : null,
        device: !mine && i === 2 ? device + ":t2" : device,
        document_id: device,
      };
      (messages[key] ??= []).push(message);
      announce({ type: "message", key, message });
    }
  };
  window.receiveNative = (text, transfer) => {
    const key = "192.0.2.13:2425";
    const message = {
      ...msg(90 + (messages[key]?.length ?? 0), text),
      transfer,
    };
    (messages[key] ??= []).push(message);
    announce({ type: "message", key, message });
  };
  window.dropTest = (pos) => handlers["utalk-drag"]([pos, "drop-folder"]);
  // As the backend's native merge: history and queued rows follow the device,
  // then every window hears about it.
  const relocate = (old, current, uid = "a".repeat(32)) => {
    const from = "nwt:" + old + ":" + uid;
    const to = "nwt:" + current + ":" + uid;
    messages[to] = [...(messages[from] ?? []), ...(messages[to] ?? [])];
    delete messages[from];
    const moves = (window.relocations ??= {});
    moves[to] = [
      ...(moves[from] ?? []),
      ...(moves[to] ?? []),
      { from: old.split(":")[0], to: current.split(":")[0], at: Date.now() },
    ];
    delete moves[from];
    let queued = 0;
    for (const row of window.outbox ?? [])
      if (row.key === from) {
        row.key = to;
        queued++;
      }
    const result = {
      from,
      to,
      profile: null,
      muted: false,
      unread: 0,
      first_unread: null,
      queued,
    };
    handlers["utalk-relocated"]?.(result);
    handlers["utalk-outbox"](from);
    handlers["utalk-outbox"](to);
    return result;
  };
  window.relocate = relocate;
  window.newAddress = (old, nick = "赵凡") => {
    const addr = old ? "192.0.2.13:2425" : "192.0.2.22:2425";
    const key = "nwt:" + addr + ":" + "a".repeat(32);
    const peer = {
      ...peers.b,
      addr,
      nwt_uid: "a".repeat(32),
      nick,
      user: "",
      host: "",
      native_profile: true,
      native_chat: true,
      nwt_thread: true,
      discovery_only: true,
    };
    announce({ type: "online", key, peer });
    if (old) {
      const message = msg(120, "旧地址的记录");
      messages[key] = [message];
      announce({ type: "message", key, message });
    }
  };
  window.groupChannel = (groups) =>
    announce({
      type: "online",
      key: "a",
      peer: {
        ...peers.a,
        native_info: {
          groups,
          status: null,
          signature: "",
          custom_avatar: false,
        },
      },
    });
  window.presence = (state, info, uid = "a".repeat(32)) => {
    const addr = "192.0.2.13:2425";
    if (state === "ready" || state === "gone")
      announce({
        type: "offline",
        key: state === "gone" ? "new-contact" : addr,
        last_seen: Date.now() - 600_000,
      });
    if (state !== "gone")
      announce({
        type: "online",
        key:
          state === "ready"
            ? "new-contact"
            : state === "moved"
              ? "moved-contact"
              : state === "replacement"
                ? "replacement-contact"
                : addr,
        peer: {
          ...peers.b,
          addr: state === "moved" ? "192.0.2.22:2425" : addr,
          nwt_uid: state === "replacement" ? "b".repeat(32) : uid,
          native_profile: state !== "device",
          native_info: info,
          native_file_port: state === "media" ? 49201 : null,
          native_chat: state === "chat" || state === "media",
          nwt_thread: state === "chat" || state === "media",
          ...(state !== "ready"
            ? {
                discovery_only: true,
                user: "",
                host: "",
                nick:
                  state === "device"
                    ? "192.0.2.13"
                    : state === "replacement"
                      ? "王丹"
                      : "李川",
                group:
                  state === "device"
                    ? ""
                    : state === "replacement"
                      ? "总部/财务"
                      : "总部/研发/平台",
              }
            : {
                user: "li",
                host: "pc-c",
                nick: "李川",
                group: "总部/研发/平台",
              }),
        },
      });
  };
  const directory = JSON.parse(localStorage.getItem("test-roster") || "[]");
  const me = { id: "d".repeat(32), nick: "uTalk", joined: true };
  const lin = { id: peers.a.node, nick: "林清", joined: true };
  const details = (id, author, deliveries = []) => ({
    id,
    author,
    mentions: [],
    deliveries,
  });
  window.invite = (native = false) => {
    const id = (native ? "nwt:" : "") + "f".repeat(32);
    seat = {
      ...(native ? { native: { confirmed: false, synced: false } } : {}),
      state: "invited",
      me: me.id,
      room: {
        id,
        name: "绘图小组",
        owner: lin.id,
        version: 1,
        members: native
          ? [{ ...lin, nick: "李川" }]
          : [lin, { ...me, joined: false }],
        announcement: "周一同步",
      },
    };
    messages["room:" + id] = [];
    announce({ type: "room", seat });
  };
  window.groupTransfer = () => {
    window.invite(true);
    const key = "room:" + seat.room.id;
    const statuses = [
      "delivered",
      "offline",
      "pending",
      "interrupted",
      "failed",
      "rejected",
    ];
    const deliveries = statuses.map((status, i) => ({
      status,
      member: {
        nick: ["小陈", "小周", "小林", "小赵", "小王", "小刘"][i],
        joined: true,
        id: "id" + i,
      },
      individual: true,
      uid: "member" + i,
    }));
    seat = {
      ...seat,
      state: "active",
      native: { synced: true },
      room: { ...seat.room, members: [me, ...deliveries.map((d) => d.member)] },
    };
    announce({ type: "room", seat });
    const item = {
      uid: "member0",
      file: { name: "项目资料.zip", size: 1048576 },
      outgoing: true,
      stage: "completed",
      group_share: {
        room: seat.room.id,
        post: "g25",
        member: "id0",
        ticket: null,
        durable: true,
      },
      done: 1048576,
    };
    announce({
      type: "message",
      key,
      message: {
        ...msg(247, "项目资料.zip", true),
        details: details("g25", me, deliveries),
        transfer: item,
      },
    });
    announce({
      type: "transfer",
      key,
      item: {
        ...item,
        uid: "member2",
        stage: "transferring",
        done: 262144,
        bps: 131072,
      },
    });
  };
  window.groupMention = () => {
    window.invite(true);
    seat = {
      ...seat,
      state: "active",
      native: { synced: true },
      room: { ...seat.room, members: [me, lin] },
    };
    announce({ type: "room", seat });
    const key = "room:" + seat.room.id;
    const message = {
      ...msg(248, "@uTalk 请确认"),
      details: { ...details("g26", lin), mentions: [me.id] },
    };
    messages[key].push(message);
    announce({ type: "message", key, message });
    return key;
  };
  window.pendingGroup = () => {
    window.invite(true);
    const key = "room:" + seat.room.id;
    const members = [lin, { id: "b".repeat(32), nick: "陈松", joined: true }];
    seat = {
      ...seat,
      state: "active",
      native: { synced: true, confirmed: true },
      room: { ...seat.room, members: [me, ...members] },
    };
    announce({ type: "room", seat });
    const message = msg(91, "测试版本", true);
    const deliveries = members.map((member, i) => ({
      member,
      status: i ? "offline" : "failed",
    }));
    message.details = details("g91", me, deliveries);
    message.status = "timeout";
    messages[key].push(message);
    window.roomTasks = deliveries.map(({ member, status }) => ({
      key,
      id: message.id,
      member: member.id,
      nick: member.nick,
      room: seat.room.name,
      text: message.text,
      at: message.at,
      status,
      auto_until: 0,
    }));
    announce({ type: "message", key, message });
    return key;
  };
  window.roomFile = (individual = false, failed = false) => {
    const key = "room:" + seat.room.id;
    const message = {
      ...msg(individual ? 123 : failed ? 124 : 12, "[文件] 评审附件.bin", true),
      at: Date.now(),
      details: details("three", me, [
        {
          uid: individual
            ? "member-task"
            : failed
              ? "failed-recipient"
              : "group-id",
          individual,
          member: seat.room.members[1],
          status: individual || failed ? "failed" : "delivered",
          summary: {
            done: 1048576,
            resumed: 0,
            repeated: true,
            elapsed_ms: 2000,
          },
        },
      ]),
      transfer: {
        ...doc,
        uid: individual ? "member-task" : "group-id",
        file: { name: "评审附件.bin", size: 1048576, image: false },
        classic_document: individual ? undefined : "three",
        folder: failed,
        group_share: {
          room: seat.room.id,
          post: "three",
          member: lin.id,
          ticket: individual ? null : "original",
          durable: individual || failed,
          auto_until: individual ? Date.now() / 1000 + 3600 : 0,
        },
        done: 1048576,
        outgoing: true,
      },
    };
    messages[key].push(message);
    announce({ type: "message", key, message });
  };
  // Two interrupted incoming group cards. Only the first knows where its
  // checkpoint is, so only it can continue by itself.
  window.roomIncoming = () => {
    const key = "room:" + seat.room.id;
    for (const [id, uid, dir] of [
      [125, "in-resume", "D:/Files"],
      [126, "in-plain", undefined],
    ]) {
      const message = {
        ...msg(id, "[文件] 设计稿" + id + ".bin"),
        at: Date.now(),
        details: details("in" + id, seat.room.members[1], []),
        transfer: {
          ...doc,
          uid,
          file: { name: "设计稿" + id + ".bin", size: 2097152, image: false },
          stage: "failed",
          done: 524288,
          retained: 524288,
          path: null,
          group_share: {
            room: seat.room.id,
            post: "in" + id,
            member: lin.id,
            ticket: "t" + id,
            durable: false,
            auto_until: 0,
            ...(dir ? { resume_dir: dir } : {}),
          },
        },
      };
      messages[key].push(message);
      announce({ type: "message", key, message });
    }
  };
  window.peerTyping = (key = "192.0.2.13:2425") =>
    announce({ type: "typing", key });
  window.receiveText = (text) => {
    const message = msg(35, text);
    messages.a.push(message);
    announce({ type: "message", key: "a", message });
  };
  window.imagePost = (id = 36) => {
    const image = {
      ...doc,
      uid: id === 36 ? "image" : "image" + id,
      file: { name: "样图.png", size: 80, image: true },
    };
    const message = { ...msg(id, "[图片] 样图.png"), transfer: image };
    messages.a.push(message);
    announce({ type: "message", key: "a", message });
  };
  const muted = new Set(),
    hidden = new Set();
  let prefs = {
    adapter: "",
    broadcast: true,
    manual: [],
    subnets: [],
    autoConnect: false,
    nwt: true,
    nativeOnly: false,
    department: "",
  };
  const calls = (window.calls = []);
  window.batchEvents = [];
  const picks = {
    picked: { token: "picked", name: "排期.xlsx", size: 20387 },
    folder: {
      token: "folder-token",
      name: "设计资料",
      size: 1540096,
      items: 18,
    },
    image: { token: "photo-token", name: "设计稿.png", size: 512 },
  };
  async function queueComposition({ key, peer, parts, reply }) {
    if (window.failQueue) throw rejection("invalid", window.failQueue);
    if (window.pauseQueue)
      await new Promise((done) => (window.releaseQueue = done));
    const previous = window.outbox ?? [];
    const added = [];
    let id = Math.max(0, ...previous.map((item) => item.id));
    const expires = Math.floor(Date.now() / 1000) + 86400;
    const native = !!peer.nwt_uid && !peer.fingerprint;
    let documentEnd = 0;
    for (const [i, part] of parts.entries()) {
      const file = part.kind === "file" && !part.picture;
      let row = added.at(-1);
      if (i >= documentEnd) {
        let images = 0;
        let end = i;
        while (native && end < parts.length && end - i < 33) {
          const next = parts[end];
          if (next.kind === "file" && !next.picture) break;
          if (next.kind !== "text" && ++images > 16) break;
          end++;
        }
        documentEnd = images ? end : i + 1;
        row = {
          id: ++id,
          key,
          body: "",
          state: "waiting",
          reply: null,
          images: 0,
        };
        added.push(row);
      }
      if (file) {
        const choice = Object.values(picks).find(
          (item) => item.token === part.token,
        );
        row.body = choice.name;
        row.file = {
          size: choice.size,
          items: choice.items ?? null,
          attempts: 0,
        };
        row.expires = expires;
      } else if (part.kind === "text") {
        row.body += part.text;
        if (reply) {
          row.reply = reply;
          reply = null;
        }
      } else {
        row.images++;
        row.body += "[图片]";
        row.expires = expires;
      }
    }
    if (added.some((item) => item.file || item.images))
      for (const row of added) row.expires = expires;
    window.outbox = [...previous, ...added];
    window.queueChanged(key);
  }
  Object.defineProperty(navigator.clipboard, "writeText", {
    value: async (t) => {
      window.copied = t;
    },
  });
  // Mirrors src-tauri/src/security.rs: the PIN stays in the bridge, a lock
  // needs auto-lock minutes, and each wrong PIN blocks retries for 2 s.
  let locked = false;
  let storedPin = null;
  let retryAt = 0;
  let lastActive = Date.now();
  const expired = () => {
    if (security.minutes && Date.now() - lastActive >= security.minutes * 60000)
      locked = true;
    return locked;
  };
  const verify = (pin) => {
    if (storedPin === null) return;
    if (retryAt > Date.now()) throw rejection("busy", "请稍后重试");
    if (pin !== storedPin) {
      retryAt = Date.now() + 2000;
      throw rejection("invalid", "PIN 不正确，请稍后重试");
    }
    retryAt = 0;
  };
  const desktopSettings = {
    trayAvailable: true,
    notifications: true,
    closeToTray: true,
    autostart: false,
    acceptShake: true,
    checkUpdates: true,
  };
  // As src-tauri/src/shake.rs: one 振屏 per thread every 30 s.
  const shakes = new Map();
  // As the journal: a received 振屏 is kept before it is announced.
  const storedShakes = (window.storedShakes = {});
  const keepShake = (key, mine) =>
    (storedShakes[key] ??= []).push({ at: Date.now(), mine });
  window.receiveShake = (key = "192.0.2.13:2425") => {
    keepShake(key, false);
    announce({ type: "shake", key });
  };
  // As the journal: a 内网通 密聊 message is announced, never stored.
  window.receiveSecret = (text, key = "192.0.2.13:2425") =>
    announce({ type: "secret", key, text, at: Date.now() });
  // Files chosen with pick_pending wait here until enqueue_files takes them.
  const pendingChoices = new Map();
  window.ageMessage = (key, id, days) => {
    const item = messages[key].find((m) => m.id === id);
    item.at = Date.now() - days * 86400000;
  };
  const mcp = (window.mcp = {
    enabled: false,
    available: true,
    path: "D:/uTalk/utalk-mcp.exe",
    clients: [],
    logs: [],
  });
  // Model the desktop events after a client sent a message or saved a local task.
  window.mcpMessage = (id, text, outgoing = true) => {
    const message = msg(id, text, outgoing);
    messages.a.push(message);
    announce({ type: "message", key: "a", message });
  };
  window.mcpAction = (id, action, due = null) => {
    marks.set("action:" + id, {
      id,
      key: "a",
      excerpt: messages.a.find((message) => message.id === id).text,
      pinned: false,
      notified: false,
      due,
      action,
    });
    handlers["utalk-reminder"]?.();
  };
  let serial = 0;
  function mcpConfig() {
    return JSON.stringify({
      mcpServers: {
        [window.testServerName || "utalk-12345678"]: {
          command: mcp.path,
          args: ["--endpoint", "a".repeat(32)],
          env: { UTALK_MCP_TOKEN: String(++serial).padStart(64, "0") },
        },
      },
    });
  }
  const security = {
    minutes: 0,
    days: 0,
    previews: false,
    fingerprint:
      "a2010273140c4834a000c0cc03e0b1193de304e101e12c146c4b2ff1d4de13b0",
    policy: { trusted: [], blocked: [] },
  };
  window.replaceDevice = () =>
    announce({
      type: "online",
      key: "a",
      peer: { ...peers.a, changed: true, fingerprint: "ef".repeat(32) },
    });
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener(event, id) {
      if (event === "utalk-outbox") queueListeners.delete(id);
      if (handlers[event]?.id === id) delete handlers[event];
    },
  };
  window.__TAURI_INTERNALS__ = {
    transformCallback: (callback) => callback,
    invoke: async (cmd, args = {}) => {
      calls.push({ cmd, args });
      // Mirrors security::guard: while locked only these two commands run.
      if (cmd !== "lock_status" && cmd !== "unlock" && expired())
        throw rejection("locked", "应用已锁定");
      const { key, change, id, text, filter } = args;
      switch (cmd) {
        // Synthetic faces only: colored squares, never 内网通 artwork.
        case "classic_faces":
          return { faces: structuredClone(window.classicFaces ?? []) };
        case "import_classic_faces":
          if (!window.nextFaces) return null;
          window.classicFaces = window.nextFaces;
          return { faces: structuredClone(window.classicFaces) };
        case "remove_classic_faces":
          window.classicFaces = [];
          return;
        case "classic_face_image": {
          const n = (window.classicFaces ?? []).findIndex(
            (f) => f.image === args.digest || f.thumb === args.digest,
          );
          if (n < 0) throw rejection("notFound", "没有这个表情");
          const canvas = document.createElement("canvas");
          canvas.width = canvas.height = 24;
          const ctx = canvas.getContext("2d");
          ctx.fillStyle = ["#d9a400", "#136c62", "#a33a3a"][n % 3];
          ctx.fillRect(0, 0, 24, 24);
          return canvas.toDataURL("image/png");
        }
        case "mcp_pick_root":
          return window.nextRoot ?? null;
        case "mcp_sends":
          return structuredClone(window.mcpSends ?? []);
        case "mcp_retry_send":
          return;
        case "mcp_status":
          return structuredClone(mcp);
        case "mcp_toggle":
          mcp.enabled = args.enabled;
          return;
        case "mcp_grant": {
          const {
            canDraft,
            canGroup,
            canMembers,
            canAttach,
            allConversations,
            anyFile,
            roots,
            expiresAt,
            actionKeyword,
            ...grant
          } = args;
          grant.expires_at = expiresAt;
          grant.action_keyword = actionKeyword;
          grant.can_draft = canDraft;
          grant.can_group = canGroup;
          grant.can_members = canMembers;
          grant.can_attach = canAttach;
          grant.all_conversations = allConversations;
          grant.any_file = anyFile;
          grant.roots = roots.map((path, i) => ({ id: "dir-" + i, path }));
          if (id) {
            Object.assign(
              mcp.clients.find((c) => c.id === id),
              grant,
            );
            return { config: null };
          }
          mcp.clients.push({
            ...grant,
            id: "client-1",
            connected: false,
            last_used: null,
          });
          return { config: mcpConfig() };
        }
        case "mcp_reset":
          return { config: mcpConfig() };
        case "mcp_revoke":
          mcp.clients = mcp.clients.filter((c) => c.id !== id);
          return;
        case "mcp_locate":
          if (args.reference !== "utalk:" + "a".repeat(32) + ":4")
            throw rejection("internal", "引用已过期或无权访问");
          return { key: "a", id: 4 };
        case "list_phrases":
          return structuredClone(phrases);
        case "save_phrase":
          if (id) phrases = phrases.filter((p) => p.id !== id);
          phrases.push({ ...args, id: id || phrases.length + 1 });
          return;
        case "remove_phrase":
          phrases = phrases.filter((p) => p.id !== id);
          return;
        case "message_marks":
          return structuredClone(
            [...marks.values()].filter((r) =>
              messages[r.key]?.some((m) => m.id === r.id),
            ),
          );
        case "mark_message": {
          if (change.kind === "finish_action") {
            marks.delete("action:" + id);
            return;
          }
          const row = marks.get(id) || {
            key,
            id,
            due: null,
            pinned: false,
            notified: false,
            excerpt: messages[key].find((m) => m.id === id).text,
          };
          if (change.kind === "pin") {
            if (change.pinned)
              for (const item of marks.values())
                if (item.key === key) item.pinned = false;
            row.pinned = change.pinned;
          } else {
            row.due = change.due;
            row.notified = false;
          }
          marks.set(id, row);
          return;
        }
        case "lock_status":
          if (args.lock && security.minutes > 0) locked = true;
          if (args.active && !expired()) lastActive = Date.now();
          return expired();
        case "unlock":
          verify(args.pin);
          lastActive = Date.now();
          locked = false;
          return;
        case "security_info":
          return structuredClone(security);
        case "desktop_settings":
          return { ...desktopSettings };
        case "set_desktop_setting":
          if (
            ![
              "notifications",
              "closeToTray",
              "autostart",
              "acceptShake",
            ].includes(args.setting)
          )
            throw rejection("internal", "保存桌面设置失败。无效设置");
          if (window.failDesktopSetting)
            throw rejection(
              "internal",
              "保存桌面设置失败。" + window.failDesktopSetting,
            );
          desktopSettings[args.setting] = args.enabled;
          return { ...desktopSettings };
        // window.updateVersion: the newer release a check finds.
        // window.portable: a Windows ZIP copy, which only opens the download page.
        case "check_update":
          if (window.updateOffline)
            throw rejection("internal", "检查更新失败。离线");
          return {
            current: "1.9.2",
            version: window.updateVersion ?? null,
            manual: !!window.portable,
          };
        case "install_update":
          if (window.portable) {
            window.releasesOpened = true;
            return;
          }
          if (!window.updateVersion) throw rejection("invalid", "请先检查更新");
          for (const percent of [0, 40, 99])
            handlers["utalk-update-progress"]?.({ percent });
          window.updateInstalled = true;
          return new Promise(() => {});
        case "set_privacy": {
          const { minutes, days, previews, current, pin } = args;
          if (
            ![0, 1, 5, 15, 30].includes(minutes) ||
            ![0, 7, 30, 90, 365].includes(days)
          )
            throw rejection("invalid", "无效的隐私选项");
          if (minutes !== security.minutes || pin) {
            verify(current);
            if (minutes === 0) storedPin = null;
            else if (storedPin === null || pin) storedPin = pin;
          }
          security.minutes = minutes;
          security.days = days;
          security.previews = previews && minutes === 0;
          return structuredClone(security);
        }
        case "expire_history": {
          if (networkStatus.bound)
            throw rejection("busy", "请先断开连接再清理历史记录");
          if (!security.days) return 0;
          const cutoff = Date.now() - security.days * 86400000;
          let removed = 0;
          for (const key of Object.keys(messages)) {
            const kept = messages[key].filter((m) => m.at >= cutoff);
            removed += messages[key].length - kept.length;
            messages[key] = kept;
          }
          return removed;
        }
        case "history_archive":
          return null;
        case "device_action":
          if (args.action === "trust") {
            if (!args.peer.fingerprint.endsWith(args.confirm))
              throw rejection("invalid", "末 8 位不匹配");
            security.policy.trusted.push(args.peer);
          }
          if (args.action === "block") security.policy.blocked.push(args.peer);
          if (args.action === "unblock") security.policy.blocked = [];
          if (args.action === "forget") security.policy.trusted = [];
          return structuredClone(security);
        case "plugin:event|listen":
          if (args.event === "utalk-outbox") {
            queueListeners.set(++currentListener, args.handler);
            return currentListener;
          }
          handlers[args.event] = Object.assign(
            (payload) => args.handler({ payload }),
            { id: ++currentListener },
          );
          return currentListener;
        case "plugin:event|unlisten":
          return;
        case "disconnect":
          networkStatus = idle;
          return;
        case "device_nickname":
          return localStorage.getItem("test-device") || "DESKTOP-UT01";
        case "download_directory":
          return "测试接收目录";
        case "configure_network":
          prefs = args.prefs;
          return {
            status: networkStatus,
            prefs,
            interfaces: [
              { id: "test", name: "以太网", ip: "192.0.2.10", prefix: 24 },
              { id: "vpn", name: "VPN", ip: "192.0.2.50", prefix: 26 },
            ],
            startup: false,
          };
        // A scan reports progress, then waits for window.finishScan() or a
        // stop; window.scanFound is what answered.
        case "scan_networks":
          window.scanRange = args.range;
          handlers["utalk-scan-progress"]?.({ done: 0, total: 508 });
          handlers["utalk-scan-progress"]?.({ done: 240, total: 508 });
          return new Promise((resolve) => {
            window.finishScan = () => resolve(window.scanFound ?? []);
          });
        case "stop_scan":
          window.finishScan?.();
          return;
        case "trace_native":
          window.tracing = args.enabled;
          return;
        case "network_diagnostics":
          return {
            state: "lan",
            recovery: {
              wakes: 1,
              adapterChanges: 1,
              interruptions: 1,
              restored: 2,
            },
            native: {
              nativeOnly: prefs.nativeOnly,
              enabled: true,
              secureOnly: false,
              hasTargets: true,
              discovery: true,
              sessions: !window.portBusy,
              files: !window.portBusy,
              retrySeconds: window.portBusy ? 8 : null,
              devices: 1,
              profiles: window.portBusy ? 0 : 1,
              chat: window.portBusy ? 0 : 1,
              filePeers: window.portBusy ? 0 : 1,
              groupPeers: 1,
              folderPeers: 0,
              tracing: !!window.tracing,
              commands: window.tracing
                ? [{ code: 9876, outgoing: false, known: false, count: 2 }]
                : [],
              events: window.portBusy
                ? [{ signal: "sessionUnavailable", agoSeconds: 1, count: 2 }]
                : [
                    { signal: "reconnected", agoSeconds: 10, count: 1 },
                    { signal: "sessionLost", agoSeconds: 31, count: 1 },
                  ],
            },
          };
        case "export_diagnostics":
          return !window.cancelSave;
        case "room_text_tasks":
          return (window.roomTasks ?? []).filter(
            (t) =>
              (!args?.key || t.key === args.key) &&
              (!args?.id || t.id === args.id),
          );
        case "retry_room_text":
        case "cancel_room_text": {
          const before = window.roomTasks.length;
          window.roomTasks = window.roomTasks.filter(
            (t) =>
              t.key !== args.key ||
              t.id !== args.id ||
              !args.members.includes(t.member),
          );
          handlers["utalk-outbox"]?.(args.key);
          return before - window.roomTasks.length;
        }
        case "queued_thread_keys":
          return [
            ...new Set(
              [...(window.outbox ?? []), ...(window.roomTasks ?? [])].map(
                (r) => r.key,
              ),
            ),
          ];
        case "queued_files":
          return (window.outbox ?? []).filter(
            (r) => r.file && r.state !== "sending",
          );
        case "queued_texts":
          return (window.outbox ?? []).filter((i) => i.key === args.key);
        case "enqueue_composition":
          return queueComposition(args.draft);
        case "pick_pending": {
          const chosen = window.nextPending ?? [
            args.folder
              ? { name: "资料", size: 4096, items: 3 }
              : { name: "方案.pdf", size: 2048, items: null },
          ];
          return chosen.map((file) => {
            const token = "pending-" + (pendingChoices.size + 1);
            const preview = { token, ...file };
            pendingChoices.set(token, preview);
            return preview;
          });
        }
        case "enqueue_files": {
          const files = args.tokens.map((token) => pendingChoices.get(token));
          if (files.some((file) => !file))
            throw rejection("conflict", "所选文件已失效，请重新选择");
          window.outbox ??= [];
          let next = Math.max(0, ...window.outbox.map((i) => i.id));
          for (const file of files)
            window.outbox.push({
              id: ++next,
              key: args.key,
              body: file.name,
              state: args.schedule.manual ? "manual" : "waiting",
              reply: null,
              file: { size: file.size, items: file.items ?? null, attempts: 0 },
              expires: args.schedule.ttl
                ? Math.floor(Date.now() / 1000) + args.schedule.ttl
                : null,
            });
          for (const token of args.tokens) pendingChoices.delete(token);
          window.queueChanged(args.key);
          return;
        }
        case "enqueue_text":
          if (window.failQueue) throw rejection("invalid", window.failQueue);
          if (window.pauseQueue)
            await new Promise((done) => (window.releaseQueue = done));
          window.outbox ??= [];
          const next = {
            key: args.key,
            reply:
              args.schedule.id != null
                ? window.outbox.find((item) => item.id === args.schedule.id)
                    ?.reply
                : undefined,
            id:
              args.schedule.id ??
              Math.max(0, ...window.outbox.map((i) => i.id)) + 1,
            state: args.schedule.manual ? "manual" : "waiting",
            body: args.text,
            expires:
              args.schedule.ttl === null
                ? window.outbox.find((i) => i.id === args.schedule.id)?.expires
                : args.schedule.ttl
                  ? Math.floor(Date.now() / 1000) + args.schedule.ttl
                  : null,
          };
          window.outbox = [
            ...window.outbox.filter((i) => i.id !== next.id),
            next,
          ];
          window.queueChanged(args.key);
          return;
        case "submit_queued":
          window.outbox = window.outbox.filter((i) => i.id !== args.id);
          window.queueChanged(args.key);
          return;
        case "cancel_pending_texts":
          window.outbox = window.outbox.filter((i) => !args.ids.includes(i.id));
          window.queueChanged(args.key);
          return;
        case "cancel_queued":
          window.outbox = window.outbox.filter((i) => i.id !== args.id);
          window.queueChanged(args.key);
          return;
        case "own_card":
          if (args?.card && window.cardSaveError) throw window.cardSaveError;
          if (args?.card) window.ownCard = args.card;
          return window.ownCard ?? { signature: "", avatar: null, status: 0 };
        case "network_info":
          return {
            status: networkStatus,
            prefs,
            interfaces: [
              { id: "test", name: "以太网", ip: "192.0.2.10", prefix: 24 },
              { id: "vpn", name: "VPN", ip: "192.0.2.50", prefix: 26 },
            ],
            startup: localStorage.getItem("test-autostart") === "yes",
          };
        case "muted_threads":
          return [...muted];
        case "room_list":
          return [];
        case "save_profile":
          return args.profile;
        case "preview_selection":
          return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        case "native_avatar":
          if (window.avatarError) throw "头像不可用";
          return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        case "adjacent_images":
          return window.neighbors?.[args.uid] ?? [null, null];
        case "preview":
          if (args.uid === "direct-image" || /^image\d*$/.test(args.uid)) {
            const canvas = document.createElement("canvas");
            canvas.width = 480;
            canvas.height = 264;
            const ctx = canvas.getContext("2d");
            const n = Number(args.uid.replace(/\D/g, "")) || 36;
            const base = ["#136c62", "#284a64", "#77523a"][n % 3];
            ctx.fillStyle = base;
            ctx.fillRect(0, 0, 480, 264);
            ctx.fillStyle = "#ffffff25";
            ctx.beginPath();
            ctx.arc(415, 18, 140, 0, Math.PI * 2);
            ctx.fill();
            ctx.fillStyle = "#fff";
            ctx.font = "bold 26px sans-serif";
            ctx.fillText("设计评审   /   0" + (n - 35), 32, 70);
            for (let i = 0; i < 8; i++) {
              const h = 28 + ((i * 33 + n * 15) % 83);
              ctx.fillStyle = i === 7 ? "#f5d079" : "#ffffff8c";
              ctx.fillRect(32 + 54 * i, 231 - h, 38, h);
            }
            return canvas.toDataURL();
          }
          if (args.uid === "zoom-test") {
            const canvas = document.createElement("canvas");
            canvas.width = 1440;
            canvas.height = 900;
            const ctx = canvas.getContext("2d");
            ctx.fillStyle = "#0b766e";
            ctx.fillRect(0, 0, canvas.width, canvas.height);
            ctx.fillStyle = "white";
            ctx.font = "bold 54px sans-serif";
            ctx.fillText("项目排期 · 第三周", 220, 200);
            return canvas.toDataURL();
          }
          return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
        case "edit_room": {
          const edit = args.edit;
          const key = "room:" + edit.id;
          if (edit.action === "save") {
            const classic = edit.id.startsWith("nwt:");
            seat = {
              ...(classic ? { native: { synced: true, confirmed: true } } : {}),
              state: "active",
              me: me.id,
              room: {
                id: edit.id,
                version: edit.version + 1,
                name: edit.name,
                announcement: edit.announcement,
                owner: me.id,
                members: [
                  me,
                  ...edit.members.map((id) =>
                    !classic || (id === lin.id && edit.members.length > 1)
                      ? lin
                      : { id, nick: "李川", joined: true },
                  ),
                ],
              },
            };
            messages[key] ??= [
              {
                ...msg(
                  10,
                  classic
                    ? "周四请带上测试结果。"
                    : "@uTalk 下午把终稿发到群里吧。",
                ),
                details: classic
                  ? details("one", seat.room.members[1])
                  : { ...details("one", lin), mentions: [me.id] },
              },
            ];
          } else if (edit.action === "leave") {
            seat = { ...seat, state: "left" };
          } else
            seat = {
              ...seat,
              state: "active",
              ...(seat.native
                ? {
                    native: {
                      confirmed: seat.state === "active",
                      synced: seat.state === "active",
                    },
                  }
                : {}),
              room: { ...seat.room, members: [seat.room.members[0], me] },
            };
          announce({ type: "room", seat });
          return;
        }
        case "post_room": {
          const key = "room:" + args.room.id;
          if (window.testOfflineText)
            window.roomTasks = [
              {
                id: 11,
                key,
                nick: lin.nick,
                member: lin.id,
                room: seat.room.name,
                text,
                at: Date.now(),
                auto_until: args.automatic ? Date.now() + 86400000 : 0,
                status: "offline",
              },
            ];
          const message = {
            ...msg(11, text, true),
            ...(seat.native ? { status: "sent" } : {}),
            at: Date.now(),
            details: {
              ...details("two", me, [
                {
                  member: seat.native ? seat.room.members[1] : lin,
                  status: window.testOfflineText
                    ? "offline"
                    : seat.native
                      ? "sent"
                      : "delivered",
                },
              ]),
              reply: args.reply
                ? {
                    name: lin.nick,
                    author: lin.id,
                    id: "one",
                    excerpt: messages[key][0].text,
                  }
                : null,
              mentions: args.mentions,
            },
            quote: args.reply
              ? { target: 10, excerpt: messages[key][0].text, mine: false }
              : null,
          };
          messages[key].push(message);
          announce({ type: "message", key, message });
          return;
        }
        case "recall_message": {
          const m = messages[key].find((m) => m.id === args.id);
          if (m.document_id) {
            for (const sibling of messages[key].filter(
              (v) => v.document_id === m.document_id,
            )) {
              announce({
                type: "revised",
                key,
                message: {
                  ...sibling,
                  transfer: null,
                  text: "消息已撤回",
                  recalled: true,
                },
              });
            }
            return;
          }
          announce({
            type: "revised",
            key,
            message: {
              ...m,
              transfer: null,
              text: "消息已撤回",
              recalled: true,
              quote: null,
            },
          });
          return;
        }
        case "send_composition":
          if (window.pauseComposition) {
            await new Promise((done) => (window.releaseComposition = done));
            throw rejection("internal", "模拟提交中断");
          }
          return window.report ?? { submitted: args.draft.parts.length };
        case "transfer_limits":
          if (args?.limits) window.limits = args.limits;
          return (
            window.limits ?? {
              parallel: 3,
              uploadKib: 0,
              downloadKib: 0,
              activeSend: true,
            }
          );
        case "file_page":
          return window.tasks ?? [];
        case "retry_file":
        case "retry_group_batch":
          return 1;
        case "receive_again": {
          // The engine reuses the UID: the original card turns to receiving.
          const message = mockedCards.get(args.uid);
          const item = message?.transfer;
          if (!item?.native_image || item.outgoing || item.group_share)
            throw rejection("invalid", "该图片无法重新接收");
          announce({
            type: "revised",
            key: "a",
            message: {
              ...message,
              transfer: { ...item, stage: "transferring", detail: null },
            },
          });
          return;
        }
        case "push_file": {
          // 主动发送: the engine marks the waiting card as pushed.
          const item = mockedCards.get(args.uid)?.transfer;
          if (!item?.outgoing || item.stage !== "waiting")
            throw rejection("invalid", "此传输已处理或失效");
          announce({
            type: "transfer",
            key: "a",
            item: { ...item, pushed: true },
          });
          return;
        }
        case "cancel_group_job":
        case "retry_group_file":
        case "tune_transfer":
        case "pause_file":
        case "cancel_file":
        case "accept_file":
          return;
        case "image_policy":
          if (args.mib !== undefined) window.imageRule = args.mib;
          return window.imageRule ?? 8;
        case "merge_native": {
          const { old, current, uid } = args.request;
          return relocate(old, current, uid);
        }
        case "screen_clip":
          return;
        case "paste_files":
          return window.clipboardFiles ? "paste-token" : null;
        case "choose_files":
          if (args?.folder || args?.dropToken === "drop-folder")
            return [picks.folder];
          return [window.pickImage ? picks.image : picks.picked];
        case "send_batch":
          return Promise.all(
            args.peers.map(async (p, i) => {
              const route = args.options.routes[i];
              if (route?.wait) {
                const parts = [
                  ...(text.trim() ? [{ kind: "text", text }] : []),
                  ...args.tokens.map((token) => ({
                    kind: "file",
                    token,
                    picture: args.options.pictures.includes(token),
                  })),
                ];
                await queueComposition({ key: route.key, peer: p, parts });
                return { submitted: [], failures: [], queued: parts.length };
              }
              const key = Object.keys(peers).find(
                (k) => peers[k].addr === p.addr,
              );
              const id = 50 + window.batchEvents.length * 2;
              const batch_item = "text-" + id;
              const m = { ...msg(id, text, true), status: "pending" };
              const f = {
                ...doc,
                uid: "batch" + id,
                outgoing: true,
                stage: "waiting",
              };
              const submitted = [];
              const failures = [];
              if (text.trim()) {
                submitted.push(batch_item);
                announce({ type: "message", key, message: m });
              }
              if (window.batchFileError) failures.push(window.batchFileError);
              else if (args.tokens.length) {
                submitted.push(f.uid);
                announce({
                  type: "message",
                  key,
                  message: {
                    ...msg(id + 1, "[文件] 排期.xlsx", true),
                    transfer: f,
                  },
                });
              }
              const events = {
                receipt: (delivered = true) =>
                  announce({ type: "receipt", key, id, batch_item, delivered }),
                file: (stage) =>
                  announce({ type: "transfer", key, item: { ...f, stage } }),
              };
              window.batchEvents.push(events);
              if (!window.holdBatch) {
                if (submitted.includes(batch_item)) events.receipt();
                if (submitted.includes(f.uid))
                  events.file(i ? "completed" : "rejected");
              }
              return { submitted, failures, queued: 0 };
            }),
          );
        case "nwt_contacts":
          return structuredClone(directory);
        case "clear_nwt":
          localStorage.removeItem("test-roster");
          return directory.splice(0).length;
        case "contact_profiles":
        case "recent_transfers":
          return [];
        case "threads":
          if (localStorage.getItem("test-empty-threads")) return [];
          if (localStorage.getItem("test-many-threads"))
            return Array.from({ length: 1800 }, (_, i) => ({
              key: "v-" + i,
              peer: {
                ...peers.b,
                nick: "项目" + String(i).padStart(4, "0"),
                host: "Unit-" + i,
                addr:
                  "192.0." +
                  Math.floor(i / 250) +
                  "." +
                  ((i % 250) + 1) +
                  ":2425",
              },
              last: msg(1000 + i, "进度 " + i),
              unread: 0,
            }));
          return Object.entries(peers)
            .filter(([k]) => messages[k].length)
            .map(([key, peer]) => ({
              key,
              peer,
              last: messages[key].at(-1),
              unread: 0,
              hidden: hidden.has(key),
            }));
        case "refresh":
        case "connect": {
          const nativeOnly = prefs.nativeOnly && !args.local;
          const nwt = !!prefs.nwt && !args.local;
          networkStatus = {
            bound: nativeOnly ? "127.0.0.1:9011" : "127.0.0.1:2425",
            nwt,
            profiles: nwt,
            tcp: !nativeOnly,
            waiting: "",
          };
          if (cmd === "connect" && !nativeOnly)
            for (const [k, peer] of Object.entries(peers))
              handlers["utalk-event"]({ type: "online", peer, key: k });
          return networkStatus;
        }
        case "mark_unread":
          return messages[key].findLast((item) => !item.status).id;
        case "mark_read":
          return (
            messages[key]?.filter((m) => m.id <= args.through && !m.status)
              .length ?? 0
          );
        case "history":
          if (key === "a" && window.largeHistory) {
            const start = args.before ? 1 : 151;
            return {
              messages: Array.from({ length: 150 }, (_, i) =>
                msg(start + i, "历史消息 " + (start + i), i % 3 === 1),
              ),
              more: !args.before,
            };
          }
          return {
            messages: (messages[key] ?? []).filter((m) =>
              m.text.includes(args.query),
            ),
            more: false,
          };
        case "history_day": {
          const items = messages[key] ?? [];
          const hits = items.filter(
            (m) => m.at >= args.start && m.at < args.end,
          );
          return {
            first: hits[0]?.id ?? null,
            count: hits.length,
            previous: items.filter((m) => m.at < args.start).at(-1)?.at ?? null,
            next: items.find((m) => m.at >= args.end)?.at ?? null,
          };
        }
        case "relocations":
          return window.relocations?.[args.key] ?? [];
        case "shakes":
          return storedShakes[args.key] ?? [];
        case "history_after":
          return {
            messages: messages[key].filter((m) => m.id > args.after),
            more: false,
          };
        case "around_message":
          return {
            messages: window.shortContext
              ? messages[key].slice(0, 2)
              : messages[key],
            more: false,
          };
        case "can_encode":
          return !/\p{Extended_Pictographic}/u.test(text);
        case "reply_message": {
          const target = messages[key].find((m) => m.id === id);
          const message = {
            ...msg(7, text, true),
            quote: { target: id, excerpt: target.text, mine: !!target.status },
          };
          messages[key].push(message);
          handlers["utalk-event"]({ type: "message", key, message });
          return;
        }
        case "manage_messages":
          if (change.action === "star")
            messages[key].forEach((m) => {
              if (change.ids.includes(m.id)) m.starred = change.value;
            });
          if (change.action === "mute")
            change.value ? muted.add(key) : muted.delete(key);
          if (change.action === "hide") hidden.add(key);
          if (change.action === "clear") messages[key] = [];
          if (change.action === "delete")
            messages[key] = messages[key].filter(
              (m) => !change.ids.includes(m.id),
            );
          return;
        case "search_messages":
          return {
            hits: Object.entries(messages).flatMap(([key, rows]) =>
              rows
                .filter(
                  (m) =>
                    (!filter.starred || m.starred) &&
                    (filter.files == null || !!m.transfer === filter.files) &&
                    m.text.includes(filter.query),
                )
                .map((message) => ({ key, message })),
            ),
            next: null,
          };
        case "export_chat":
          return { count: 4, path: "D:/临时/聊天记录.html" };
        case "send_shake": {
          if (Date.now() - (shakes.get(key) ?? -Infinity) < 30000)
            throw rejection("busy", "振屏太频繁，稍后再试");
          shakes.set(key, Date.now());
          keepShake(key, true);
          return;
        }
        // Like the desktop: the window's peer never carries hide_record.
        case "send_secret":
          if (window.secretUnsupported)
            throw rejection("invalid", "对方不支持密聊");
          return !window.secretLost;
        case "shake_window":
          return !!window.windowMoves;
        case "native_typing":
          return;
        case "send_message": {
          if (args.peer.native_chat) {
            const key = args.peer.addr;
            const message = { ...msg(91, text, true), status: "pending" };
            (messages[key] ??= []).push(message);
            announce({ type: "message", key, message });
            announce({ type: "receipt", key, id: 91, delivered: true });
          }
          return;
        }
        case "forward_direct": {
          const { source, items, peer, target } = args.plan;
          if (target.wait) {
            const parts = items.map((i) => {
              if (i.text != null) return { kind: "text", text: i.text };
              const original = messages[source].find((m) => m.id === i.ids[0]);
              if (!original?.transfer)
                throw rejection("notFound", "原文件不可用");
              return {
                kind: "file",
                token: "picked",
                picture: original.transfer.file.image,
              };
            });
            await queueComposition({ key: target.key, peer, parts });
          }
          return { queued: target.wait, errors: items.map(() => null) };
        }
        case "forward_file":
          if (window.failForward && args.room) {
            window.failForward = false;
            throw rejection("offline", "接收方暂不可用");
          }
          return;
        case "reveal":
          return;
        case "save_copy": {
          const item = Object.values(messages)
            .flat()
            .find((m) => m.transfer?.uid === args.uid)?.transfer;
          if (!item && !window.nextSaveCopy)
            throw rejection("notFound", "文件不可用");
          if (window.cancelSaveCopy) return null;
          return window.nextSaveCopy ?? "D:/Downloads/" + item.file.name;
        }
        default:
          throw Error("Unexpected command " + cmd);
      }
    },
  };
}
