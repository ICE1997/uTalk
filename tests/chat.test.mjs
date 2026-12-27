// Exercise real React components with an in-memory desktop bridge. No UDP,
// native clipboard, user database or real file picker is involved.
import test, { before, after } from "node:test";
import assert from "node:assert/strict";
import { chromium } from "playwright";
import { createServer } from "vite";
import { join } from "node:path";

let server, browser;
before(async () => {
  server = await createServer({
    server: { port: 0, host: "127.0.0.1", strictPort: false },
    logLevel: "error",
  });
  await server.listen();
  browser = await chromium.launch({
    channel:
      process.env.UTALK_BROWSER ||
      (process.platform === "win32" ? "msedge" : undefined),
  });
});
after(async () => {
  await browser?.close();
  await server?.close();
});

function desktop() {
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
  window.queueChanged = (key = "a") => handlers["utalk-outbox"](key);
  window.peerOffline = (key = "a") => announce({ type: "offline", key });
  window.echoOnline = () =>
    announce({
      type: "online",
      key: "local:echo",
      peer: { ...peers.a, nick: "回声助手", addr: "127.0.0.1:31000" },
    });
  window.mockProgress = (item) =>
    announce({ type: "transfer", key: "a", item });
  window.mockTransfer = ({ id, item }) =>
    announce({
      type: "message",
      key: "a",
      message: {
        ...msg(id, "[文件] " + item.file.name, item.outgoing),
        transfer: item,
      },
    });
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
  window.newAddress = (old) => {
    const addr = old ? "192.0.2.13:2425" : "192.0.2.22:2425";
    const key = "nwt:" + addr + ":" + "a".repeat(32);
    const peer = {
      ...peers.b,
      addr,
      nwt_uid: "a".repeat(32),
      nick: "赵凡",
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
    autoConnect: false,
    nwt: true,
    nativeOnly: false,
    department: "",
  };
  const calls = (window.calls = []);
  Object.defineProperty(navigator.clipboard, "writeText", {
    value: async (t) => {
      window.copied = t;
    },
  });
  let locked = false;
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
      const { key, change, id, text, filter } = args;
      switch (cmd) {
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
            throw Error("引用已过期或无权访问");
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
          if (args.lock) locked = true;
          return locked;
        case "unlock":
          if (args.pin !== "123456") throw Error("PIN 不正确");
          locked = false;
          return;
        case "security_info":
          return structuredClone(security);
        case "desktop_settings":
          return {
            trayAvailable: true,
            notifications: true,
            closeToTray: true,
            autostart: false,
            moved: false,
          };
        case "set_privacy":
          security.minutes = args.minutes;
          security.days = args.days;
          security.previews = args.previews;
          return structuredClone(security);
        case "history_archive":
          return null;
        case "device_action":
          if (args.action === "trust") {
            if (!args.peer.fingerprint.endsWith(args.confirm))
              throw Error("末 8 位不匹配");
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
        case "pick_pending":
          return args.folder
            ? [{ name: "设计素材", items: 3, size: 24576, token: "tree-id" }]
            : [
                {
                  name: "下周排期.xlsx",
                  items: null,
                  size: 8192,
                  token: "file-id",
                },
              ];
        case "enqueue_files":
          if (window.failQueue) throw Error(window.failQueue);
          window.outbox ??= [];
          for (const token of args.tokens) {
            const folder = token === "tree-id";
            window.outbox.push({
              key: args.key,
              id: Math.max(0, ...window.outbox.map((i) => i.id)) + 1,
              body: folder ? "设计素材" : "下周排期.xlsx",
              file: {
                size: folder ? 24576 : 8192,
                items: folder ? 3 : null,
                attempts: 0,
              },
              state: args.schedule.manual ? "manual" : "waiting",
              expires: args.schedule.ttl
                ? Math.floor(Date.now() / 1000) + args.schedule.ttl
                : null,
            });
          }
          window.queueChanged(args.key);
          return;
        case "enqueue_text":
          if (window.failQueue) throw Error(window.failQueue);
          if (window.pauseQueue)
            await new Promise((done) => (window.releaseQueue = done));
          window.outbox ??= [];
          const next = {
            key: args.key,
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
          return window.report ?? { submitted: args.draft.parts.length };
        case "transfer_limits":
          if (args?.limits) window.limits = args.limits;
          return window.limits ?? { parallel: 3, uploadKib: 0, downloadKib: 0 };
        case "file_page":
          return window.tasks ?? [];
        case "retry_file":
        case "retry_group_batch":
          return 1;
        case "cancel_group_job":
        case "retry_group_file":
        case "tune_transfer":
        case "pause_file":
        case "cancel_file":
        case "accept_file":
          return;
        case "image_policy":
          if (args.mib !== undefined) window.imageRule = args.mib;
          return window.imageRule ?? 0;
        case "merge_native": {
          const { old, current, uid } = args.request;
          const source = "nwt:" + old + ":" + uid;
          const dest = "nwt:" + current + ":" + uid;
          messages[dest] = messages[source];
          delete messages[source];
          return { muted: false, unread: 0, first_unread: null };
        }
        case "choose_files":
          if (args?.folder || args?.dropToken === "drop-folder")
            return [
              {
                token: "folder-token",
                name: "设计资料",
                size: 1540096,
                items: 18,
              },
            ];
          return [{ token: "picked", name: "排期.xlsx", size: 20387 }];
        case "send_batch":
          return args.peers.map((p, i) => {
            const key = Object.keys(peers).find(
              (k) => peers[k].addr === p.addr,
            );
            const id = 50 + i * 2;
            const m = { ...msg(id, text, true), status: "pending" };
            const f = {
              ...doc,
              uid: "batch" + id,
              outgoing: true,
              stage: "waiting",
            };
            announce({ type: "message", key, message: m });
            announce({
              type: "message",
              key,
              message: {
                ...msg(id + 1, "[文件] 排期.xlsx", true),
                transfer: f,
              },
            });
            // Receipt arrives after the attachment is already the latest message.
            announce({ type: "receipt", key, id, delivered: true });
            announce({
              type: "transfer",
              key,
              item: { ...f, stage: i ? "completed" : "rejected" },
            });
            return { sent: 2, failures: [] };
          });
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
          return Object.entries(messages).flatMap(([key, rows]) =>
            rows
              .filter(
                (m) =>
                  (!filter.starred || m.starred) &&
                  (filter.files == null || !!m.transfer === filter.files) &&
                  m.text.includes(filter.query),
              )
              .map((message) => ({ key, message })),
          );
        case "export_chat":
          return { count: 4, path: "D:/临时/聊天记录.html" };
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
        case "forward_file":
          if (window.failForward && args.room) {
            window.failForward = false;
            throw Error("接收方暂不可用");
          }
          return;
        case "reveal":
          return;
        default:
          throw Error("Unexpected command " + cmd);
      }
    },
  };
}

async function screen(t, scale = 1) {
  const page = await browser.newPage({
    viewport: { width: 1080, height: 720 },
    deviceScaleFactor: scale,
    locale: "zh-CN",
  });
  const errors = [];
  page.setDefaultTimeout(4500);
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") errors.push(m.text());
  });
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  await page.addInitScript(desktop);
  await page.goto(server.resolvedUrls.local[0], { waitUntil: "networkidle" });
  assert.ok(page.url().startsWith(server.resolvedUrls.local[0]));
  assert.match(await page.title(), /uTalk/i);
  assert.equal(await page.locator("vite-error-overlay").count(), 0);
  const click = (name) =>
    page.getByRole("button", { name, exact: true }).click();
  const entry = (name) =>
    page.getByRole("menuitem", { name, exact: true }).click();
  const menu = async (id) =>
    page.locator('.line[data-id="' + id + '"]').click({ button: "right" });
  const shot = async (name) => {
    if (process.env.UTALK_SHOTS)
      await page.screenshot({
        path: join(process.env.UTALK_SHOTS, "v022-" + name + ".png"),
        animations: "disabled",
      });
  };
  const open = async () => {
    await click("开始发现");
    await page.getByText("林清", { exact: true }).first().click();
    await page.getByLabel("输入消息").waitFor();
  };
  await open();
  return {
    page,
    click,
    entry,
    menu,
    open,
    shot,
    edit: page.getByLabel("输入消息"),
  };
}

async function pasteImages(edit, count = 2) {
  await edit.evaluate(async (el, count) => {
    const canvas = document.createElement("canvas");
    canvas.width = 110;
    canvas.height = 82;
    const ctx = canvas.getContext("2d");
    const data = new DataTransfer();
    for (let i = 0; i < count; i++) {
      ctx.fillStyle = i ? "#225595" : "#08715d";
      ctx.fillRect(0, 0, 110, 82);
      ctx.fillStyle = "white";
      ctx.font = "bold 22px sans-serif";
      ctx.fillText("QG 0" + (i + 1), 20, 50);
      const blob = await new Promise((r) => canvas.toBlob(r));
      data.items.add(
        new File([blob], "QG" + i + ".png", { type: "image/png" }),
      );
    }
    el.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData: data,
        bubbles: true,
        cancelable: true,
      }),
    );
  }, count);
}

test("会话增强：姓名拼音、首字母、设备和部门联合搜索，群聊也可查找", async (t) => {
  const { page, click } = await screen(t);
  const search = page.getByLabel("搜索联系人或 IP");
  const list = page.getByLabel("联系人列表");
  await search.fill("LQ 设计 PC-A");
  await list.getByText("陈松").waitFor({ state: "hidden" });
  await list.getByText("林清").waitFor();
  await search.fill("chensong yf pc-b");
  await list.getByText("陈松").waitFor();
  assert.equal(await list.locator(".person").count(), 1);
  await search.fill("chensong 设计");
  await list.getByText("未找到联系人").waitFor();
  await page.evaluate(() => window.groupMention());
  await click("群聊");
  await page.getByLabel("搜索群聊").fill("htxz");
  await page.getByLabel("群聊列表").getByText("绘图小组").waitFor();
  await click("会话");
  await page.getByLabel("搜索会话").fill("huituxiaozu");
  const recent = page.getByLabel("最近会话");
  await recent.getByText("林清", { exact: true }).waitFor({ state: "hidden" });
  await recent.getByText("绘图小组").waitFor();
  await page.getByLabel("搜索会话").fill("lq pc-a");
  await recent.getByText("林清", { exact: true }).waitFor();
  assert.equal(await recent.locator(".person").count(), 1);
});

test("会话增强：未读和提及筛选，待处理随单聊和群聊待发送事件更新", async (t) => {
  const { page, click, shot, edit } = await screen(t);
  await page.evaluate(() => {
    const key = window.groupMention();
    window.receiveNwt("1");
    window.outbox = [{ key: "b" }];
    window.roomTasks = [{ key }];
  });
  await click("会话");
  const recent = page.getByLabel("最近会话");
  await click("只看未读");
  assert.deepEqual(await recent.locator("strong").allTextContents(), [
    "绘图小组",
    "陈松",
  ]);
  await click("只看 @ 我");
  await recent.getByText("[有人 @ 我]").waitFor();
  assert.equal(await recent.locator(".person").count(), 1);
  await click("只看待处理");
  await recent.getByText("[待发送]").nth(1).waitFor();
  await shot("chat-filter");
  const reads = () =>
    page.evaluate(
      () => window.calls.filter((c) => c.cmd === "queued_thread_keys").length,
    );
  const before = await reads();
  assert.ok(before > 0);
  assert.equal(
    await page.evaluate(() =>
      window.calls.some(
        (c) =>
          c.cmd === "all_queued" ||
          (c.cmd === "room_text_tasks" && !c.args?.key),
      ),
    ),
    false,
  );
  await page.evaluate(() => window.receiveNwt("2"));
  await recent.locator(".unread").filter({ hasText: "2" }).waitFor();
  assert.equal(await reads(), before);
  await page.evaluate(() => {
    window.outbox = [];
    window.roomTasks = [];
    window.queueChanged();
  });
  await recent.getByText("暂无待处理会话").waitFor();
  await page.evaluate(() => window.groupTransfer());
  await recent.getByText("[传输异常]").waitFor();
  await edit.fill("还需补充的草稿");
  await recent.getByText("[草稿]").waitFor();
  await page.emulateMedia({ colorScheme: "dark" });
  await page.locator("html.dark").waitFor();
  await page.setViewportSize({ width: 390, height: 680 });
  await click("会话");
  await click("全部会话");
  await recent.getByText("林清", { exact: true }).waitFor();
  assert.ok(
    await page
      .getByLabel("筛选会话")
      .evaluate((el) => el.scrollWidth <= el.clientWidth),
  );
  await shot("chat-filter-narrow");
});

test("会话增强：1800 条会话按可视区域渲染，支持键盘跳转和全量检索", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => localStorage.setItem("test-many-threads", "1"));
  await page.reload({ waitUntil: "networkidle" });
  await click("会话");
  const list = page.getByLabel("最近会话");
  const rows = list.locator(".person");
  await list.getByText("项目1799").waitFor();
  assert.ok((await rows.count()) < 50);
  await rows.first().press("End");
  await list.getByText("项目0000").waitFor();
  await shot("chat-window");
  await page.getByLabel("搜索会话").fill("xm0421");
  await list.getByText("项目0421").waitFor();
  assert.equal(await rows.count(), 1);
  await page.getByLabel("搜索会话").clear();
  await list.getByText("项目1799").waitFor();
  assert.ok((await rows.count()) < 50);
});

test("会话增强：多部门共用滚动窗口，按部门和设备检索未渲染的联系人", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    const people = Array.from({ length: 1024 }, (_, i) => ({
      key: "dept-" + i,
      last_seen: Date.now() - i * 10000,
      peer: {
        addr: "192.0." + Math.floor(i / 250) + "." + ((i % 250) + 1) + ":2425",
        client: "内网通",
        user: "",
        host: "PC-" + i,
        charset: "Gbk",
        discovery_only: true,
        nick: "成员" + i,
        group: "总部/研发" + Math.floor(i / 4),
      },
    }));
    localStorage.setItem("test-roster", JSON.stringify(people));
  });
  await page.reload({ waitUntil: "networkidle" });
  await click("联系人");
  const list = page.getByLabel("联系人列表");
  await list.getByTitle("总部 · 在线 0 人，共 1024 人").waitFor();
  assert.ok((await list.locator(".person").count()) < 50);
  await page.getByLabel("搜索联系人或 IP").fill("yf255 pc1023");
  await list.getByText("成员1023").waitFor();
  assert.equal(await list.locator(".person").count(), 1);
});

test("会话增强：连续按方向键看图，双向旋转，切换时复位，窄窗口可操作", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.imagePost();
    const pic = (uid, name) => ({
      uid,
      file: { name, size: 80, image: true },
      stage: "completed",
      outgoing: false,
      done: 80,
    });
    const first = pic("image", "样图.png");
    const second = pic("image37", "第二张.png");
    const third = pic("image38", "第三张.png");
    window.neighbors = {
      image: [null, second],
      image37: [first, third],
      image38: [second, null],
    };
  });
  await click("放大图片");
  const frame = page.locator(".picture-body");
  const next = frame.locator('button[aria-label="下一张"]:enabled');
  const heading = frame.locator(".picture-heading");
  await next.waitFor();
  await page.keyboard.press("ArrowRight");
  await heading.getByText("第二张.png").waitFor();
  await next.waitFor();
  await page.keyboard.press("ArrowRight");
  await heading.getByText("第三张.png").waitFor();
  await frame.locator('button[aria-label="旋转"]:enabled').waitFor();
  await page.keyboard.press("r");
  await heading.getByText(/90°/).waitFor();
  await page.keyboard.press("Shift+r");
  assert.doesNotMatch(await heading.innerText(), /°/);
  await page.setViewportSize({ width: 390, height: 680 });
  await click("逆时针旋转");
  await heading.getByText(/270°/).waitFor();
  await shot("chat-images");
  assert.ok(await frame.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await page.keyboard.press("ArrowLeft");
  await heading.getByText("第二张.png").waitFor();
  assert.doesNotMatch(await heading.innerText(), /°/);
  await click("上一张");
  await heading.getByText("样图.png").waitFor();
  assert.ok(await page.getByRole("button", { name: "上一张" }).isDisabled());
});

test("编辑器拖动附件改变顺序且可以撤销", async (t) => {
  const { page, edit } = await screen(t);
  await pasteImages(edit);
  const pictures = edit.getByAltText("待发送图片");
  await pictures.nth(1).waitFor();
  const first = await pictures.first().boundingBox();
  const last = await edit.locator(".compose-attachment").last().boundingBox();
  await page.mouse.move(first.x + first.width / 2, first.y + first.height / 2);
  await page.mouse.down();
  await page.mouse.move(last.x + last.width + 2, last.y + last.height / 2, {
    steps: 12,
  });
  await page.locator(".compose-drop-marker").waitFor();
  await page.mouse.up();
  const cards = () =>
    edit
      .locator(".compose-attachment")
      .evaluateAll((els) => els.map((e) => e.title.split(" · ")[0]));
  assert.deepEqual(await cards(), ["QG1.png", "QG0.png"]);
  await edit.press("Control+z");
  assert.deepEqual(await cards(), ["QG0.png", "QG1.png"]);
  assert.equal(await page.locator(".compose-drop-marker").count(), 0);
});
test("原生单聊图文按文档计一次未读，普通文件只允许取消传输", async (t) => {
  const { page, entry, menu } = await screen(t);
  await page.evaluate(() => {
    window.presence("media");
    window.directDocument(false);
  });
  const list = page.getByLabel("联系人列表");
  await list.getByText("李川").waitFor();
  assert.equal(await list.locator(".unread").innerText(), "1");
  await page.evaluate(() =>
    window.mockTransfer({
      id: 48,
      item: {
        uid: "pending-file",
        file: { name: "图例.zip", size: 99, image: false },
        outgoing: true,
        stage: "waiting",
        done: 0,
      },
    }),
  );
  await menu(48);
  assert.equal(await page.getByRole("menuitem", { name: "撤回" }).count(), 0);
  await entry("取消发送文件");
  await page.waitForFunction(() =>
    window.calls.some(
      (c) => c.cmd === "cancel_file" && c.args.uid === "pending-file",
    ),
  );
});
test("原生单聊图文同一气泡，双击复制文字，从图片撤回整条", async (t) => {
  const { page, click, menu, entry, shot } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByLabel("输入消息").waitFor();
  await page.evaluate(() => window.directDocument());
  const doc = page.locator(".direct-document");
  await doc.getByLabel("放大图片").waitFor();
  assert.deepEqual(
    await doc
      .locator(".line")
      .evaluateAll((els) => els.map((e) => e.dataset.id)),
    ["90", "91", "92"],
  );
  await doc.locator(".image-thumb img").waitFor();
  await shot("direct-document");
  await doc.getByText("边距已经调整了").dblclick();
  assert.equal(await page.evaluate(() => window.copied), "边距已经调整了");
  await menu(91);
  await entry("撤回");
  await page.getByText(/单聊消息中的文字和图片将一起撤回/).waitFor();
  await click("确认撤回");
  await page.locator(".recalled").waitFor();
  assert.equal(await doc.count(), 0);
  assert.equal(await page.locator(".recalled").count(), 1);
});
const savedNetworkPrefs = (page) =>
  page.evaluate(
    () =>
      window.calls.findLast((c) => c.cmd === "configure_network").args.prefs,
  );

test("网络设置统一入口，窄屏可返回设置，欢迎页断线后可重试", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.reload({ waitUntil: "networkidle" });
  const welcome = page.locator(".welcome");
  await welcome.getByText("连接局域网").waitFor();
  const nav = page.getByRole("navigation", { name: "主菜单" });
  assert.equal(
    await nav.getByRole("button", { name: /连接日志|网络与连接/ }).count(),
    0,
  );
  assert.doesNotMatch(await welcome.innerText(), /IPMsg|UDP|开始内网聊天/);
  await shot("welcome-clean");
  await click("开始发现");
  await welcome.getByText("局域网已连接").waitFor();
  await page.setViewportSize({ width: 390, height: 680 });
  await page.evaluate(() => window.loseNetwork());
  await welcome.getByText("网卡不可用").waitFor();
  await click("立即重试");
  await welcome.getByText("局域网已连接").waitFor();
  await click("设置");
  await click("网络与连接");
  const dialog = page.getByRole("dialog");
  const content = dialog.locator(".preferences-content");
  const broadcast = dialog.getByRole("switch", { name: "广播发现" });
  const startup = dialog.getByRole("switch", { name: "启动后自动上线" });
  await broadcast.waitFor();
  assert.ok(await broadcast.isChecked());
  assert.equal(
    await dialog.getByRole("group", { name: "网络选项" }).count(),
    0,
  );
  assert.equal(
    await dialog.getByRole("button", { name: "连接方式" }).count(),
    0,
  );
  assert.doesNotMatch(await content.innerText(), /127\.0\.0\.1:2425/);
  for (const name of ["定向地址", "高级设置", "网络诊断"])
    await dialog.getByRole("button", { name, exact: true }).waitFor();
  await startup.click();
  await dialog.getByText("已保存", { exact: true }).waitFor();
  assert.ok(await startup.isChecked());
  assert.equal((await savedNetworkPrefs(page)).autoConnect, true);
  assert(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("network-settings-small");
  await click("网络诊断");
  const log = dialog.getByText(/已发送上线通知/);
  assert.ok(!(await log.isVisible()));
  await dialog.getByText("连接日志", { exact: true }).click();
  await log.waitFor();
  assert.ok(
    await content.evaluate((el) => {
      el.scrollTo({ top: el.scrollHeight, behavior: "instant" });
      return el.scrollTop > 0;
    }),
  );
  await click("返回网络与连接");
  await broadcast.waitFor();
  assert.equal(await content.evaluate((el) => el.scrollTop), 0);
  assert.ok(await startup.isChecked());
  await click("返回设置");
  await dialog.getByLabel("显示昵称").waitFor();
});
test("定向地址批量校验、重叠网卡和跨网段提示", async (t) => {
  const { page, click, shot } = await screen(t);
  await click("设置");
  await click("网络与连接");
  await click("定向地址");
  const input = page.getByLabel("通过 IP 添加联系人");
  await input.fill("192.0.2.13,192.0.2.13");
  await click("添加");
  await page.getByText("输入中有重复地址").waitFor();
  await input.fill("192.0.2.13 192.0.2.0/24");
  await click("添加");
  await page.getByText("请输入有效的对端 IPv4 地址").waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "configure_network").length,
    ),
    0,
  );
  await input.evaluate((el) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", "192.0.2.13\n192.0.2.97，198.51.100.4");
    el.select();
    el.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData,
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  await click("添加");
  await page.getByText("多网卡匹配，最长前缀 VPN /26").waitFor();
  await page.getByText("同网段 以太网 /24").waitFor();
  await page.getByText("跨网段，请确认双向可达").waitFor();
  await shot("addresses");
});
test("编辑器图文混排、调整顺序、跨会话和部分提交后重试", async (t) => {
  const { page, click, edit, shot } = await screen(t);
  await edit.fill("请看下面两张图");
  await edit.press("End");
  await pasteImages(edit);
  await page.getByAltText("待发送图片").nth(1).waitFor();
  await edit.press("End");
  await page.keyboard.insertText("这两版你觉得哪版好？");
  await page.getByTitle("前移 QG1.png").click();
  const cards = () =>
    edit
      .locator(".compose-attachment")
      .evaluateAll((els) => els.map((e) => e.title.split(" · ")[0]));
  assert.deepEqual(await cards(), ["QG1.png", "QG0.png"]);
  await page.getByText("陈松", { exact: true }).first().click();
  assert.deepEqual(await cards(), []);
  await page.getByText("林清", { exact: true }).first().click();
  await page.getByAltText("待发送图片").nth(1).waitFor();
  assert.deepEqual(await cards(), ["QG1.png", "QG0.png"]);
  assert.doesNotMatch(
    await page.evaluate(() => JSON.stringify(localStorage)),
    /data:image|QG[01]\.png/,
  );
  await shot("rich-editor");
  await page.getByTitle("移除 QG1.png").click();
  assert.deepEqual(await cards(), ["QG0.png"]);
  await edit.press("Control+z");
  assert.deepEqual(await cards(), ["QG1.png", "QG0.png"]);
  await click("发送");
  await page.evaluate(
    () => (window.report = { submitted: 2, error: "模拟中断" }),
  );
  await shot("rich-review");
  await click("确认发送");
  await page.getByText(/剩余内容仍在草稿/).waitFor();
  assert.deepEqual(await cards(), ["QG0.png"]);
  await page.evaluate(() => delete window.report);
  await click("发送");
  await click("确认发送");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  const attempts = await page.evaluate(() =>
    window.calls
      .filter((c) => c.cmd === "send_composition")
      .map((c) => c.args.draft.parts),
  );
  assert.deepEqual(
    attempts[0].map((p) => p.kind),
    ["text", "image", "image", "text"],
  );
  assert.deepEqual(attempts[1], attempts[0].slice(2));
  assert.equal((await edit.innerText()).trim(), "");
});

test("编辑器快捷键、输入法确认和重启后的附件提示", async (t) => {
  const { page, click, edit, open } = await screen(t);
  await click("发送快捷键");
  await click("Ctrl + Enter 发送");
  await edit.fill("第一行");
  await edit.press("End");
  await edit.press("Enter");
  await page.keyboard.insertText("第二行");
  await edit.dispatchEvent("keydown", {
    key: "Enter",
    ctrlKey: true,
    isComposing: true,
  });
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "send_message").length,
    ),
    0,
  );
  await edit.press("Control+Enter");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "send_message"),
  );
  assert.equal(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "send_message").args.text,
    ),
    "第一行\n第二行",
  );
  await edit.fill("明天再发");
  await edit.press("End");
  await pasteImages(edit, 1);
  await page.getByAltText("待发送图片").waitFor();
  await page.reload({ waitUntil: "networkidle" });
  await open();
  await page.getByText(/重新添加 1 个附件/).waitFor();
  assert.equal((await edit.innerText()).trim(), "明天再发");
  assert.equal(await page.getByAltText("待发送图片").count(), 0);
});

test("编辑器长文折叠保留完整复制，连续图片可独立引用", async (t) => {
  const { page, click, shot } = await screen(t);
  const text = "一段长文".repeat(180) + "结尾";
  await page.evaluate((text) => window.receiveText(text), text);
  await click("展开全文");
  await page.getByText(/结尾/).waitFor();
  await click("收起全文");
  const line = page.locator(".line").filter({ hasText: "展开全文" });
  await line.getByLabel("快捷复制").click();
  assert.equal(await page.evaluate(() => window.copied), text);
  await page.evaluate(() => {
    window.imagePost();
    for (let i = 37; i <= 44; i++) window.imagePost(i);
  });
  const gallery = page.locator(".photo-series");
  await gallery.getByLabel("放大图片").nth(1).waitFor();
  assert.equal(await gallery.getByLabel("放大图片").count(), 9);
  assert.equal(
    await gallery.evaluate(
      (el) => getComputedStyle(el).gridTemplateColumns.split(" ").length,
    ),
    3,
  );
  await page.mouse.move(100, 45);
  await shot("nine-images");
  await gallery.locator(".line").last().hover();
  await gallery.getByLabel("引用消息").last().click();
  await page.getByAltText("引用图片").waitFor();
  await shot("photo-series");
});

test("编辑器调整高度时跟随最新消息，上翻历史保留阅读位置", async (t) => {
  const { page, click, edit } = await screen(t);
  await page.evaluate(() => (window.largeHistory = true));
  await page.getByText("陈松", { exact: true }).first().click();
  await page.getByText("林清", { exact: true }).first().click();
  const log = page.getByRole("log");
  const gap = () =>
    log.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
  const frame = () =>
    page.evaluate(
      () =>
        new Promise((r) =>
          requestAnimationFrame(() => requestAnimationFrame(() => r())),
        ),
    );
  await log.getByText("历史消息 300", { exact: true }).waitFor();
  const handle = page.getByLabel("调整输入框高度");
  const height = (await edit.boundingBox()).height;
  await handle.press("ArrowUp");
  await frame();
  assert.ok((await edit.boundingBox()).height > height);
  assert.ok((await gap()) < 2);
  const offset = () =>
    log
      .locator('[data-id="151"]')
      .evaluate((el) => el.getBoundingClientRect().top);
  const previous = await log.evaluate((el) => {
    el.scrollTop = 22;
    return el.querySelector('[data-id="151"]').getBoundingClientRect().top;
  });
  await log.locator('[data-id="1"]').waitFor();
  await frame();
  assert.ok(
    Math.abs((await offset()) - previous) < 2,
    "位置变化 " + previous + " → " + (await offset()),
  );
  await page.waitForFunction(
    () =>
      document.querySelectorAll(".history-block .line").length > 0 &&
      document.querySelectorAll(".history-block .line").length < 200,
  );
  await edit.fill("翻页后不应回到底部");
  await frame();
  assert.ok(
    Math.abs((await offset()) - previous) < 2,
    "位置变化 " + previous + " → " + (await offset()),
  );
  await click("回到最新");
  await frame();
  assert.ok((await gap()) < 2);
});

test("草稿跨会话、重载、引用回复定位和 GBK 表情检查", async (t) => {
  const { page, click, entry, menu, open, shot, edit } = await screen(t);
  await edit.fill("可以，周五下午发。");
  await menu(4);
  await shot("menu");
  await entry("引用");
  await page.getByText("陈松", { exact: true }).first().click();
  assert.equal(await edit.innerText().then((s) => s.trimEnd()), "");
  await click("表情");
  await click("😀");
  await page.getByText(/含无法发送的字符/).waitFor();
  assert(
    await page.getByRole("button", { name: "发送", exact: true }).isDisabled(),
  );
  await page.reload({ waitUntil: "networkidle" });
  await open();
  assert.equal(
    await edit.innerText().then((s) => s.trimEnd()),
    "可以，周五下午发。",
  );
  await page.locator(".reply-draft").waitFor();
  await click("表情");
  await shot("emoji");
  await page.keyboard.press("Escape");
  await click("发送");
  await page.locator(".quoted").waitFor();
  await shot("reply");
  assert.equal(await edit.innerText().then((s) => s.trimEnd()), "");
  await page.locator(".quoted").click();
  await page.locator('.located[data-id="4"]').waitFor();
  await click("回到最新");
  await page.locator(".located").waitFor({ state: "detached" });
});

test("全局文件检索、收藏、定位、复制、多选与转发确认", async (t) => {
  const { page, click, entry, menu, shot } = await screen(t);
  await menu(4);
  await entry("复制");
  assert.equal(
    await page.evaluate(() => window.copied),
    "周五可以发第一版吗？",
  );
  await menu(4);
  await entry("收藏");
  await click("收藏夹");
  await page.locator(".result-row").first().waitFor();
  await page.locator(".result-row button").first().click();
  await page.locator('.located[data-id="4"]').waitFor();
  await page.keyboard.press("Control+k");
  await page.getByRole("searchbox", { name: "全局搜索" }).fill("排期");
  await page.waitForFunction(
    () => document.querySelectorAll(".result-row").length === 2,
  );
  await shot("search");
  await click("文件与图片");
  await page.locator(".result-row button").first().click();
  await page.locator('.located[data-id="3"]').waitFor();
  await menu(3);
  await entry("多选");
  await page.locator('.line[data-id="2"]').click();
  await click("转发");
  await page.getByRole("dialog").getByText("陈松").click();
  assert(
    !(await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "forward_file"),
    )),
  );
  await shot("forward");
  await click("确认转发");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "forward_file"),
  );
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) => ["send_message", "forward_file"].includes(c.cmd))
        .map((c) => c.cmd),
    ),
    ["send_message", "forward_file"],
  );
});

test("导出、免打扰、删除确认与移除会话", async (t) => {
  const { page, click, entry, menu } = await screen(t);
  await click("会话设置");
  await entry("消息免打扰");
  await page.locator('header [aria-label="消息免打扰"]').waitFor();
  await click("会话设置");
  await entry("导出聊天记录");
  await click("HTML 网页");
  await click("选择保存位置");
  await page.getByText(/已导出 4 条/).waitFor();
  await click("完成");
  await click("会话设置");
  await entry("清空聊天记录");
  await click("取消");
  assert.equal(await page.locator(".line").count(), 4);
  await menu(2);
  await entry("删除");
  await click("确认删除");
  await page.waitForFunction(
    () => document.querySelectorAll(".line").length === 3,
  );
  await click("会话设置");
  await entry("移除会话");
  await click("确认移除");
  await click("会话");
  await page.getByText("林清", { exact: true }).waitFor({ state: "hidden" });
  await click("联系人");
  await page.getByText("林清", { exact: true }).click();
  await page.waitForFunction(
    () => document.querySelectorAll(".line").length === 3,
  );
  await click("会话设置");
  await entry("清空聊天记录");
  await click("确认清空");
  await page.getByText("发送第一条消息").waitFor();
});

test("小窗口不溢出", async (t) => {
  const { page, click, shot } = await screen(t);
  for (const [width, height] of [
    [760, 510],
    [390, 844],
  ]) {
    await page.setViewportSize({ width, height });
    await click("全局搜索");
    await page.getByRole("searchbox", { name: "全局搜索" }).fill("周五");
    await page.locator(".result-row").waitFor();
    await shot("small" + width);
    assert(
      await page.evaluate(() =>
        [
          document.body,
          document.querySelector(".conversation"),
          document.querySelector('[role="dialog"]'),
        ].every((e) => e.scrollWidth <= e.clientWidth + 1),
      ),
    );
    await page.keyboard.press("Escape");
    await page.getByRole("dialog").waitFor({ state: "hidden" });
  }
});

test("创建群聊、隔离旧端、提及、引用、回执、撤回和更名", async (t) => {
  const { page, click, entry, menu, shot, edit } = await screen(t);
  await click("群聊");
  await click("创建群聊");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("群名称").fill("设计评审");
  assert.equal(await dialog.getByText("陈松").count(), 0);
  await dialog.getByText("林清").click();
  await dialog.getByLabel("群公告").fill("周五 15:00 评审，请提前上传终稿。");
  await shot("create");
  await click("下一步");
  await click("创建并邀请");
  await page.getByText("@我", { exact: true }).waitFor();
  await menu(10);
  await entry("引用");
  await click("提及成员");
  await dialog.getByText("@林清").click();
  await edit.press("End");
  await edit.pressSequentially("好的，三点前发。");
  await click("发送");
  await page.getByText("已送达 1/1").waitFor();
  const post = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "post_room").args,
  );
  assert.deepEqual(post.mentions, ["a".repeat(32)]);
  assert.equal(post.reply, 10);
  await shot("room");
  await page.setViewportSize({ width: 1280, height: 800 });
  await click("切换群成员侧栏");
  const roster = page.getByLabel("群成员列表", { exact: true });
  await roster.getByText("林清").first().waitFor();
  await page.getByLabel("筛选侧栏群成员").fill("不存在的人");
  await roster.getByText("没有匹配的群成员").waitFor();
  await page.getByLabel("筛选侧栏群成员").clear();
  await shot("roster");
  await click("收起群成员");
  await page.setViewportSize({ width: 1080, height: 720 });
  await page.getByText("已送达 1/1").click();
  await dialog.getByText("成员送达情况").waitFor();
  await page.keyboard.press("Escape");
  await menu(11);
  await entry("撤回");
  await click("确认撤回");
  await page.locator(".recalled").waitFor();
  await click("群成员与管理");
  await dialog.getByText("管理群聊与邀请成员").waitFor();
  await shot("panel");
  await click("管理群聊与邀请成员");
  await dialog.getByLabel("群名称").fill("设计小组");
  await click("下一步");
  await click("保存更改");
  await page.locator(".conversation h2").getByText("设计小组").waitFor();
});

test("分组群发先确认，发送给内网通和 uTalk 的文件使用选择凭据", async (t) => {
  const { page, click, shot } = await screen(t);
  await click("群聊");
  await click("群发消息");
  const dialog = page.getByRole("dialog");
  const filter = dialog.getByLabel("按分组选择");
  await filter.selectOption({ label: "研发" });
  await click("全选");
  await filter.selectOption({ label: "全部分组" });
  await click("全选");
  await dialog.getByLabel("群发文字").fill("请确认本周排期。");
  await click("选择群发文件");
  await click("下一步");
  await shot("batch");
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "send_batch").length,
    ),
    0,
  );
  await click("确认群发");
  await dialog.getByText("群发结果").waitFor();
  await dialog.getByText(/已送达 2 \/ 2/).waitFor();
  await dialog.getByText(/失败或未确认 1/).waitFor();
  const args = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "send_batch").args,
  );
  assert.deepEqual(
    args.peers.map((p) => p.client),
    ["内网通", "IPMsg"],
  );
  assert.deepEqual(args.tokens, ["picked"]);
  await click("完成");
});
test("被邀请人确认加入和退出群聊", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => window.invite());
  await click("群聊");
  await page.getByText("绘图小组").click();
  await click("查看邀请");
  await click("接受邀请");
  await page.getByLabel("输入消息").waitFor();
  await click("群成员与管理");
  await click("退出群聊");
  await click("确认退出群聊");
  await page.locator(".offline-panel").getByText("已退出").waitFor();
});
test("收藏图片表情、预览后取消、删除表情", async (t) => {
  const { page, click, menu, entry } = await screen(t);
  await page.evaluate(() => window.imagePost());
  await menu(36);
  await entry("收藏为表情");
  await page.getByText("已添加到自定义表情").waitFor();
  await click("表情");
  await click("发送自定义表情 1");
  await page.getByAltText("待发送图片").waitFor();
  await click("移除 自定义表情.png");
  await click("表情");
  await click("移除自定义表情 1");
  assert.equal(await page.getByText("自定义表情", { exact: true }).count(), 0);
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "send_composition"),
    ),
    false,
  );
});

test("小窗口可选择成员并取消创建，未发出邀请", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.setViewportSize({ width: 760, height: 510 });
  await click("群聊");
  await click("创建群聊");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("群名称").fill("新项目");
  await dialog.getByText("林清").click();
  await shot("small-room");
  assert(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await click("下一步");
  await click("上一步");
  await click("取消");
  assert(
    !(await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "edit_room"),
    )),
  );
});

test("设备指纹验证、明文提示与身份变化拦截", async (t) => {
  const { page, click, shot, edit } = await screen(t);
  await click("设备安全 · 加密 · 未验证");
  await shot("device");
  const code = page.getByPlaceholder("末 8 位");
  await code.fill("00000000");
  await click("确认验证");
  await page.getByText(/末 8 位不匹配/).waitFor();
  await code.fill("91ec832a");
  await click("确认验证");
  await page.getByText("加密 · 已验证", { exact: true }).last().waitFor();
  await page.keyboard.press("Escape");
  await page.getByText("陈松", { exact: true }).first().click();
  await click("设备安全 · 明文");
  await page.getByText(/旧版协议/).waitFor();
  await page.keyboard.press("Escape");
  await page.getByText("林清", { exact: true }).first().click();
  await page.evaluate(() => window.replaceDevice());
  await page.getByText(/已暂停收发/).waitFor();
  assert.equal(await edit.count(), 0);
  await shot("changed");
});

test("黑名单、保留期限、锁定解锁及备份确认", async (t) => {
  const { page, click, shot, edit } = await screen(t);
  await click("设备安全 · 加密 · 未验证");
  await click("拉黑设备");
  await click("确认拉黑");
  await click("设置");
  await click("安全与隐私");
  await shot("security");
  await click("解除拉黑");
  await click("确认解除拉黑");
  await page.getByText(/这里会列出/).waitFor();
  await click("备份");
  assert.ok(await page.getByRole("button", { name: "创建备份" }).isDisabled());
  await click("隐私");
  await page.getByLabel("自动锁定").selectOption("1");
  await page.getByLabel("新 PIN").fill("123456");
  await page.getByLabel("重复 PIN").fill("123456");
  await page.getByLabel("聊天记录保留").selectOption("30");
  assert.ok(
    await page.getByRole("button", { name: "保存隐私设置" }).isDisabled(),
  );
  await page.getByLabel(/我了解/).check();
  await click("保存隐私设置");
  await page.getByText("隐私设置已保存").waitFor();
  await shot("privacy");
  await click("立即锁定");
  await page.getByText("uTalk 已锁定").waitFor();
  assert.equal(await edit.count(), 0);
  await shot("locked");
  await page.getByLabel("应用 PIN").fill("567890");
  await click("解锁");
  await page.getByText("Error: PIN 不正确").waitFor();
  await page.getByLabel("应用 PIN").fill("123456");
  await click("解锁");
  await edit.waitFor();
  await click("设置");
  await click("断开连接");
  await page
    .getByRole("textbox", { name: "显示昵称", disabled: false })
    .waitFor();
  await click("安全与隐私");
  await click("备份");
  await click("恢复备份");
  await click("取消");
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "history_archive").length,
    ),
    0,
  );
});
test("小窗口设备指纹和隐私设置不溢出", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.setViewportSize({ width: 390, height: 680 });
  await click("设备安全 · 加密 · 未验证");
  const dialog = page.getByRole("dialog");
  await dialog.waitFor();
  await shot("small-device");
  assert.ok(
    await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
  );
  await page.keyboard.press("Escape");
  await click("返回主页");
  await click("设置");
  await click("安全与隐私");
  await click("隐私");
  await shot("small-privacy");
  assert.ok(
    await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
  );
});

test("仅发现的内网通设备不开放发送，互通后合并为一个联系人并按上级部门筛选", async (t) => {
  const { page, click, shot } = await screen(t);
  const list = page.getByLabel("联系人列表");
  await page.evaluate(() => window.presence("device"));
  await list.getByText("192.0.2.13", { exact: true }).click();
  await page.getByText(/已发现内网通设备/).waitFor();
  assert.equal(await page.getByLabel("输入消息").count(), 0);
  await shot("device");
  await page.evaluate(() => window.presence("native"));
  await list.getByText("李川").waitFor();
  await page.getByText("已收到内网通名片").waitFor();
  await list.getByText("在线 · 仅名片 · 192.0.2.13").waitFor();
  assert.equal(await page.getByLabel("输入消息").count(), 0);
  assert.equal(await list.locator(".person").count(), 3);
  await page.getByText(/暂未建立原生文字连接/).waitFor();
  await shot("native");
  await page.evaluate(() => window.presence("ready"));
  await page.getByLabel("输入消息").waitFor();
  await list.getByText("李川").waitFor();
  assert.equal(await list.locator(".person").count(), 3);
  await list.locator(".department-heading").filter({ hasText: "总部" }).click();
  assert.equal(await list.getByText("李川").count(), 0);
  await page.getByLabel("按分组筛选").selectOption({ label: "总部/研发" });
  await list.getByText("李川").waitFor();
  assert.equal(await list.locator(".person").count(), 1);
  await page.evaluate(() => window.presence("gone"));
  await list.getByText(/离线 · 192.0.2.13/).waitFor();
  await click("群聊");
  await click("群发消息");
  assert.equal(await page.getByRole("dialog").getByText("李川").count(), 0);
});
test("单聊按原生文件夹能力显示入口，确认后只发送令牌，接收须手动选择", async (t) => {
  const { page, click, shot } = await screen(t);
  const button = page.getByRole("button", { name: "选择文件夹", exact: true });
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByText(/内网通 · 原生图文与文件/).waitFor();
  assert.equal(await button.count(), 0);
  await page.evaluate(() =>
    window.presence("media", {
      folder_port: 49202,
      signature: "",
      status: "available",
      custom_avatar: false,
    }),
  );
  await button.click();
  await page.getByText(/文件夹 · 18 项/).waitFor();
  await click("发送");
  await page.getByText(/包含隐藏文件|包括隐藏文件/).waitFor();
  await shot("folder-confirm");
  await click("返回编辑");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "send_composition"),
    ),
    false,
  );
  await click("发送");
  await click("确认发送");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  const sent = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "send_composition").args.draft,
  );
  assert.deepEqual(
    sent.parts.map((p) => p.token),
    ["folder-token"],
  );
  assert.equal(sent.peer.native_info.folder_port, 49202);
  await page.evaluate(() =>
    window.receiveNative("[文件夹] 资料.png", {
      uid: "dir-1",
      folder: true,
      file: { name: "资料.png", image: false, size: 1540096 },
      stage: "waiting",
      done: 0,
      outgoing: false,
      path: null,
    }),
  );
  await page.getByText("选目录").waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "accept_file"),
    ),
    false,
  );
  await shot("folder-receive");
  await page.setViewportSize({ width: 760, height: 510 });
  const card = page.locator(".file-card").last();
  assert(await card.evaluate((el) => el.scrollWidth <= el.clientWidth));
  await shot("folder-small");
  const collision = card.getByLabel("同名处理");
  assert.equal(await collision.inputValue(), "rename");
  assert.equal(await collision.locator("option[value=replace]").count(), 0);
  await collision.selectOption("skip");
  await click("选目录");
  await page.waitForFunction(() =>
    window.calls.some(
      (c) =>
        c.cmd === "accept_file" &&
        c.args.saveAs === true &&
        c.args.collision === "skip" &&
        c.args.uid === "dir-1",
    ),
  );
  await page.evaluate(() =>
    window.receiveNative("[文件夹] 进行中", {
      uid: "folder-copy",
      folder: true,
      file: { name: "进行中", image: false, size: 1540096 },
      stage: "transferring",
      done: 1024,
      items_done: 3,
      items: 9,
      outgoing: false,
      path: null,
    }),
  );
  await page.getByText(/3\/9 项/).waitFor();
  await click("暂停");
  await page.waitForFunction(() =>
    window.calls.some(
      (c) =>
        c.cmd === "pause_file" && c.args.uid === "folder-copy" && c.args.paused,
    ),
  );
  await page.evaluate(() => window.presence("media"));
  await button.waitFor({ state: "detached" });
  await page.evaluate(() =>
    window.receiveNative("[文件夹] 中断", {
      uid: "dir-break",
      folder: true,
      file: { name: "中断", image: false, size: 1540096 },
      stage: "failed",
      done: 524288,
      retained: 524288,
      outgoing: false,
      path: null,
    }),
  );
  await page
    .getByText(/已保留 512 KB，重发后选原目录，校验通过后续传/)
    .waitFor();
  assert(await card.evaluate((el) => el.scrollWidth <= el.clientWidth));
  await shot("folder-resume");
  await page.evaluate(() =>
    window.receiveNative("[文件] 日报", {
      uid: "dir-restart",
      file: { name: "日报", image: false, size: 1540096 },
      stage: "cancelled",
      interrupted: true,
      done: 262144,
      retained: 262144,
      outgoing: false,
      path: null,
    }),
  );
  await page
    .getByText(/已保留 256 KB，重发后选原目录，校验通过后续传/)
    .waitFor();
  await page.evaluate(() =>
    window.receiveNative("[文件夹] 完成.png", {
      uid: "dir-2",
      folder: true,
      file: { name: "完成.png", image: false, size: 1540096 },
      stage: "completed",
      done: 1540096,
      resumed: 520192,
      outgoing: false,
      path: "out/完成.png",
    }),
  );
  await page.getByRole("button", { name: "显示文件夹位置" }).waitFor();
  await page.getByText("已续传 · 沿用 508 KB").waitFor();
  assert.equal(
    await page
      .locator(".file-card")
      .last()
      .getByRole("button", { name: "另存为" })
      .count(),
    0,
  );
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "preview_image"),
    ),
    false,
  );
});

test("手动标记未读、首条未读定位和全部已读", async (t) => {
  const { page, click, entry, shot } = await screen(t);
  await click("会话设置");
  await entry("标记未读");
  await click("会话");
  const all = page.getByRole("button", { name: "全部标为已读" });
  await click("全部标为已读");
  assert.equal(await all.isDisabled(), true);
  await page.evaluate(() => {
    window.receiveNwt("1");
    window.receiveNwt("2");
  });
  await page.getByLabel("最近会话").getByText("陈松", { exact: true }).click();
  await page.getByText("以下为未读消息").waitFor();
  await click("跳到首条未读");
  await shot("unread");
});

test("换址核对后合并历史和文字草稿，取消不会迁移", async (t) => {
  const { page, click, edit, shot } = await screen(t);
  await page.evaluate(() => window.newAddress(true));
  await page.getByLabel("联系人列表").getByText("赵凡").click();
  await edit.fill("只保留在本机的草稿");
  await page.evaluate(() => window.newAddress(false));
  await click("核对合并");
  await shot("address-move");
  await click("取消");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "merge_native"),
    ),
    false,
  );
  await click("核对合并");
  await click("已核对，确认合并");
  await page
    .locator(".bubble")
    .getByText("旧地址的记录")
    .or(page.locator(".bubble").filter({ hasText: "旧地址的记录" }))
    .first()
    .waitFor();
  await edit
    .getByText("只保留在本机的草稿")
    .or(edit.filter({ hasText: "只保留在本机的草稿" }))
    .first()
    .waitFor();
  const state = await page.evaluate(() => ({
    drafts: Object.keys(localStorage).filter((n) =>
      n.startsWith("utalk.draft.nwt:"),
    ),
    calls: window.calls.filter((c) => c.cmd === "merge_native"),
  }));
  assert.equal(state.calls.length, 1);
  assert.equal(state.calls[0].args.request.last, 120);
  assert.equal(state.drafts.length, 1);
  assert.match(state.drafts[0], /192\.0\.2\.22/);
});
test("文件夹拖入仅预览，发送前不上传", async (t) => {
  const { page } = await screen(t);
  await page.evaluate(() =>
    window.presence("media", {
      folder_port: 49300,
      status: "available",
      signature: "",
      custom_avatar: false,
    }),
  );
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "选择文件夹", exact: true }).waitFor();
  await page.locator(".messages").evaluate((el) => {
    const r = el.getBoundingClientRect();
    window.dropTest([
      (r.x + 40) * devicePixelRatio,
      (r.y + 36) * devicePixelRatio,
    ]);
  });
  await page.locator(".compose-attachment").getByText("设计资料").waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "send_composition"),
    ),
    false,
  );
});
test("重新上线后查看中断记录，收到同文件新邀请时收起提示", async (t) => {
  const { page, click } = await screen(t);
  const offer = (stage) =>
    page.evaluate((stage) => {
      const failed = stage === "failed";
      window.mockTransfer({
        id: failed ? 220 : 221,
        item: {
          uid: "resume-" + stage,
          file: { name: "图纸.zip", size: 524288, image: false },
          outgoing: false,
          done: 0,
          retained: failed ? 65536 : 0,
          stage,
          path: null,
        },
      });
    }, stage);
  await offer("failed");
  await click("查看中断记录");
  const dialog = page.getByRole("dialog");
  await dialog
    .getByRole("button", { name: "已中断", exact: true, pressed: true })
    .waitFor();
  await dialog.getByText("图纸.zip", { exact: true }).first().waitFor();
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await offer("waiting");
  await page.getByText(/曾保留 64 KB/).waitFor();
  assert.equal(await page.getByText("查看中断记录").count(), 0);
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "accept_file"),
    ),
    false,
  );
});

test("批量接收文件和文件夹，历史断点提示，跳过发送任务", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    for (let i = 0; i < 4; i++) {
      window.mockTransfer({
        id: 71 + i,
        item: {
          uid: "pickup" + i,
          folder: i === 2,
          file: {
            name: i === 2 ? "原始资料" : "数据表.xlsx",
            size: 1048576,
            image: false,
          },
          done: 0,
          outgoing: i === 3,
          retained: i === 0 ? 65536 : 0,
          stage: i === 0 ? "failed" : "waiting",
          path: null,
        },
      });
    }
  });
  await page.getByText(/曾保留 64 KB/).waitFor();
  await click("文件传输");
  await click("批量操作");
  const dialog = page.getByRole("dialog").first();
  await dialog.getByText(/全选（/).click();
  await click("批量接收");
  await page.getByText("接收（2）", { exact: true }).waitFor();
  await shot("bulk-accept");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "accept_file"),
    ),
    false,
  );
  await click("确认接收");
  await page.getByText("已处理 2 项").waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) => c.cmd === "accept_file")
        .map((c) => c.args.uid)
        .sort(),
    ),
    ["pickup1", "pickup2"],
  );
});
test("长会话只刷新文件进度，滚动回看与暂停、完成仍反映最新状态", async (t) => {
  const { page, edit } = await screen(t);
  await edit.fill("输入中的草稿");
  await page.evaluate(async () => {
    const { useSession } = await import("/src/stores/session.ts");
    const messages = Array.from({ length: 600 }, (_, i) => ({
      id: 1000 + i,
      text: "历史记录 " + i,
      packet: String(i),
      status: "delivered",
      at: 1700000000000 + i * 3000,
    }));
    useSession.setState({ page: { messages, more: false } });
    window.sample = {
      uid: "progress",
      file: { name: "计划.bin", size: 1048576, image: false },
      done: 0,
      stage: "transferring",
      outgoing: true,
      path: null,
      detail: null,
    };
    window.mockTransfer({ id: 1601, item: window.sample });
  });
  const card = page.locator('.line[data-id="1601"]');
  await card.getByText("发送中 0%").waitFor();
  const invalidations = await page.evaluate(async () => {
    const { useSession } = await import("/src/stores/session.ts");
    const counts = { list: 0, history: 0 };
    const stop = useSession.subscribe((next, old) => {
      if (next.page !== old.page) counts.history++;
      if (next.peers !== old.peers) counts.list++;
    });
    for (let i = 1; i <= 40; i++)
      window.mockProgress({ ...window.sample, done: i * 20480 });
    stop();
    return counts;
  });
  assert.deepEqual(invalidations, { list: 0, history: 0 });
  await card.getByText("发送中 78%").waitFor();
  assert.match(await edit.innerText(), /输入中的草稿/);
  await page.evaluate(() =>
    window.mockProgress({ ...window.sample, done: 819200, paused: true }),
  );
  await card.getByText("已暂停 78%").waitFor();
  const viewport = page.locator(".messages");
  await viewport.evaluate((el) => {
    el.scrollTop = 0;
  });
  await page.locator('.line[data-id="1000"]').getByText("历史记录 0").waitFor();
  await page.evaluate(() =>
    window.mockProgress({
      ...window.sample,
      done: 1048576,
      stage: "completed",
    }),
  );
  await viewport.evaluate((el) => {
    el.scrollTop = el.scrollHeight;
  });
  await card.getByText("已发送", { exact: true }).waitFor();
  assert.equal(await card.getByRole("button", { name: "暂停" }).count(), 0);
});

test("传输中心调速、批量操作和恢复确认，不再提供断点管理", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    const tasks = [
      "transferring",
      "transferring",
      "cancelled",
      "completed",
      "failed",
      "transferring",
    ].map((stage, i) => ({
      key: "a",
      id: 100 + i,
      at: Date.now() - i * 1500,
      item: {
        uid: "tx" + i,
        file: { name: "会议资料" + i + ".bin", size: 1048576, image: false },
        done: stage === "completed" ? 1048576 : 524288,
        elapsed_ms: 2000,
        bps: 262144,
        paused: i === 1,
        stage,
        outgoing: i === 2 || i === 4,
        interrupted: i === 2,
        path: null,
      },
    }));
    for (const row of tasks)
      if (row.item.stage === "transferring") window.mockTransfer(row);
    window.activeTransfer = tasks[0].item;
    window.tasks = tasks.filter((row) => row.item.stage !== "transferring");
  });
  await click("文件传输");
  const dialog = page.getByRole("dialog").first();
  await dialog.getByRole("button", { name: "进行中 (3)" }).waitFor();
  assert.equal(
    await dialog.getByRole("button", { name: /断点管理|临时文件/ }).count(),
    0,
  );
  await dialog.getByText(/平均 512 KB\/s · 完整传输/).waitFor();
  await dialog.getByRole("img", { name: "最近 45 秒实时传输速度" }).waitFor();
  await dialog.getByText("接收 512 KB/s").waitFor();
  await page.evaluate(() =>
    window.mockProgress({ ...window.activeTransfer, bps: 524288 }),
  );
  await dialog.getByText("接收 768 KB/s").waitFor();
  const download = dialog.locator(".traffic polyline").last();
  await download.waitFor();
  const points = (await download.getAttribute("points")).split(" ");
  assert.ok(points.length >= 2);
  assert.ok(new Set(points.map((point) => point.split(",")[1])).size >= 2);
  await shot("transfers");
  await page.evaluate(() => window.mockRecall(103));
  await dialog.getByText("会议资料3.bin").waitFor({ state: "hidden" });
  await click("传输设置");
  await page.getByLabel("最大并发任务").selectOption("4");
  assert.equal(
    await page.getByRole("button", { name: /断点管理|临时文件/ }).count(),
    0,
  );
  await page.getByLabel("下载限速").fill("8");
  await click("保存传输设置");
  await page.getByText(/限速请输入/).waitFor();
  await page.getByLabel("下载限速").fill("256");
  await shot("limits");
  await click("保存传输设置");
  await page.getByLabel("下载限速").waitFor({ state: "hidden" });
  assert.deepEqual(await page.evaluate(() => window.limits), {
    parallel: 4,
    uploadKib: 0,
    downloadKib: 256,
  });
  await click("恢复中断任务（1）");
  await page.getByRole("button", { name: "确认恢复中断任务" }).waitFor();
  assert.equal(
    await page.evaluate(() => window.calls.some((c) => c.cmd === "retry_file")),
    false,
  );
  await click("确认恢复中断任务");
  await page.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls.filter((c) => c.cmd === "retry_file").map((c) => c.args.uid),
    ),
    ["tx2"],
  );
  await click("批量操作");
  await page.getByLabel("全选（0）").check();
  await page.setViewportSize({ width: 760, height: 510 });
  await shot("batch-transfers");
  assert.ok(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth));
  await click("批量暂停");
  await page.getByText("已处理 2 项", { exact: true }).waitFor();
  assert.deepEqual(
    (
      await page.evaluate(() =>
        window.calls
          .filter((c) => c.cmd === "pause_file")
          .map((c) => c.args.uid),
      )
    ).sort(),
    ["tx0", "tx5"],
  );
  await click("批量操作");
  await page.getByLabel("选择 会议资料1.bin").check();
  await click("批量继续");
  await page.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.equal(
    await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "pause_file").at(-1).args.paused,
    ),
    false,
  );
  await click("批量操作");
  await page.getByLabel("选择 会议资料0.bin").check();
  await click("批量取消任务");
  await click("确认取消任务");
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "cancel_file").length,
    ),
    1,
  );
});

test("原生图片预览支持滚轮、拖拽和双击复位", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.evaluate(() =>
    window.receiveNative("[图片]", {
      uid: "zoom-test",
      file: { name: "排期.png", size: 25000, image: true },
      stage: "completed",
      outgoing: false,
      path: "D:/Files/排期.png",
      done: 25000,
    }),
  );
  await click("放大图片");
  const view = page.locator(".picture-view");
  await view.locator("img").waitFor();
  await view.hover();
  await page.mouse.wheel(0, -200);
  await page.waitForFunction(() => {
    const view = document.querySelector(".picture-view");
    return view.scrollWidth > view.clientWidth;
  });
  const box = await view.boundingBox();
  await page.mouse.down();
  await page.mouse.move(box.x + 100, box.y + 100, { steps: 8 });
  await page.mouse.up();
  assert.ok(await view.evaluate((v) => v.scrollLeft > 0));
  await shot("zoom");
  await view.dblclick();
  await page.waitForFunction(() => {
    const view = document.querySelector(".picture-view");
    return view.scrollWidth === view.clientWidth;
  });
  await click("原始大小");
  const percent = page.locator(".picture-tools span");
  await page.getByText("100%", { exact: true }).waitFor();
  assert.equal(
    await view.locator("img").evaluate((el) => el.clientWidth),
    1440,
  );
  await click("旋转");
  assert.equal(await percent.textContent(), "100%");
  await page.keyboard.press("0");
  await page.waitForFunction(
    () => document.querySelector(".picture-tools span").textContent !== "100%",
  );
  await page.keyboard.press("1");
  await page.getByText("100%", { exact: true }).waitFor();
  await page.keyboard.press("-");
  await page.getByText("80%", { exact: true }).waitFor();
});

async function offlineComposer(page) {
  await page
    .locator(".peer-security")
    .getByText(/^离线 · /)
    .waitFor();
  await page.getByLabel("输入消息").waitFor();
  assert.equal(await page.getByText(/上线后自动发送|待发设置/).count(), 0);
}

test("离线单聊直接回车入队，防连发，切换与重载后仍能取消", async (t) => {
  const { page, click, edit, open } = await screen(t);
  await page.evaluate(() => {
    window.pauseQueue = true;
    window.peerOffline();
  });
  await offlineComposer(page);
  await edit.fill("等你回办公室再看");
  await edit.press("Enter");
  await page.waitForFunction(() => !!window.releaseQueue);
  await page.keyboard.press("Enter");
  await page.evaluate(() => {
    window.pauseQueue = false;
    window.releaseQueue();
  });
  const queued = page.locator(".queued-line");
  await queued.getByText("等待上线").waitFor();
  assert.equal(await queued.count(), 1);
  assert.equal((await edit.innerText()).trim(), "");
  assert.equal(await page.getByRole("dialog").count(), 0);
  assert.equal(await queued.getByText(/已送达|已发送/).count(), 0);
  await edit.fill("还有一条");
  await click("发送");
  await queued.getByText("还有一条").waitFor();
  const commands = await page.evaluate(() =>
    window.calls.filter((c) =>
      ["send_message", "enqueue_text", "submit_queued"].includes(c.cmd),
    ),
  );
  assert.deepEqual(
    commands.map((c) => c.cmd),
    ["enqueue_text", "enqueue_text"],
  );
  assert.deepEqual(commands[0].args.schedule, {
    id: null,
    manual: false,
    ttl: 0,
  });
  assert.equal(commands[0].args.key, "a");
  await queued.last().getByRole("button", { name: "取消待发消息" }).click();
  await queued.getByText("还有一条").waitFor({ state: "detached" });
  await click("会话");
  await page.getByText("陈松", { exact: true }).first().click();
  await queued.waitFor({ state: "detached" });
  await page.getByText("林清", { exact: true }).first().click();
  await queued.getByText("等你回办公室再看").waitFor();
  await page.evaluate(() =>
    sessionStorage.setItem("mock-outbox", JSON.stringify(window.outbox)),
  );
  await page.reload({ waitUntil: "networkidle" });
  await page.evaluate(() => {
    window.outbox = JSON.parse(sessionStorage.getItem("mock-outbox"));
  });
  await open();
  await page.evaluate(() => window.peerOffline());
  await queued.getByText("等待上线").waitFor();
  await click("取消待发消息");
  await queued.waitFor({ state: "detached" });
  assert.deepEqual(await page.evaluate(() => window.outbox), []);
});

test("离线内网通用原生身份排队，入队失败保留草稿，送出事件清除待发", async (t) => {
  const { page, click, edit } = await screen(t);
  await page.evaluate(() => window.presence("ready"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.evaluate(() => {
    window.failQueue = "待发送队列已满";
    window.presence("gone");
  });
  await offlineComposer(page);
  await edit.fill("明天见 👋");
  await click("发送");
  await page.getByText(/待发送队列已满/).waitFor();
  assert.equal((await edit.innerText()).trim(), "明天见 👋");
  assert.equal(await page.locator(".queued-line").count(), 0);
  await page.evaluate(() => (window.failQueue = ""));
  await click("发送");
  const queued = page.locator(".queued-line");
  await queued.getByText("明天见 👋").waitFor();
  assert.equal(
    await page.evaluate(
      () =>
        window.calls.find((c) => c.cmd === "enqueue_text").args.peer.nwt_uid,
    ),
    "a".repeat(32),
  );
  await page.evaluate(() => {
    window.outbox = [];
    window.queueChanged("new-contact");
  });
  await queued.waitFor({ state: "detached" });
});

test("离线不丢引用，无可信身份的联系人不能排队", async (t) => {
  const { page, edit, menu, entry, click } = await screen(t);
  await edit.fill("保留引用");
  await menu(4);
  await entry("引用");
  await page.evaluate(() => window.peerOffline());
  await page.getByText("离线时请取消引用后发送").waitFor();
  await edit.press("Enter");
  assert.equal(await page.evaluate(() => window.outbox), undefined);
  await page.locator(".reply-draft").waitFor();
  await click("取消引用");
  await click("发送");
  await page.locator(".queued-line").getByText("保留引用").waitFor();
  await page.getByText("陈松", { exact: true }).first().click();
  await page.evaluate(() => window.peerOffline("b"));
  await page.locator(".offline-panel").waitFor();
  assert.equal(await edit.count(), 0);
});

test("本机回声离线可直接发送文字，MCP 待发只能取消", async (t) => {
  const { page, edit, click } = await screen(t);
  await page.evaluate(() => window.echoOnline());
  await page.getByLabel("联系人列表").getByText("回声助手").click();
  await page.evaluate(() => window.peerOffline("local:echo"));
  await offlineComposer(page);
  assert.equal(
    await page.getByRole("button", { name: /^选择文件夹?$/ }).count(),
    0,
  );
  await edit.fill("本机测试");
  await click("发送");
  const queued = page.locator(".queued-line");
  await queued.getByText("等待上线").waitFor();
  assert.equal(await page.evaluate(() => window.outbox[0].key), "local:echo");
  await click("取消待发消息");
  await queued.waitFor({ state: "detached" });
  await page.evaluate(() => {
    window.outbox = [
      {
        key: "local:echo",
        id: 7,
        body: "来自客户端",
        state: "waiting",
        mcp: true,
      },
    ];
    window.echoOnline();
    window.queueChanged("local:echo");
  });
  await queued.getByText("来自 MCP · 本次运行有效").waitFor();
  await click("会话设置");
  await page.getByRole("menuitem", { name: "待发送消息" }).click();
  await page
    .getByLabel("待发送列表")
    .getByText("来自 MCP · 本次运行有效")
    .waitFor();
  for (const name of ["编辑待发送", "立即发送", "添加文件"]) {
    assert.equal(
      await page.getByRole("button", { name, exact: true }).count(),
      0,
    );
  }
  await click("取消待发送");
  await page.getByText("暂无待发送消息").waitFor();
});

test("离线单聊待发列表仅管理已排队的内容，编辑保留自动发送", async (t) => {
  const { page, click, shot, edit } = await screen(t);
  await page.evaluate(() => window.presence("ready"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.evaluate(() => window.presence("gone"));
  await offlineComposer(page);
  await edit.fill("到办公室后请看下周排期");
  await click("发送");
  await page.locator(".queued-line").getByText("等待上线").waitFor();
  await click("会话设置");
  await page.getByRole("menuitem", { name: "待发送消息" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByText("等待上线", { exact: true }).waitFor();
  assert.equal(await dialog.locator("textarea,select").count(), 0);
  assert.equal(
    await dialog.getByRole("button", { name: /加入待发送|添加文件/ }).count(),
    0,
  );
  await click("编辑待发送");
  await dialog.getByLabel("待发送文字").fill("上午请看下周排期");
  await click("保存修改");
  await dialog.getByText("上午请看下周排期", { exact: true }).waitFor();
  assert.equal(await page.evaluate(() => window.outbox[0].state), "waiting");
  await shot("outbox");
  await click("取消待发送");
  await page.getByText("暂无待发送消息").waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "send_message").length,
    ),
    0,
  );
});

test("旧手动待发送文字保留有效期，可修改、手动提交和批量取消", async (t) => {
  const { page, click, shot } = await screen(t);
  const expires = Math.floor(Date.now() / 1000) + 3600;
  await page.evaluate((expires) => {
    window.outbox = [
      {
        key: "192.0.2.13:2425",
        id: 1,
        body: "第一版",
        state: "manual",
        expires,
      },
    ];
    window.presence("media");
  }, expires);
  await page.getByLabel("联系人列表").getByText("李川").click();
  await click("会话设置");
  await page.getByRole("menuitem", { name: "待发送消息" }).click();
  await click("编辑待发送");
  await page.getByLabel("待发送文字").fill("更新后的排期");
  await click("保存修改");
  await page.getByLabel("待发送列表").getByText("更新后的排期").waitFor();
  const [item] = await page.evaluate(() => window.outbox);
  assert.equal(item.state, "manual");
  assert.equal(item.expires, expires);
  await page.getByText(/到期/).first().waitFor();
  await shot("scheduled");
  await click("立即发送");
  await page.getByText("暂无待发送消息").waitFor();
  await page.evaluate(() => {
    const key = "192.0.2.13:2425";
    window.outbox = [
      { key, id: 2, body: "一", state: "manual" },
      { key, id: 3, body: "二", state: "waiting" },
    ];
    window.queueChanged(key);
  });
  await page.getByRole("button", { name: /批量取消待发送/ }).click();
  await click("确认取消");
  await page.getByText("暂无待发送消息").waitFor();
});
test("待处理会话保留失去联系人的旧任务，只能查看和取消该会话", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.outbox = [
      { key: "orphan", id: 1, body: "旧会话草案", state: "manual" },
      { key: "a", id: 2, body: "林清的消息", state: "waiting" },
    ];
  });
  await click("会话");
  const recent = page.getByLabel("最近会话");
  await recent.getByText("[待发送]").waitFor();
  const missing = recent.getByText("原联系人不可用");
  assert.equal(await missing.count(), 0);
  await click("只看待处理");
  await missing.click();
  const dialog = page.getByRole("dialog");
  await dialog.getByText("旧会话草案").waitFor();
  assert.equal(await dialog.getByText("林清的消息").count(), 0);
  assert.equal(
    await dialog.getByRole("button", { name: /编辑待发送|立即发送/ }).count(),
    0,
  );
  await click("取消待发送");
  await dialog.getByText("暂无待发送消息").waitFor();
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "cancel_queued").args,
    ),
    { key: "orphan", id: 1 },
  );
  await page.keyboard.press("Escape");
  await missing.waitFor({ state: "detached" });
  await recent.getByText("林清", { exact: true }).waitFor();
  assert.deepEqual(await page.evaluate(() => window.outbox.map((i) => i.key)), [
    "a",
  ]);
});
test("内网通自动接收图片按会话和设备设置，默认关闭", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await click("会话设置");
  await page.getByRole("menuitem", { name: "图片自动接收" }).click();
  const select = page.getByLabel("单张图片上限");
  assert.equal(await select.inputValue(), "0");
  await select.selectOption("4");
  await shot("auto-image");
  await click("保存设置");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  const args = await page.evaluate(
    () => window.calls.filter((c) => c.cmd === "image_policy").at(-1).args,
  );
  assert.equal(args.mib, 4);
  assert.equal(args.scope, "a".repeat(32));
  await click("会话设置");
  await page.getByRole("menuitem", { name: "图片自动接收" }).click();
  await page.waitForFunction(
    () =>
      document.querySelector('select[aria-label="单张图片上限"]')?.value ===
      "4",
  );
});

test("原生文件端口就绪后可选择文件、粘贴图片和手动接收", async (t) => {
  const { page, click, shot, edit } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page
    .getByText(/内网通 · 原生图文与文件 · 192.0.2.13:9012 · UTF-8/)
    .waitFor();
  await click("选择文件");
  await click("发送");
  await click("确认发送");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  await edit.evaluate(async (el) => {
    const c = document.createElement("canvas");
    c.width = 128;
    c.height = 60;
    const ctx = c.getContext("2d");
    ctx.fillStyle = "#078976";
    ctx.fillRect(0, 0, 128, 60);
    ctx.fillStyle = "white";
    ctx.font = "18px sans-serif";
    ctx.fillText("uTalk", 40, 38);
    const data = new DataTransfer();
    data.items.add(
      new File([await new Promise((r) => c.toBlob(r))], "样图.png", {
        type: "image/png",
      }),
    );
    el.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData: data,
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  await page.getByAltText("待发送图片").waitFor();
  await click("发送");
  assert.equal(await page.getByText(/作为 PNG 文件发送/).count(), 0);
  await click("确认发送");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  const calls = await page.evaluate(() =>
    window.calls
      .filter((c) => c.cmd === "send_composition")
      .map((c) => c.args.draft),
  );
  assert.deepEqual(
    calls.map((c) => c.parts[0].kind),
    ["file", "image"],
  );
  assert.deepEqual(
    calls[0].parts.map((p) => p.token),
    ["picked"],
  );
  assert(calls[1].parts[0].data.startsWith("iVBOR"));
  for (const args of calls) {
    assert.equal(args.peer.discovery_only, true);
    assert.equal(args.peer.nwt_uid, "a".repeat(32));
    assert.equal(args.peer.native_file_port, 49201);
  }
  await page.evaluate(() =>
    window.receiveNative("[图片] 图片-17.png", {
      uid: "received",
      file: { name: "图片-17.png", size: 0, image: true },
      stage: "waiting",
      done: 0,
      outgoing: false,
      path: null,
    }),
  );
  await page.getByText(/接收后显示大小/).waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "accept_file"),
    ),
    false,
  );
  await page.evaluate(() =>
    window.receiveNative("[图片] 已缓存.png", {
      uid: "cached",
      file: { name: "已缓存.png", size: 68, image: true },
      stage: "waiting",
      done: 0,
      outgoing: true,
      path: null,
      image_acknowledged: true,
    }),
  );
  await page.getByText("图片消息已送达").waitFor();
  await page.getByText(/可能已有缓存/).waitFor();
  await page.evaluate(() =>
    window.receiveNative("[图片] 无回执.png", {
      uid: "unconfirmed-image",
      classic_document: "b".repeat(32),
      file: { name: "无回执.png", size: 68, image: true },
      stage: "waiting",
      done: 0,
      outgoing: true,
      path: null,
    }),
  );
  const unconfirmed = page
    .locator(".file-card")
    .filter({ hasText: "无回执.png" });
  await unconfirmed.getByText("图片已发出，未确认下载").waitFor();
  assert.equal(await unconfirmed.getByText("图片消息已送达").count(), 0);
  await shot("native-files");
  const policy = page.getByLabel("同名处理");
  await policy.selectOption("replace");
  await page.getByRole("button", { name: "选择文件…", exact: true }).waitFor();
  await policy.selectOption("rename");
  await click("接收");
  await page.waitForFunction(() =>
    window.calls.some(
      (c) => c.cmd === "accept_file" && c.args.uid === "received",
    ),
  );
  await page.evaluate(() => window.presence("chat"));
  await page.getByText(/内网通 · 原生文字 ·/).waitFor();
  assert.equal(
    await page.getByRole("button", { name: "选择文件", exact: true }).count(),
    0,
  );
});

test("原生聊天无需互通即可发送中文、换行和表情，并隔离文件入口", async (t) => {
  const { page, shot, edit } = await screen(t);
  const list = page.getByLabel("联系人列表");
  await page.evaluate(() => window.presence("chat"));
  await list.getByText("李川").click();
  await page.getByText(/内网通 · 原生文字 · 192.0.2.13:9012 · UTF-8/).waitFor();
  assert.equal(
    await page.getByRole("button", { name: "选择文件", exact: true }).count(),
    0,
  );
  assert.equal(
    await page.getByRole("button", { name: "截图", exact: true }).count(),
    0,
  );
  await page.evaluate(() =>
    window.receiveNative("开发环境已经更新，下午一起看下？"),
  );
  await page
    .getByText("开发环境已经更新，下午一起看下？", { exact: true })
    .first()
    .waitFor();
  await edit.fill("中".repeat(4097));
  await page.getByText(/原生文字最多 4096/).waitFor();
  assert(
    await page.getByRole("button", { name: "发送", exact: true }).isDisabled(),
  );
  const body = "可以，下午两点见。\n会议室 A & B 👋";
  await edit.fill(body);
  await edit.press("Enter");
  await page
    .getByText(/已送达/)
    .first()
    .waitFor();
  const sent = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "send_message").args,
  );
  assert.equal(sent.text, body);
  assert.equal(sent.peer.nwt_uid, "a".repeat(32));
  assert.equal(sent.peer.native_chat, true);
  assert.equal(sent.peer.nwt_thread, true);
  assert.equal(sent.peer.discovery_only, true);
  await shot("native-chat");
  await page.setViewportSize({ width: 820, height: 580 });
  await shot("native-chat-small");
  await page.evaluate(() => window.presence("native"));
  await page.getByText(/暂未建立原生文字连接/).waitFor();
  assert.equal(await edit.count(), 0);
});
test("原生签名、状态、按需头像和本地备注相互独立", async (t) => {
  const { page, click, shot } = await screen(t);
  const list = page.getByLabel("联系人列表");
  const modal = page.getByRole("dialog");
  const profile = {
    status: "meeting",
    signature: "下午三点后可以联系我",
    custom_avatar: true,
  };
  await page.evaluate((info) => window.presence("media", info), profile);
  await list.getByText("开会中").waitFor();
  await list.getByText("李川").click();
  await click("联系人资料");
  await modal.getByText(profile.signature).waitFor();
  await modal.getByText("部门 · 总部/研发/平台").waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "native_avatar").length,
    ),
    0,
  );
  await shot("native-profile");
  await page.evaluate(() => (window.avatarError = true));
  await click("查看头像");
  await modal.getByText("重试头像").waitFor();
  await page.evaluate(() => (window.avatarError = false));
  await click("重试头像");
  await modal.getByRole("img", { name: "李川的头像" }).waitFor();
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "native_avatar").args,
    ),
    { addr: "192.0.2.13:2425", device: "a".repeat(32) },
  );
  await page.getByLabel("备注名").fill("李工");
  await page.evaluate(
    (info) => window.presence("media", { ...info, status: "busy" }),
    profile,
  );
  await modal.getByText("忙碌").waitFor();
  assert.equal(await page.getByLabel("备注名").inputValue(), "李工");
  await click("保存资料");
  await list.getByText("李工").waitFor();
  await page.evaluate(
    (info) =>
      window.presence("media", {
        ...info,
        status: "away",
        signature: "",
        custom_avatar: false,
      }),
    profile,
  );
  await list.getByText("离开").waitFor();
  await page.setViewportSize({ width: 760, height: 510 });
  await click("联系人资料");
  await modal.getByText("离开").waitFor();
  assert.equal(await modal.getByText(profile.signature).count(), 0);
  assert.equal(await modal.getByText("查看头像").count(), 0);
  assert.equal(await page.getByLabel("备注名").inputValue(), "李工");
  assert(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("native-profile-small");
  await page.keyboard.press("Escape");
  await page.evaluate(() => window.presence("replacement"));
  await list.getByText(/离线 · 192.0.2.13/).waitFor();
  assert.equal(await list.getByText("离开").count(), 0);
});
test("同地址更换设备后保留离线名片，原设备换地址后按设备标识合并", async (t) => {
  const { page, shot } = await screen(t);
  const list = page.getByLabel("联系人列表");
  await page.evaluate(() => window.presence("native"));
  await list.getByText("李川").waitFor();
  await page.evaluate(() => window.presence("replacement"));
  await list.getByText(/离线 · 192.0.2.13/).waitFor();
  await list.getByText("王丹").waitFor();
  await page.evaluate(() => window.presence("moved"));
  await list.getByText(/仅名片 · 192.0.2.22/).waitFor();
  assert.equal(await list.getByText("李川").count(), 1);
  assert.equal(await list.locator(".person").count(), 4);
  await list.getByText("李川").click();
  await page.setViewportSize({ width: 880, height: 600 });
  await shot("native-small");
  await page.getByLabel("按分组筛选").selectOption({ label: "总部/财务" });
  await list.getByText("王丹").waitFor();
  assert.equal(await list.locator(".person").count(), 1);
});

test("部门树逐级折叠、在线筛选和离线时间，原地址备注不重复计数", async (t) => {
  const { page, click, shot } = await screen(t);
  const list = page.getByLabel("联系人列表");
  const bar = page.getByLabel("按在线状态筛选");
  await page.evaluate(() => window.presence("ready"));
  const root = list.getByTitle("总部 · 在线 1 人，共 1 人");
  const rd = list.getByTitle("总部/研发 · 在线 1 人，共 1 人");
  await rd.click();
  assert.equal(await list.getByText("李川").count(), 0);
  await root.click();
  await root.click();
  assert.equal(await list.getByText("李川").count(), 0);
  const search = page.getByLabel("搜索联系人或 IP");
  await search.fill("李川");
  await list.getByText("李川").waitFor();
  await search.clear();
  await rd.click();
  await list.getByText("李川").click();
  await click("联系人资料");
  await page.getByLabel("备注名").fill("旧地址备注");
  await click("保存资料");
  await list.getByText("旧地址备注").waitFor();
  await page.evaluate(() => window.presence("gone"));
  await list.locator(".seen-at").waitFor();
  await click("联系人资料");
  await page
    .getByRole("dialog")
    .getByText(/最近在线/)
    .waitFor();
  await page.keyboard.press("Escape");
  await page.evaluate(() => window.presence("replacement"));
  await list.getByTitle("总部 · 在线 1 人，共 2 人").waitFor();
  await page.setViewportSize({ width: 1080, height: 860 });
  await list.getByText("旧地址备注").scrollIntoViewIfNeeded();
  await shot("tree");
  await bar.getByRole("button", { name: /离线/ }).click();
  assert.equal(await list.locator(".person").count(), 1);
  await list.getByText("旧地址备注").waitFor();
  await bar.getByRole("button", { name: /在线/ }).click();
  assert.equal(await list.getByText("旧地址备注").count(), 0);
  await bar.getByRole("button", { name: /全部/ }).click();
  await page.evaluate(() => window.presence("moved"));
  await list.getByText("李川").waitFor();
  assert.equal(await list.getByText("旧地址备注").count(), 0);
  assert.equal(await list.locator(".person").count(), 4);
  await list.getByTitle("总部 · 在线 2 人，共 2 人").waitFor();
  await page.setViewportSize({ width: 760, height: 510 });
  assert(await list.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("tree-small");
  await click("查看新地址 192.0.2.22");
  await page.getByText("已收到内网通名片").waitFor();
});
test("大部门按需展开，搜索仍可直接定位第 2048 人", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    localStorage.setItem(
      "test-roster",
      JSON.stringify(
        Array.from({ length: 2048 }, (_, i) => ({
          key: "row-" + i,
          last_seen: Date.now() - i * 10000,
          peer: {
            addr:
              "192.0." + Math.floor(i / 250) + "." + ((i % 250) + 1) + ":2425",
            client: "内网通",
            user: "",
            host: "",
            charset: "Gbk",
            discovery_only: true,
            nick: "成员" + String(i + 1).padStart(4, "0"),
            group: "总部/服务部/技术支持",
          },
        })),
      ),
    );
  });
  await page.reload({ waitUntil: "networkidle" });
  await click("联系人");
  const list = page.getByLabel("联系人列表");
  await list.getByTitle("总部 · 在线 0 人，共 2048 人").waitFor();
  assert.equal(await list.locator(".person").count(), 60);
  await click("再显示 60 人");
  assert.equal(await list.locator(".person").count(), 120);
  await page.getByLabel("搜索联系人或 IP").fill("成员2048");
  await list.getByText("成员2048").click();
  assert.equal(await list.locator(".person").count(), 1);
  assert.equal(await page.getByLabel("输入消息").count(), 0);
});

test("添加联系人直达定向地址，返回保留未提交 IP，网络设置无导入入口", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  await click("添加联系人");
  const input = modal.getByLabel("通过 IP 添加联系人");
  await input.fill("192.0.2.97");
  async function noImport() {
    assert.equal(
      await modal.locator('input[type="file"], textarea').count(),
      0,
    );
    assert.doesNotMatch(await modal.innerText(), /导入|选择文件/);
  }
  await noImport();
  await click("返回网络与连接");
  await modal.getByRole("switch", { name: "广播发现" }).waitFor();
  await noImport();
  await click("定向地址");
  assert.equal(await input.inputValue(), "192.0.2.97");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "configure_network"),
    ),
    false,
  );
  await click("返回网络与连接");
  await click("高级设置");
  await modal.getByLabel("通信网卡").waitFor();
  await noImport();
  await modal.getByText("本机内网通通讯录 · 1 人").waitFor();
  assert.ok(await modal.getByLabel("清除本机内网通通讯录").isDisabled());
  await page.keyboard.press("Escape");
  await page.evaluate(() => window.presence("device"));
  await page
    .getByLabel("联系人列表")
    .getByText("192.0.2.13", { exact: true })
    .click();
  await page.getByText(/已发现内网通设备/).waitFor();
});

test("旧版离线名片和部门仍可查看，仅断开后可确认清除", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    localStorage.setItem(
      "test-roster",
      JSON.stringify([
        {
          key: "192.0.2.22:2425",
          peer: {
            addr: "192.0.2.22:2425",
            client: "内网通",
            user: "",
            host: "",
            nick: "唐宁",
            group: "总部/研发/平台",
            charset: "Gbk",
            discovery_only: true,
          },
        },
      ]),
    );
  });
  await page.reload({ waitUntil: "networkidle" });
  await click("联系人");
  const list = page.getByLabel("联系人列表");
  await list.getByText("唐宁").waitFor();
  await list.getByText(/离线 · 192.0.2.22/).waitFor();
  await list.getByTitle("总部 · 在线 0 人，共 1 人").waitFor();
  await click("设置");
  await click("网络与连接");
  const modal = page.getByRole("dialog");
  await page.setViewportSize({ width: 390, height: 680 });
  await click("高级设置");
  const clear = modal.getByRole("button", { name: "清除本机内网通通讯录" });
  await modal.getByText("本机内网通通讯录 · 1 人").waitFor();
  await modal.getByRole("button", { name: "开始发现" }).click();
  await modal.getByText("断开连接后可清除。").waitFor();
  assert.ok(await clear.isDisabled());
  await click("断开连接");
  await clear.click();
  await modal.getByText(/聊天记录、备注和手动分组会保留/).waitFor();
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await click("取消");
  const clears = () =>
    page.evaluate(
      () => window.calls.filter((c) => c.cmd === "clear_nwt").length,
    );
  assert.equal(await clears(), 0);
  await clear.click();
  await click("确认清除");
  await modal.getByText(/已清除 1 条/).waitFor();
  assert.equal(await clears(), 1);
  assert.equal(await clear.count(), 0);
  await page.setViewportSize({ width: 1080, height: 720 });
  await page.keyboard.press("Escape");
  await click("联系人");
  assert.equal(await list.getByText("唐宁").count(), 0);
});

test("原生诊断显示能力与重试，导出请求不带本机日志或联系人", async (t) => {
  const { page, click, shot } = await screen(t);
  await click("设置");
  await click("网络与连接");
  await click("网络诊断");
  const modal = page.getByRole("dialog");
  const diagnostic = modal.getByLabel("内网通原生诊断");
  await diagnostic.getByText(/已建立原生连接/).waitFor();
  assert.equal(
    await diagnostic
      .locator("dd")
      .allTextContents()
      .then((v) => v.join(",")),
    "1,1,1,1,0,1",
  );
  assert.equal(
    await diagnostic.getByRole("button", { name: "开始记录命令号" }).count(),
    0,
  );
  await click("原生命令记录");
  await click("开始记录命令号");
  await diagnostic.getByText("接收 · 9876 · 未识别").waitFor();
  await click("停止并清空");
  await diagnostic
    .getByLabel("原生命令", { exact: true })
    .waitFor({ state: "detached" });
  await diagnostic.locator(".diagnostic-events summary").click();
  await diagnostic.getByText("原生会话断开").waitFor();
  await shot("diagnostics");
  await page.evaluate(() => (window.cancelSave = true));
  await click("导出脱敏报告");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "export_diagnostics"),
  );
  assert.equal(await diagnostic.getByText("脱敏报告已保存").count(), 0);
  await page.evaluate(() => (window.cancelSave = false));
  await click("导出脱敏报告");
  await diagnostic.getByText("脱敏报告已保存").waitFor();
  const args = await page.evaluate(() =>
    window.calls
      .filter((c) => c.cmd === "export_diagnostics")
      .map((c) => c.args),
  );
  assert.deepEqual(args, [{}, {}]);
  await page.evaluate(() => (window.portBusy = true));
  await click("返回网络与连接");
  await click("定向地址");
  await click("返回网络与连接");
  await click("网络诊断");
  await diagnostic.getByText(/约 8 秒后重试/).waitFor();
  await page.setViewportSize({ width: 760, height: 510 });
  assert(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("diagnostics-retry");
  await page.evaluate(() => (window.portBusy = false));
  await diagnostic.getByText(/已建立原生连接/).waitFor({ timeout: 7000 });
});

test("原生群邀请要确认，等待群主期间禁发并可重试同步", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.presence("media", {
      groups: true,
      status: "available",
      signature: "",
      custom_avatar: false,
    });
    window.invite(true);
  });
  await click("群聊");
  await page.getByText("绘图小组").click();
  await click("查看邀请");
  await click("接受邀请");
  await page.getByText("等待群主上线并同步成员名单").waitFor();
  assert.equal(await page.getByLabel("输入消息").count(), 0);
  await click("查看群成员");
  await click("重新同步成员");
  await page.getByLabel("输入消息").waitFor();
  await click("群成员与管理");
  await click("退出群聊");
  await click("确认退出群聊");
  await page.locator(".offline-panel").getByText("已退出").waitFor();
});

test("同一群邀请 uTalk 和内网通，能力丢失时禁止提交并保留选择", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.presence(
      "media",
      {
        groups: true,
        status: "available",
        signature: "",
        custom_avatar: false,
      },
      "c".repeat(32),
    );
  });
  await click("群聊");
  await click("创建群聊");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("群名称").fill("跨客户端项目组");
  await dialog.getByText("林清").click();
  await dialog.getByText("李川").click();
  await dialog
    .getByRole("alert")
    .filter({ hasText: "暂不支持互通群" })
    .waitFor();
  assert.ok(await dialog.getByRole("button", { name: "下一步" }).isDisabled());
  await page.evaluate(() => window.groupChannel(true));
  await click("下一步");
  await dialog.getByText(/内网通互通群.*未加密/).waitFor();
  await page.evaluate(() => window.groupChannel(false));
  await dialog
    .getByRole("alert")
    .filter({ hasText: "暂不支持互通群" })
    .waitFor();
  assert.ok(
    await dialog.getByRole("button", { name: "创建并邀请" }).isDisabled(),
  );
  await page.evaluate(() => window.groupChannel(true));
  await click("创建并邀请");
  await dialog.waitFor({ state: "hidden" });
  const edits = await page.evaluate(() =>
    window.calls.filter((c) => c.cmd === "edit_room").map((c) => c.args.edit),
  );
  assert.equal(edits.length, 1);
  assert.match(edits[0].id, /^nwt:[0-9a-f]{32}$/);
  assert.deepEqual(edits[0].members, ["a".repeat(32), "c".repeat(32)]);
  await click("群成员与管理");
  await dialog.getByText(/3 人在线/).waitFor();
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await click("选择文件");
  await click("发送");
  await dialog.getByText("发送文件", { exact: true }).waitFor();
  assert.equal(await dialog.getByLabel(/可靠传输/).count(), 0);
  await click("确认发送");
  await dialog.waitFor({ state: "hidden" });
  const draft = await page.evaluate(
    () =>
      window.calls.filter((c) => c.cmd === "send_composition").at(-1).args
        .draft,
  );
  assert.equal(draft.parts[0].kind, "file");
  await page.evaluate(() => {
    window.groupChannel(false);
    window.roomFile(false, true);
  });
  await page.locator('.line[data-id="124"]').getByText("已发送 0/1").click();
  await dialog.getByRole("button", { name: "重试", exact: true }).waitFor();
  assert.equal(await dialog.getByText("单聊补发").count(), 0);
});

test("统一建群只列出有群聊能力的设备，选择内网通成员后自动使用原生群", async (t) => {
  const { page, click, shot, menu, edit } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await click("群聊");
  await click("创建群聊");
  const dialog = page.getByRole("dialog");
  await dialog.getByText("林清").waitFor();
  assert.equal(await dialog.getByText("李川").count(), 0);
  assert.equal(
    await dialog.getByRole("group", { name: "群聊协议" }).count(),
    0,
  );
  await page.evaluate(() =>
    window.presence(
      "media",
      {
        groups: true,
        status: "available",
        signature: "",
        custom_avatar: false,
      },
      "c".repeat(32),
    ),
  );
  await dialog.getByText("李川").click();
  await dialog.getByLabel("群名称").fill("内网研发小组");
  await dialog.getByLabel("群公告").fill("周四 14 点开会，请带上测试结果。");
  await shot("native-group-create");
  await page.setViewportSize({ width: 390, height: 680 });
  assert(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("native-group-small");
  await page.setViewportSize({ width: 1080, height: 720 });
  await click("下一步");
  await click("创建并邀请");
  await edit.fill("收到，周四见。");
  await click("发送");
  const create = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "edit_room").args.edit,
  );
  assert.match(create.id, /^nwt:[0-9a-f]{32}$/);
  assert.deepEqual(create.members, ["c".repeat(32)]);
  await page.getByText("已发送 1/1").click();
  await dialog.getByText(/原生群文字无送达回执/).waitFor();
  await page.keyboard.press("Escape");
  await menu(11);
  await page.getByRole("menuitem", { name: "撤回" }).click();
  await dialog.getByText(/部分客户端无法确认撤回结果/).waitFor();
  await shot("native-recall");
  await click("确认撤回");
  await page.locator('.line[data-id="11"]').getByText(/撤回/).waitFor();
  await page.evaluate(() => window.roomFile());
  const fileLine = page.locator('.line[data-id="12"]');
  await fileLine.getByText("已发送 1/1").click();
  await dialog.getByText(/平均 512 KB\/s · 从头重传，沿用 0 B/).waitFor();
  await page.keyboard.press("Escape");
  await menu(12);
  await page.getByRole("menuitem", { name: "撤回" }).click();
  await dialog.getByText(/对方已保存的文件和离线副本仍会保留/).waitFor();
  await shot("native-file-recall");
  await click("确认撤回");
  await fileLine.getByText(/撤回/).waitFor();
  assert.equal(await fileLine.getByText("评审附件.bin").count(), 0);
  await page.getByRole("button", { name: "截图", exact: true }).waitFor();
  await shot("native-group-chat");
  await edit.fill("@李");
  await page.getByRole("option", { name: "@李川" }).waitFor();
  await shot("mentions");
  await edit.press("Enter");
  assert.match(await edit.innerText(), /@李川/);
  await page.keyboard.insertText(" 请看");
  await pasteImages(edit, 1);
  await page.getByAltText("待发送图片").waitFor();
  await page.keyboard.insertText("a@李川 不能误识别");
  await click("发送");
  await dialog.getByText(/合成群图文/).waitFor();
  await click("确认发送");
  await dialog.waitFor({ state: "hidden" });
  const mixed = await page.evaluate(
    () =>
      window.calls.filter((c) => c.cmd === "send_composition").at(-1).args
        .draft,
  );
  assert.equal(mixed.room.id, create.id);
  assert.deepEqual(
    mixed.parts.map((p) => p.kind),
    ["text", "image", "text"],
  );
  assert.equal(mixed.parts[0].mentions.length, 1);
  assert.equal(mixed.parts[2].mentions.length, 0);
  await click("提及成员");
  await dialog.getByLabel("搜索群成员").fill("李川");
  await dialog.getByText("@李川").click();
  assert.match(await edit.innerText().then((s) => s.trimEnd()), /@李川/);
  await edit.fill("");
  for (const [label, token] of [
    ["选择文件", "picked"],
    ["选择文件夹", "folder-token"],
  ]) {
    await edit.fill("附件说明 " + token);
    await edit.press("End");
    await click(label);
    await click("发送");
    const direct = dialog.getByLabel(/可靠传输/);
    const remember = dialog.getByLabel("记住本群发送方式");
    if (token === "picked") {
      await dialog.getByText(/离线成员不会自动补发/).waitFor();
      assert.equal(await direct.isChecked(), false);
      await direct.check();
      await remember.check();
    } else {
      assert.equal(await direct.isChecked(), true);
      assert.equal(await remember.isChecked(), true);
      await remember.uncheck();
      await shot("native-group-folder");
    }
    await dialog.getByText(/成员在单聊接收/).waitFor();
    const auto = dialog.getByLabel(/仅本次，24 小时/);
    assert.equal(await auto.isChecked(), false);
    if (token === "picked") await auto.check();
    await click("确认发送");
    await dialog.waitFor({ state: "hidden" });
    const args = await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "send_composition").at(-1).args
          .draft,
    );
    assert.equal(args.parts[0].text, "附件说明 " + token);
    assert.equal(args.parts[1].kind, "memberFile");
    assert.equal(args.parts[1].automatic, token === "picked");
    assert.equal(args.room.id, create.id);
    assert.equal(args.room.version, create.version + 1);
    assert.deepEqual(
      args.parts.slice(1).map((p) => p.token),
      [token],
    );
  }
  await click("选择文件");
  await click("发送");
  assert.equal(await dialog.getByLabel(/可靠传输/).isChecked(), false);
  await click("确认发送");
  await dialog.waitFor({ state: "hidden" });
  assert.equal(
    await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "send_composition").at(-1).args
          .draft.parts[0].kind,
    ),
    "file",
  );
  await page.evaluate(() => window.roomFile(true));
  const memberLine = page.locator('.line[data-id="123"]');
  await memberLine.getByText("逐人发送 · 单聊接收").waitFor();
  await memberLine.getByText("已发送 0/1").click();
  await dialog.getByText(/请对方选择「续传」/).waitFor();
  await dialog.getByText(/自动补发，有效至/).waitFor();
  await click("批量重试未完成成员（1）");
  await dialog.getByText("已重新邀请 1 人").waitFor();
  await click("取消补发");
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "cancel_group_job").args,
    ),
    { uid: "member-task", recipient: "member-task" },
  );
  await click("重试");
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "retry_group_file").args,
    ),
    {
      uid: "member-task",
      recipient: "member-task",
    },
  );
  await page.keyboard.press("Escape");
  await menu(123);
  assert.equal(await page.getByRole("menuitem", { name: "撤回" }).count(), 0);
  await page.keyboard.press("Escape");
  await page.evaluate(() => window.roomFile(false, true));
  await page.locator('.line[data-id="124"]').getByText("已发送 0/1").click();
  await click("单聊补发");
  await dialog.getByText(/原群卡片的残片无法沿用/).waitFor();
  await click("返回");
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "retry_group_file").length,
    ),
    1,
  );
  await click("单聊补发");
  await click("确认单聊补发");
  assert.deepEqual(
    await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "retry_group_file").at(-1).args,
    ),
    {
      uid: "group-id",
      recipient: "failed-recipient",
      toDirect: true,
    },
  );
  await page.keyboard.press("Escape");
  await click("群成员与管理");
  await dialog.getByText(/2 人在线/).waitFor();
  await shot("native-group-panel");
  const search = dialog.getByLabel("搜索群成员");
  await search.fill("没有这个人");
  await dialog.getByText("没有匹配的群成员").waitFor();
  await search.fill("CCCCCC");
  await dialog.getByText("李川", { exact: true }).waitFor();
  assert.equal(await dialog.locator(".room-row").count(), 1);
  await click("分别发送文件");
  await dialog.getByText(/分别发送到单聊/).waitFor();
  await dialog.getByText("收件人 1 / 32").waitFor();
  assert.equal(await dialog.getByText("陈松").count(), 0);
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "send_batch").length,
    ),
    0,
  );
});

test("仅内网通原生模式显示实际服务端口，可建原生群且保留原生单聊", async (t) => {
  const { page, click, shot } = await screen(t);
  await click("设置");
  await click("网络与连接");
  await click("高级设置");
  const modal = page.getByRole("dialog");
  await modal.getByLabel("通信网卡").waitFor();
  const protocols = modal.getByRole("radiogroup", { name: "通信协议" });
  const radio = (name) => protocols.getByRole("radio", { name, exact: true });
  const modes = ["兼容模式", "仅内网通", "关闭内网通"];
  assert.ok(await radio("兼容模式").isChecked());
  for (const name of modes) assert.ok(await radio(name).isDisabled());
  await modal.getByRole("button", { name: "断开连接" }).click();
  await modal.getByRole("button", { name: "开始发现" }).waitFor();
  for (const name of modes) assert.ok(await radio(name).isEnabled());
  await radio("仅内网通").click();
  await modal.getByText("已保存", { exact: true }).waitFor();
  assert.ok(await radio("仅内网通").isChecked());
  const { nwt, nativeOnly } = await savedNetworkPrefs(page);
  assert.deepEqual([nwt, nativeOnly], [true, true]);
  await modal.getByText(/2425 已停用/).waitFor();
  await shot("native-mode");
  await modal.getByRole("button", { name: "开始发现" }).click();
  await modal.getByText("仅内网通原生", { exact: true }).waitFor();
  for (const name of modes) assert.ok(await radio(name).isDisabled());
  await page.evaluate(() => window.presence("media"));
  await click("返回网络与连接");
  await click("网络诊断");
  await modal.getByText(/不监听 UDP \/ TCP 2425/).waitFor();
  await modal.getByText("连接日志", { exact: true }).click();
  await modal.getByText(/192\.0\.2\.13:9012.*原生图文与文件已连接/).waitFor();
  await shot("native-ports");
  await page.setViewportSize({ width: 390, height: 680 });
  assert(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("native-ports-small");
  await page.setViewportSize({ width: 1080, height: 720 });
  await page.keyboard.press("Escape");
  await click("群聊");
  await click("创建群聊");
  await modal.getByText(/内网通互通群.*未加密/).waitFor();
  assert.equal(
    await modal.getByRole("button", { name: "uTalk 群" }).count(),
    0,
  );
  await click("取消");
  await click("联系人");
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByLabel("输入消息").waitFor();
  await page.getByText(/192.0.2.13:9012/).waitFor();
});
test("个人资料在线一次保存头像、签名、状态和部门，切换分类保持资料与连接", async (t) => {
  const { page, click, shot } = await screen(t);
  const modal = page.getByRole("dialog");
  await click("设置");
  const nick = modal.getByLabel("显示昵称");
  const department = modal.getByLabel("我的部门");
  const signature = modal.getByLabel("个性签名");
  const status = modal.getByLabel("我的在线状态");
  const avatarInput = modal.getByLabel("更换头像");
  const save = modal.getByRole("button", { name: "保存", exact: true });
  const saved = modal.getByText("资料已保存", { exact: true });
  await department.waitFor();
  await signature.waitFor();
  assert.equal(await save.count(), 1);
  assert.equal(
    await modal.getByRole("button", { name: "保存名片" }).count(),
    0,
  );
  assert.ok(await nick.isDisabled());
  const png = await page.evaluate(() => {
    const c = document.createElement("canvas");
    c.width = 256;
    c.height = 164;
    const context = c.getContext("2d");
    context.fillStyle = "#0b766e";
    context.fillRect(0, 0, c.width, c.height);
    context.fillStyle = "white";
    context.font = "bold 80px sans-serif";
    context.fillText("林", 88, 112);
    return c.toDataURL().split(",")[1];
  });
  await avatarInput.setInputFiles({
    name: "card.png",
    mimeType: "image/png",
    buffer: Buffer.from(png, "base64"),
  });
  const avatar = modal.getByAltText("我的头像");
  await avatar.waitFor();
  await avatar.evaluate((img) => img.decode());
  assert.deepEqual(
    await avatar.evaluate((img) => [img.naturalWidth, img.naturalHeight]),
    [160, 160],
  );
  const preview = await avatar.getAttribute("src");
  await signature.fill("正在测试名片");
  await status.selectOption("2");
  await department.fill("总部 / 研发 / 平台");
  const writes = () =>
    page.evaluate(() =>
      window.calls
        .filter(
          (c) =>
            c.cmd === "configure_network" ||
            (c.cmd === "own_card" && c.args.card),
        )
        .map((c) => c.cmd)
        .sort(),
    );
  assert.deepEqual(await writes(), []);
  await save.click();
  await saved.waitFor();
  assert.deepEqual(await writes(), ["configure_network", "own_card"]);
  assert.deepEqual(await page.evaluate(() => window.ownCard), {
    signature: "正在测试名片",
    status: 2,
    avatar: preview.split(",")[1],
  });
  assert.equal(await department.inputValue(), "总部/研发/平台");
  assert.ok(await nick.isDisabled());
  await page.locator(".self-avatar img").waitFor();
  await shot("native-card");
  await click("网络与连接");
  await click("网络诊断");
  await modal
    .getByText(/127\.0\.0\.1:2425/)
    .first()
    .waitFor();
  await click("返回网络与连接");
  await click("高级设置");
  const off = modal.getByRole("radio", { name: "关闭内网通", exact: true });
  assert.ok(await off.isDisabled());
  for (const field of [department, signature, status, avatarInput]) {
    assert.equal(await field.count(), 0);
  }
  assert.equal(await modal.getByText("我的内网通名片").count(), 0);
  await click("个人资料");
  await avatar.waitFor();
  assert.equal(await avatar.getAttribute("src"), preview);
  assert.equal(await department.inputValue(), "总部/研发/平台");
  assert.equal(await signature.inputValue(), "正在测试名片");
  assert.equal(await status.inputValue(), "2");
  assert.ok(await nick.isDisabled());
  await click("移除头像");
  assert.equal(await avatar.count(), 0);
  assert.equal(await saved.count(), 0);
  await page.locator(".self-avatar img").waitFor();
  await save.click();
  await saved.waitFor();
  assert.equal(await page.evaluate(() => window.ownCard.avatar), null);
  assert.equal(await page.locator(".self-avatar img").count(), 0);
  await click("网络与连接");
  await click("高级设置");
  assert.ok(await off.isDisabled());
  await modal.getByRole("button", { name: "断开连接" }).click();
  await off.click();
  await modal.getByText("已保存", { exact: true }).waitFor();
  assert.ok(await off.isChecked());
  const prefs = await savedNetworkPrefs(page);
  assert.equal(prefs.nwt, false);
  assert.equal(prefs.nativeOnly, false);
  assert.equal(prefs.department, "总部/研发/平台");
  assert.equal(prefs.broadcast, true);
  await shot("network");
  await modal.getByRole("radio", { name: "兼容模式", exact: true }).click();
  await modal.getByText("已保存", { exact: true }).waitFor();
  assert.deepEqual(await savedNetworkPrefs(page), {
    ...prefs,
    nwt: true,
    nativeOnly: false,
  });
});

test("个人资料只重试未保存的字段，切换分类保留输入和最新网络选项", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  const department = modal.getByLabel("我的部门");
  const signature = modal.getByLabel("个性签名");
  const configs = () =>
    page.evaluate(() =>
      window.calls
        .filter((c) => c.cmd === "configure_network")
        .map((c) => c.args.prefs),
    );
  await click("设置");
  await department.fill("总部 / 测试");
  await signature.fill("下午开会");
  await click("网络与连接");
  await modal.getByRole("switch", { name: "广播发现" }).click();
  await modal.getByText("已保存", { exact: true }).waitFor();
  await click("个人资料");
  assert.equal(await department.inputValue(), "总部 / 测试");
  assert.equal(await signature.inputValue(), "下午开会");
  await page.evaluate(() => {
    window.cardSaveError = "名片保存失败";
  });
  await click("保存");
  await modal
    .getByRole("alert")
    .filter({ hasText: "部门已保存。名片保存失败" })
    .waitFor();
  assert.equal(await signature.inputValue(), "下午开会");
  assert.deepEqual(
    (await configs()).map((p) => [p.department, p.broadcast]),
    [
      ["", false],
      ["总部/测试", false],
    ],
  );
  await page.evaluate(() => {
    window.cardSaveError = "";
  });
  await click("保存");
  await modal.getByText("资料已保存", { exact: true }).waitFor();
  assert.equal((await configs()).length, 2);
  assert.equal(await department.inputValue(), "总部/测试");
  assert.equal(await page.evaluate(() => window.ownCard.signature), "下午开会");
  assert.ok(
    await modal.getByRole("button", { name: "保存", exact: true }).isDisabled(),
  );
});

test("个人资料重新连接后仍保留未保存昵称，在线可单独保存签名", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  const nick = modal.getByLabel("显示昵称");
  await click("设置");
  await click("断开连接");
  await nick.fill("新昵称");
  await click("网络与连接");
  await modal.getByRole("button", { name: "开始发现" }).click();
  await modal.getByRole("button", { name: "断开连接" }).waitFor();
  await click("个人资料");
  await modal.getByText(/昵称待保存/).waitFor();
  assert.equal(await nick.inputValue(), "DESKTOP-UT01");
  await modal.getByLabel("个性签名").fill("保持在线");
  await click("保存");
  await modal.getByText("其他资料已保存").waitFor();
  assert.equal(
    await page.evaluate(() => localStorage.getItem("utalk.nick")),
    null,
  );
  await modal.getByRole("button", { name: "断开连接" }).click();
  await modal
    .getByRole("textbox", { name: "显示昵称", disabled: false })
    .waitFor();
  assert.equal(await nick.inputValue(), "新昵称");
  await click("保存");
  await modal.getByText("资料已保存", { exact: true }).waitFor();
  assert.equal(
    await page.evaluate(() => localStorage.getItem("utalk.nick")),
    "新昵称",
  );
  assert.equal(
    await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "own_card" && c.args.card).length,
    ),
    1,
  );
});

test("昵称默认跟随设备名称，保留自定义值，恢复默认后自动上线使用新设备名", async (t) => {
  const { page, click, shot } = await screen(t);
  const dialog = page.getByRole("dialog");
  const nick = dialog.getByLabel("显示昵称");
  const sentName = () =>
    page.evaluate(
      () => window.calls.find((c) => c.cmd === "connect")?.args.nick,
    );
  assert.equal(await sentName(), "DESKTOP-UT01");
  await click("设置");
  assert.equal(await nick.inputValue(), "DESKTOP-UT01");
  assert(await nick.isDisabled());
  await click("断开连接");
  await nick.fill("前台小吴");
  await dialog.getByLabel("我的部门").fill("行政部");
  await dialog.getByLabel("个性签名").fill("接待来访");
  await click("保存");
  await dialog.getByText("资料已保存", { exact: true }).waitFor();
  assert.equal(await nick.inputValue(), "前台小吴");
  assert.equal(await page.evaluate(() => window.ownCard.signature), "接待来访");
  assert.equal(
    await page.evaluate(
      () =>
        window.calls.find((c) => c.cmd === "configure_network").args.prefs
          .department,
    ),
    "行政部",
  );
  await page.evaluate(() => {
    localStorage.setItem("test-device", "前台-PC02");
    localStorage.setItem("test-autostart", "yes");
  });
  await page.reload({ waitUntil: "networkidle" });
  assert.equal(await sentName(), "前台小吴");
  await click("设置");
  await click("断开连接");
  await dialog
    .getByRole("textbox", { name: "显示昵称", disabled: false })
    .waitFor();
  assert.equal(await nick.inputValue(), "前台小吴");
  await shot("nickname-reset");
  await click("使用设备名称");
  assert.equal(await nick.inputValue(), "前台-PC02");
  await click("保存");
  await dialog.getByText("资料已保存", { exact: true }).waitFor();
  assert.equal(
    await page.evaluate(() => localStorage.getItem("utalk.nick")),
    null,
  );
  await page.evaluate(() => localStorage.setItem("test-device", "OFFICE-PC03"));
  await page.reload({ waitUntil: "networkidle" });
  assert.equal(await sentName(), "OFFICE-PC03");
  await page.locator("aside .profile").getByText("OFFICE-PC03").waitFor();
  await click("设置");
  await dialog.getByText("当前昵称跟随设备名称").waitFor();
  await shot("nickname");
  await page.setViewportSize({ width: 390, height: 680 });
  assert(await dialog.evaluate((e) => e.scrollWidth <= e.clientWidth + 1));
  await shot("nickname-small");
});

test("内网通推广默认折叠，原文可展开，复制、引用和最近会话只显示正文", async (t) => {
  const { page, click, menu, entry, shot } = await screen(t);
  const raw =
    "1--我在用内网通，比飞鸽改进了很多，你看看。http://www.51nwt.com/feige.htm";
  await page.getByText("陈松", { exact: true }).first().click();
  await page.locator('.line[data-id="6"]').waitFor();
  await page.evaluate((raw) => window.receiveNwt(raw), raw);
  const row = page.locator('.line[data-id="77"]');
  const bubble = row.locator(".bubble");
  await row.getByRole("button", { name: "查看原文" }).waitFor();
  assert.equal(await bubble.textContent(), "1");
  assert.equal(await page.getByText(/51nwt/).count(), 0);
  await shot("folded");
  await click("查看原文");
  assert.equal(await bubble.textContent(), raw);
  await shot("original");
  await click("收起原文");
  assert.equal(await bubble.textContent(), "1");
  await menu(77);
  await entry("复制");
  assert.equal(await page.evaluate(() => window.copied), "1");
  await click("会话");
  const recent = page.getByLabel("最近会话");
  await recent.getByText("陈松").waitFor();
  assert.equal(
    await recent.locator(".person small").filter({ hasText: /^1$/ }).count(),
    1,
  );
  assert.equal(await recent.getByText(/51nwt/).count(), 0);
  await menu(77);
  await entry("引用");
  assert.match(await page.locator(".reply-draft").innerText(), /1/);
  assert.doesNotMatch(await page.locator(".reply-draft").innerText(), /51nwt/);
  await page.setViewportSize({ width: 390, height: 680 });
  await click("查看原文");
  assert(await row.evaluate((e) => e.scrollWidth <= e.clientWidth + 1));
  await shot("original-small");
});

test("拖动分栏、置顶排序与搜索结果跳转", async (t) => {
  const { page, click, shot } = await screen(t);
  const divider = page.getByRole("separator", { name: "调整列表宽度" });
  const box = await divider.boundingBox();
  await page.mouse.move(box.x + 4, 280);
  await page.mouse.down();
  await page.mouse.move(box.x + 54, 280, { steps: 3 });
  await page.mouse.up();
  assert.equal(await page.locator("aside").evaluate((e) => e.offsetWidth), 336);
  await divider.press("ArrowLeft");
  assert.equal(await page.locator("aside").evaluate((e) => e.offsetWidth), 324);
  await divider.press("Enter");
  await click("搜索聊天记录");
  const query = page.getByLabel("查找当前会话");
  await query.fill("排期");
  await click("下个搜索结果");
  await page.locator('.line[data-match="true"]').waitFor();
  const first = await page
    .locator('.line[data-match="true"]')
    .getAttribute("data-id");
  await query.press("Enter");
  assert.notEqual(
    await page.locator('.line[data-match="true"]').getAttribute("data-id"),
    first,
  );
  await click("关闭搜索");
  for (const name of ["陈松", "林清"]) {
    await page.getByLabel("联系人列表").getByText(name).click();
    await click("联系人资料");
    await click("置顶会话");
    await click("保存资料");
    await page.getByRole("dialog").waitFor({ state: "hidden" });
  }
  await click("会话");
  const rows = page.getByLabel("最近会话").locator(".person");
  await rows.nth(1).waitFor();
  const initial = await rows.locator("strong").allTextContents();
  const a = await rows.first().boundingBox(),
    b = await rows.nth(1).boundingBox();
  await page.mouse.move(a.x + 35, a.y + 25);
  await page.mouse.down();
  await page.mouse.move(b.x + 35, b.y + 25, { steps: 8 });
  await page.mouse.up();
  assert.deepEqual(await rows.locator("strong").allTextContents(), [
    initial[1],
    initial[0],
  ]);
  assert.equal(await page.locator('[data-drop="true"]').count(), 0);
  await shot("recent");
  await rows.first().press("Alt+ArrowDown");
  assert.deepEqual(await rows.locator("strong").allTextContents(), initial);
});
test("统一设置六个分类和 MCP 子页共用固定布局，窄屏下只滚动内容", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.mcp.clients = [
      { id: "saved", name: "测试客户端", keys: ["a"], days: 7, roots: [] },
    ];
  });
  await click("设置");
  const dialog = page.getByRole("dialog");
  const menu = dialog.getByRole("group", { name: "设置分类" });
  const content = dialog.locator(".preferences-content");
  const button = (name) => dialog.getByRole("button", { name, exact: true });
  const close = button("关闭");
  const pages = [
    ["个人资料", dialog.getByLabel("显示昵称")],
    ["外观与聊天", button("恢复默认外观")],
    ["桌面与文件", dialog.getByText("文件接收目录")],
    ["网络与连接", dialog.getByRole("switch", { name: "广播发现" })],
    ["安全与隐私", button("隐私")],
    ["AI 与 MCP", button("新增客户端")],
  ];
  const labels = pages.map(([label]) => label);
  await menu.waitFor();
  await dialog.evaluate(async (el) => {
    await Promise.all(
      el.getAnimations().map((animation) => animation.finished),
    );
  });
  async function frame(label) {
    const selected = menu.getByRole("button", { pressed: true });
    assert.deepEqual(await selected.allTextContents(), [label]);
    assert.deepEqual(await menu.getByRole("button").allTextContents(), labels);
    assert.ok(
      await dialog.evaluate((el) => {
        const box = el.getBoundingClientRect();
        return (
          box.left >= 0 &&
          box.right <= innerWidth &&
          box.top >= 0 &&
          box.bottom <= innerHeight &&
          el.scrollHeight <= el.clientHeight + 1 &&
          [
            el,
            ...el.querySelectorAll(".preferences-menu, .preferences-content"),
          ].every((part) => part.scrollWidth <= part.clientWidth + 1)
        );
      }),
      label + " 超出窗口",
    );
    return Promise.all(
      [dialog, menu, content, close].map((el) => el.boundingBox()),
    );
  }
  for (const [width, height, colorScheme] of [
    [1080, 720, "light"],
    [760, 510, "dark"],
    [360, 640, "light"],
    [360, 640, "dark"],
  ]) {
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ colorScheme });
    await page
      .locator(colorScheme === "dark" ? "html.dark" : "html:not(.dark)")
      .waitFor();
    let base;
    async function check(label, ready) {
      await ready.waitFor();
      assert.equal(await content.evaluate((el) => el.scrollTop), 0, label);
      const bounds = await frame(label);
      base ??= bounds;
      assert.deepEqual(bounds, base, label + " 布局变化");
    }
    for (const [label, ready] of pages) {
      await menu.getByRole("button", { name: label }).click();
      await check(label, ready);
      if (label === "网络与连接" && width === 1080)
        assert.ok(
          await content.evaluate(
            (el) => el.scrollHeight <= el.clientHeight + 1,
          ),
        );
      if (label === "AI 与 MCP") {
        for (const action of ["新增客户端", "编辑授权"]) {
          await click(action);
          await check(label, dialog.getByLabel("客户端名称"));
          const back = button("返回 MCP 设置");
          const before = await back.boundingBox();
          await click("自定义");
          await dialog.locator(".mcp-tools summary").click();
          const offset = await content.evaluate((el) => {
            el.scrollTo({ top: el.scrollHeight, behavior: "instant" });
            return el.scrollTop;
          });
          assert.ok(offset > 0);
          assert.deepEqual(await frame(label), base);
          assert.deepEqual(await back.boundingBox(), before);
          await back.click();
          await check(label, ready);
        }
      }
      if (["网络与连接", "安全与隐私", "AI 与 MCP"].includes(label)) {
        await click("返回设置");
        await check(...pages[2]);
      }
    }
  }
  await close.click();
  await dialog.waitFor({ state: "hidden" });
});

test("外观主题跟随系统、字号与密度重启后保留", async (t) => {
  const { page, click, shot, edit } = await screen(t);
  await page.emulateMedia({ colorScheme: "light" });
  await click("个人设置");
  await click("外观与聊天");
  const dialog = page.getByRole("dialog");
  await dialog
    .getByRole("button", { name: "跟随系统", pressed: true })
    .waitFor();
  await page.emulateMedia({ colorScheme: "dark" });
  await page.locator("html.dark").waitFor();
  await click("深色");
  await page.emulateMedia({ colorScheme: "light" });
  await click("18 px");
  await click("紧凑");
  await shot("theme");
  await click("桌面与文件");
  await dialog.getByText("文件接收目录").waitFor();
  assert.equal(
    await dialog.getByRole("button", { name: /断点管理|临时文件/ }).count(),
    0,
  );
  await shot("desktop");
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await edit.fill("收到，周五下午发。");
  await shot("dark");
  await page.reload({ waitUntil: "networkidle" });
  assert.equal(
    await page.locator('html.dark[data-density="compact"]').count(),
    1,
  );
  await click("开始发现");
  await page.getByText("林清", { exact: true }).first().click();
  await edit.waitFor();
  assert.equal(
    await page
      .locator(".bubble")
      .first()
      .evaluate((e) => getComputedStyle(e).fontSize),
    "18px",
  );
  await page.setViewportSize({ width: 760, height: 510 });
  await shot("dark760");
  await click("文件传输");
  await dialog.getByText("文件传输中心", { exact: true }).waitFor();
  await shot("dark-transfers");
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await click("设置");
  await click("外观与聊天");
  await page.setViewportSize({ width: 390, height: 680 });
  await shot("theme-narrow");
  assert(
    await dialog.evaluate((e) =>
      [
        e,
        ...e.querySelectorAll(".preferences-content,.preferences-menu"),
      ].every((x) => x.scrollWidth <= x.clientWidth + 1),
    ),
  );
  await click("恢复默认外观");
  await page
    .locator('html[data-theme="system"][data-density="standard"]:not(.dark)')
    .waitFor();
});

test("高 DPI 下的会话栏、快捷操作和窄窗口", async (t) => {
  const { page, click, shot, edit } = await screen(t, 1.5);
  await click("会话");
  await edit.fill("文档收到了，我整理一下。");
  await shot("scaled");
  await page.setViewportSize({ width: 760, height: 510 });
  const divider = page.getByRole("separator", { name: "调整列表宽度" });
  await divider.press("End");
  assert.equal(await page.evaluate(() => window.devicePixelRatio), 1.5);
  await page.locator('.line[data-id="4"]').hover();
  await shot("scaled-min");
  const overflow = await page.evaluate(() =>
    [
      "aside",
      "main",
      ".conversation",
      ".messages",
      ".composer",
      ".compose-toolbar",
    ].flatMap((selector) => {
      const { clientWidth, scrollWidth } = document.querySelector(selector);
      return scrollWidth > clientWidth + 1
        ? [{ selector, clientWidth, scrollWidth }]
        : [];
    }),
  );
  assert.deepEqual(overflow, []);
});

test("离线附件按令牌自动排队，保留草稿并在原会话中取消", async (t) => {
  const { page, click, shot, edit } = await screen(t);
  await page.evaluate(() => window.presence("ready"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.evaluate(() => window.presence("gone"));
  await offlineComposer(page);
  await edit.fill("请查看附件");
  await click("选择文件");
  await click("添加文件夹");
  const preview = page.getByLabel("待确认附件");
  await preview.getByText("设计素材").waitFor();
  await preview.getByText("下周排期.xlsx").waitFor();
  const dialog = page.getByRole("dialog");
  await dialog.getByText(/24 小时/).waitFor();
  assert.equal(await dialog.locator("textarea,select").count(), 0);
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "enqueue_files"),
    ),
    false,
  );
  await shot("pending-preview");
  await click("确认发送");
  const rows = page.locator(".queued-line");
  await rows.getByText("下周排期.xlsx").waitFor();
  await rows.getByText("设计素材").waitFor();
  assert.equal(await rows.getByText("等待上线").count(), 2);
  const [call] = await page.evaluate(() =>
    window.calls.filter((c) => c.cmd === "enqueue_files"),
  );
  assert.deepEqual(call.args.tokens, ["file-id", "tree-id"]);
  assert.deepEqual(call.args.schedule, { manual: false, ttl: 86400 });
  assert.equal(call.args.key, "new-contact");
  assert.equal(call.args.peer.nwt_uid, "a".repeat(32));
  assert.equal((await edit.innerText()).trim(), "请查看附件");
  assert.equal(await page.getByRole("button", { name: "立即发送" }).count(), 0);
  await click("发送");
  await rows.getByText("请查看附件").waitFor();
  await click("文件传输");
  await dialog.getByText("设计素材", { exact: true }).waitFor();
  assert.equal(
    await dialog.getByRole("button", { name: "待发送中心" }).count(),
    0,
  );
  assert.equal(await dialog.getByText("请查看附件").count(), 0);
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await click("会话设置");
  await page.getByRole("menuitem", { name: "待发送消息" }).click();
  const list = page.getByLabel("待发送列表");
  await list.getByText("设计素材").waitFor();
  assert.equal(await dialog.getByLabel("搜索待发送").count(), 0);
  assert.equal(await list.locator("li").count(), 3);
  const file = list.getByRole("listitem").filter({ hasText: "下周排期.xlsx" });
  await file.getByRole("button", { name: "取消待发送" }).click();
  await file.waitFor({ state: "detached" });
  assert.equal(await list.locator("li").count(), 2);
  await page.setViewportSize({ width: 390, height: 660 });
  await shot("outbox-narrow");
  assert(
    await page
      .locator(".outbox-dialog")
      .evaluate((e) => e.scrollWidth <= e.clientWidth + 1),
  );
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) =>
        ["send_message", "send_composition", "submit_queued"].includes(c.cmd),
      ),
    ),
    false,
  );
});
test("离线附件可取消选择、排队失败后重试、直接从聊天取消，身份变化后不提交", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => window.peerOffline());
  await offlineComposer(page);
  await click("选择文件");
  await click("取消");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "enqueue_files"),
    ),
    false,
  );
  await page.evaluate(() => {
    window.failQueue = "文件校验失败";
  });
  await click("选择文件夹");
  await click("确认发送");
  await page
    .getByRole("dialog")
    .getByText(/文件校验失败/)
    .waitFor();
  assert.equal(await page.locator(".queued-line").count(), 0);
  await page.evaluate(() => {
    window.failQueue = "";
  });
  await click("确认发送");
  await page.locator(".queued-line").getByText("设计素材").waitFor();
  await click("取消待发附件");
  await page.locator(".queued-line").waitFor({ state: "detached" });
  assert.deepEqual(await page.evaluate(() => window.outbox), []);
  await click("选择文件");
  await page.getByLabel("待确认附件").waitFor();
  await page.evaluate(() => window.replaceDevice());
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  await page.getByText(/设备身份有变/).waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "enqueue_files").length,
    ),
    2,
  );
});
test("旧手动待发附件按文件通道显示等待原因和立即发送", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.outbox = [
      {
        key: "192.0.2.13:2425",
        id: 1,
        body: "下周排期.xlsx",
        state: "manual",
        file: { size: 8192, items: null, attempts: 0 },
      },
    ];
    window.presence("chat");
  });
  await page.getByLabel("联系人列表").getByText("李川").click();
  await click("会话设置");
  await page.getByRole("menuitem", { name: "待发送消息" }).click();
  await page
    .getByLabel("待发送列表")
    .getByText(/等待文件通道/)
    .waitFor();
  await page.evaluate(() => window.presence("media"));
  await page.getByRole("button", { name: "立即发送" }).waitFor();
  await shot("outbox-online");
  await page.keyboard.press("Escape");
  await page.getByText("1 项待手动发送").waitFor();
  await click("查看待发送");
  await click("立即发送");
  await page.getByText("暂无待发送消息").waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "submit_queued").length,
    ),
    1,
  );
});

test("传输中心逐人筛选、恢复、限速、优先传输和离线附件", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.groupTransfer();
    window.mockTransfer({
      id: 248,
      item: {
        uid: "priority",
        stage: "queued",
        file: { name: "待传报告.pdf", size: 524288 },
        outgoing: true,
        done: 0,
      },
    });
    window.outbox = [
      {
        key: "a",
        id: 78,
        state: "waiting",
        body: "离线资料",
        file: { items: 4, size: 512, attempts: 0 },
      },
      { key: "a", id: 79, state: "waiting", body: "只在会话中显示的文字" },
    ];
  });
  await click("文件传输");
  const dialog = page.getByRole("dialog").first();
  await dialog.getByText("离线资料", { exact: true }).waitFor();
  assert.equal(await dialog.getByText("只在会话中显示的文字").count(), 0);
  await dialog.getByText("1 人等待上线").waitFor();
  await dialog.getByText("发送 128 KB/s").waitFor();
  await shot("group-queue");
  await click("优先传输");
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "tune_transfer").args,
    ),
    { uid: "priority", rate: null, first: true },
  );
  await click("已发送 1/6");
  await page.getByText(/约剩 6 秒/).waitFor();
  await page
    .getByRole("dialog")
    .last()
    .getByRole("button", { name: "单项限速" })
    .click();
  const input = page.getByLabel("速度上限（KiB/s）");
  await input.fill("8");
  assert.ok(await page.getByRole("button", { name: "应用限速" }).isDisabled());
  await input.fill("256");
  await click("应用限速");
  await input.waitFor({ state: "hidden" });
  await page.waitForFunction(
    () => document.activeElement?.title === "设置单项限速",
  );
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "tune_transfer").at(-1).args,
    ),
    { uid: "member2", rate: 256, first: false },
  );
  await page.keyboard.press("Escape");
  await page.waitForFunction(() =>
    document.activeElement?.classList.contains("delivery-button"),
  );
  await click("全部暂停");
  await dialog.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls.filter((c) => c.cmd === "pause_file").map((c) => c.args.uid),
    ),
    ["member2"],
  );
  await click("已完成");
  assert.equal(await dialog.getByText("项目资料.zip").count(), 0);
  await click("等待上线");
  await dialog.getByText("离线资料", { exact: true }).waitFor();
  await click("取消等待任务");
  await page.getByText("仅处理 小周").waitFor();
  await click("确认取消任务");
  await dialog.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) => c.cmd === "cancel_group_job")
        .map((c) => c.args),
    ),
    [{ uid: "member0", recipient: "member1" }],
  );
  await click("取消待发");
  await click("确认移除");
  await dialog
    .getByText("离线资料", { exact: true })
    .waitFor({ state: "hidden" });
  await click("已中断");
  await click("恢复中断任务（1）");
  await page.getByText("仅处理 小赵").waitFor();
  await click("确认恢复中断任务");
  await dialog.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "retry_group_batch").args,
    ),
    { uid: "member0", recipients: ["member3"], interruptedOnly: true },
  );
  await click("失败");
  await click("重试失败任务");
  await page.getByText("仅处理 小王").waitFor();
  await click("确认重试");
  await dialog.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "retry_group_batch").at(-1).args
          .recipients,
    ),
    ["member4"],
  );
  await page.setViewportSize({ width: 760, height: 510 });
  assert.ok(
    await dialog.evaluate(
      (el) =>
        el.scrollWidth <= el.clientWidth + 1 &&
        el.scrollHeight <= el.clientHeight + 1,
    ),
  );
  await shot("group-queue-small");
});

test("常用语分类、编辑、删除、光标插入和斜杠选中不发送", async (t) => {
  const { page, click, edit, shot } = await screen(t);
  await edit.fill("进展 ");
  await page.keyboard.press("End");
  await page.keyboard.press("Control+/");
  await click("新增");
  await page.getByLabel("分类", { exact: true }).fill("验收");
  await page.getByLabel("正文", { exact: true }).fill("明天跟进");
  await click("保存");
  await click("验收");
  await click("编辑常用语");
  await page.getByLabel("正文", { exact: true }).fill("明天跟进\n收到后确认");
  await click("保存");
  await page.getByRole("searchbox", { name: "搜索常用语" }).fill("验收");
  await shot("phrases");
  await page.locator(".phrase-insert").click();
  await page.waitForFunction(() =>
    document.querySelector(".rich-editor").textContent.includes("收到后确认"),
  );
  assert.match(await edit.textContent(), /^进展 明天跟进\n收到后确认/);
  await edit.fill("先看 https://");
  assert.equal(
    await page.getByRole("listbox", { name: "常用语建议" }).count(),
    0,
  );
  await edit.fill("草稿 ");
  await edit.press("End");
  await page.keyboard.insertText("/验收");
  await page.getByRole("listbox", { name: "常用语建议" }).waitFor();
  await edit.press("Enter");
  assert.equal(await edit.textContent(), "草稿 明天跟进\n收到后确认");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) =>
        ["send_message", "send_composition"].includes(c.cmd),
      ),
    ),
    false,
  );
  await click("常用语");
  await click("验收");
  await click("删除常用语");
  await click("确认删除");
  await page.locator(".phrase-insert").first().waitFor();
  assert.equal(
    await page.getByRole("button", { name: "验收", exact: true }).count(),
    0,
  );
});

test("个人置顶和稍后提醒各自生效，定位、完成与删除同步", async (t) => {
  const { page, menu, entry, click, shot } = await screen(t);
  await menu(1);
  await entry("个人置顶");
  await page
    .locator(".personal-pin")
    .getByText(/明天上午/)
    .waitFor();
  await menu(1);
  await entry("稍后提醒");
  await click("5 分钟后");
  await menu(4);
  await entry("个人置顶");
  await page.locator(".personal-pin").getByText(/周五/).waitFor();
  await page.evaluate(() => window.fireReminders());
  await page.locator(".due-toast").waitFor();
  await shot("due");
  await page.locator(".due-toast button").first().click();
  await page.locator(".phrase-insert").click();
  await page.locator('.located[data-id="1"]').waitFor();
  await click("消息提醒");
  await click("完成提醒");
  await page.getByText(/暂无提醒/).waitFor();
  await page.keyboard.press("Escape");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await menu(4);
  await entry("删除");
  await click("确认删除");
  await page.locator(".personal-pin").waitFor({ state: "detached" });
});

test("合并转发到联系人和原生群，按原顺序预览，仅重试失败的附件", async (t) => {
  const { page, menu, entry, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.groupTransfer();
    window.failForward = true;
  });
  await menu(4);
  await entry("多选");
  await page.locator('.line[data-id="3"]').click();
  await page.locator('.line[data-id="2"]').click();
  await page.keyboard.press("Control+Shift+f");
  await click("合并转发");
  const rows = page.locator(".recipient-list");
  await rows.getByText("陈松").click();
  await rows.getByText("绘图小组").click();
  await shot("merged");
  await click("确认转发");
  await page.getByText("已提交 3 项，失败 1 项").waitFor();
  await click("仅重试失败项（1）");
  await page.getByText("已提交 4 项，失败 0 项").waitFor();
  const calls = await page.evaluate(() =>
    window.calls.filter((c) =>
      ["post_room", "send_message", "forward_file"].includes(c.cmd),
    ),
  );
  assert.deepEqual(
    calls.map((c) => c.cmd),
    [
      "send_message",
      "forward_file",
      "post_room",
      "forward_file",
      "forward_file",
    ],
  );
  assert.deepEqual(calls[3].args, calls[4].args);
  assert.match(calls[3].args.room.id, /^nwt:/);
  const text = calls[0].args.text;
  assert.equal(text, calls[2].args.text);
  assert.match(
    text,
    /^【聊天记录 · 1\/1】\nDESKTOP-UT01　\d{4}-.*\n│ 可以，我把排期发给你。\n林清　.*\n│ \[文件\] 排期.xlsx\n林清　.*\n│ 周五可以发第一版吗？$/u,
  );
  assert.ok(!text.includes("D:/"));
  await click("完成");
});

test("逐条转发可选择群聊，合并卡片可展开且转发不触发提及", async (t) => {
  const { page, menu, entry, click, shot } = await screen(t);
  await page.evaluate(() => window.invite());
  await click("群聊");
  await page.getByText("绘图小组").click();
  await click("查看邀请");
  await click("接受邀请");
  await page.getByLabel("输入消息").waitFor();
  await click("会话");
  await page.getByText("林清", { exact: true }).first().click();
  await menu(2);
  await entry("转发");
  await page.locator(".recipient-list").getByText("绘图小组").click();
  await click("确认转发");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await menu(4);
  await entry("多选");
  await page.locator('.line[data-id="1"]').click();
  await click("转发");
  await click("合并转发");
  await page.locator(".recipient-list").getByText("绘图小组").click();
  await click("确认转发");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  const posts = await page.evaluate(() =>
    window.calls.filter((c) => c.cmd === "post_room").map((c) => c.args),
  );
  assert.equal(posts[0].text, "可以，我把排期发给你。");
  assert.deepEqual(posts[1].mentions, []);
  assert.match(posts[1].text, /^【uTalk 聊天记录 · 1\/1】/u);
  await page.evaluate((body) => window.receiveText(body), posts[1].text);
  await page.locator(".transcript-card").click();
  await page.locator(".transcript-detail").getByText(/周五/).waitFor();
  assert.equal(await page.locator(".transcript-detail time").count(), 2);
  await shot("record");
});

test("合并转发按字节分段，保留换行与 Unicode，伪造格式按普通文本显示", async (t) => {
  const { page } = await screen(t);
  const result = await page.evaluate(async () => {
    const { pages, parseTranscript, heading } =
      await import("/src/features/chat/transcript.ts");
    const body = "群🙂<b>第一行</b>\n│ 下一行 & ".repeat(285);
    const pagesOut = pages([
      { author: "李工", time: "2026-12-26 01:02:03", body },
    ]);
    const data = pagesOut.map(
      (p, i) => heading(i + 1, pagesOut.length, true) + p,
    );
    const invalid = data[0] + "\n未引用的内容";
    return {
      split: data.length > 1,
      complete:
        data.map((s) => parseTranscript(s).entries[0].body).join("") === body,
      small: data.every((s) => new TextEncoder().encode(s).length <= 3100),
      invalid: parseTranscript(invalid),
    };
  });
  assert.deepEqual(result, {
    split: true,
    complete: true,
    small: true,
    invalid: null,
  });
});
test("多选支持反向 Shift 连选与 Esc，撤回后拒绝提交", async (t) => {
  const { page, menu, entry, click } = await screen(t);
  await menu(4);
  await entry("多选");
  await page.locator('.line[data-id="1"]').click({ modifiers: ["Shift"] });
  await page.getByText("已选 4 / 20").waitFor();
  await page.keyboard.press("Escape");
  await page.getByLabel("输入消息").waitFor();
  await menu(4);
  await entry("转发");
  await page.locator(".recipient-list").getByText("陈松").click();
  await page.evaluate(() => window.mockRecall(4));
  await click("确认转发");
  await page.getByText(/原消息已撤回或会话已切换/).waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "send_message"),
    ),
    false,
  );
});

test("MCP 新客户端全部只读，无会话也能切换快捷授权，不选择成员和目录", async (t) => {
  const { page, click } = await screen(t);
  await page.setViewportSize({ width: 360, height: 640 });
  await page.evaluate(() => localStorage.setItem("test-empty-threads", "1"));
  await page.reload({ waitUntil: "networkidle" });
  await page.evaluate(() => (window.mcp.enabled = true));
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  const modal = page.getByRole("dialog");
  const active = (name) =>
    modal
      .getByRole("button", { name, exact: true })
      .getAttribute("aria-pressed");
  const grant = () => page.evaluate(() => window.mcp.clients[0]);
  await modal.getByLabel("客户端名称").fill("Codex");
  assert.equal(await active("全部只读"), "true");
  await click("自定义");
  await modal.getByText("暂无匹配的联系人或已加入的群聊").waitFor();
  await click("全部只读");
  await click("授权并生成配置");
  await click("暂不复制");
  await modal.getByText("全部会话 · 最近 7 天 · 只读").waitFor();
  const read = await grant();
  assert.equal(read.all_conversations, true);
  assert.equal(read.any_file, false);
  assert.equal(
    read.can_draft || read.can_group || read.can_attach || read.can_members,
    false,
  );
  assert.deepEqual(read.keys, []);
  await click("编辑授权");
  await click("快捷授权");
  await modal.getByText("仅用于可信客户端").waitFor();
  await modal.getByText(/包含今后新增的联系人和加入的群聊/).waitFor();
  assert.equal(await modal.getByLabel("搜索授权会话").count(), 0);
  assert.equal(await modal.getByText("添加目录").count(), 0);
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  assert.deepEqual(await grant(), read);
  await click("保存授权");
  await modal
    .getByText(
      /全部会话 · 最近 7 天 · 单聊直发、群聊直发、本机文件直发、群成员读取/,
    )
    .waitFor();
  assert.deepEqual(await grant(), {
    ...read,
    can_draft: true,
    can_group: true,
    can_members: true,
    can_attach: true,
    any_file: true,
    roots: [],
  });
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "mcp_pick_root"),
    ),
    false,
  );
  await click("编辑授权");
  assert.equal(await active("快捷授权"), "true");
  await click("全部只读");
  await click("保存授权");
  await modal.getByText("全部会话 · 最近 7 天 · 只读").waitFor();
  assert.deepEqual(await grant(), read);
});

test("MCP 自定义会话范围与附件目录各自独立，保存时忽略隐藏选择", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  const toggle = (name) => modal.getByRole("switch", { name }).click();
  const grant = () => page.evaluate(() => window.mcp.clients[0]);
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.nextRoot = "D:\\工作材料";
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await modal.getByLabel("客户端名称").fill("工作助手");
  await click("自定义");
  await toggle("允许直接发送单聊消息");
  await toggle("允许直接发送附件");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  await click("添加目录");
  await toggle("允许访问全部会话");
  await toggle("允许直接发送群聊消息");
  await click("授权并生成配置");
  await click("暂不复制");
  await modal.getByText(/全部会话.*指定目录附件直发/).waitFor();
  const first = await grant();
  assert.equal(first.all_conversations, true);
  assert.equal(first.any_file, false);
  assert.deepEqual(first.keys, []);
  assert.deepEqual(
    first.roots.map((r) => r.path),
    ["D:\\工作材料"],
  );
  await click("编辑授权");
  await toggle("允许访问全部会话");
  await toggle("允许直接发送群聊消息");
  await modal.getByRole("checkbox", { name: /陈松/ }).check();
  await toggle("不限制附件目录");
  await click("保存授权");
  await modal.getByText(/1 个会话.*本机文件直发/).waitFor();
  const second = await grant();
  assert.equal(second.all_conversations, false);
  assert.equal(second.any_file, true);
  assert.deepEqual(second.keys, ["b"]);
  assert.deepEqual(second.roots, []);
  await click("编辑授权");
  await toggle("允许直接发送单聊消息");
  await click("保存授权");
  await modal.getByText(/1 个会话.*只读/).waitFor();
  assert.equal((await grant()).any_file, false);
});

test("MCP 旧版指定授权往返切换不会扩大范围，快捷授权须显式保存", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.mcp.clients = [
      {
        id: "old",
        name: "旧版连接",
        keys: ["a"],
        days: 21,
        can_draft: true,
        can_attach: true,
        roots: [{ id: "dir-0", path: "D:\\示例" }],
        tools: ["send_attachment"],
      },
    ];
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("编辑授权");
  await modal.getByText("D:\\示例").waitFor();
  await click("快捷授权");
  await modal.getByText(/保存后将替换自定义工具/).waitFor();
  await click("自定义");
  assert.ok(await modal.getByRole("checkbox", { name: /林清/ }).isChecked());
  await modal.getByText("D:\\示例").waitFor();
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  const stored = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(stored.all_conversations, false);
  assert.equal(stored.any_file, false);
  assert.deepEqual(stored.keys, ["a"]);
  assert.deepEqual(stored.tools, ["send_attachment"]);
  assert.equal(stored.roots[0].path, "D:\\示例");
  await click("编辑授权");
  await click("快捷授权");
  await click("保存授权");
  await modal.getByText(/全部会话 · 最近 21 天.*本机文件直发/).waitFor();
  const updated = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(updated.id, "old");
  assert.equal(updated.tools, null);
  assert.deepEqual(updated.keys, []);
  assert.deepEqual(updated.roots, []);
});

test("MCP 管理按需加载、单独授权会话、配置只可复制一次、重置与撤销", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.presence("chat");
    window.groupTransfer();
  });
  const modal = page.getByRole("dialog");
  const toggle = modal.getByRole("switch", { name: "本机 MCP 服务" });
  const add = modal.getByRole("button", { name: "新增客户端" });
  await click("设置");
  assert.equal(
    await page.evaluate(() => window.calls.some((c) => c.cmd === "mcp_status")),
    false,
  );
  await click("AI 与 MCP");
  await modal.getByText(/云端模型/).waitFor();
  assert.equal(await toggle.getAttribute("aria-checked"), "false");
  assert.ok(await add.isDisabled());
  await shot("mcp-off");
  await toggle.click();
  await add.click();
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("本机助理");
  const submit = modal.getByRole("button", { name: "授权并生成配置" });
  assert.ok(await submit.isDisabled());
  const search = modal.getByRole("searchbox", { name: "搜索授权会话" });
  await search.fill("绘图");
  const group = modal.getByRole("checkbox", { name: /绘图小组/ });
  await group.check();
  await search.fill("李川");
  await modal.getByRole("checkbox", { name: /李川/ }).check();
  await search.fill("");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  await modal.getByLabel("最近天数").fill("91");
  assert.ok(await submit.isDisabled());
  await modal.getByLabel("最近天数").fill("30");
  await shot("mcp-add");
  await submit.click();
  await modal.getByText(/配置包含访问密钥/).waitFor();
  assert.ok(!(await modal.innerText()).includes("0".repeat(63)));
  assert.equal(await page.evaluate(() => window.copied), undefined);
  await click("复制通用 JSON");
  await modal.getByText(/配置已复制/).waitFor();
  assert.equal(await modal.getByRole("button", { name: /^复制/ }).count(), 0);
  assert.equal(
    await page.evaluate(
      () =>
        JSON.parse(window.copied).mcpServers["utalk-12345678"].env
          .UTALK_MCP_TOKEN,
    ),
    "1".padStart(64, "0"),
  );
  const client = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(client.can_draft, false);
  assert.equal(client.tools, null);
  assert.equal(client.expires_at, null);
  assert.equal(client.action_keyword, null);
  assert.deepEqual(client.keys, [
    "room:nwt:" + "f".repeat(32),
    "192.0.2.13:2425",
    "a",
  ]);
  assert.equal(client.days, 30);
  await click("编辑授权");
  await group.uncheck();
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  assert.deepEqual(await page.evaluate(() => window.mcp.clients[0].keys), [
    "192.0.2.13:2425",
    "a",
  ]);
  await click("重置密钥");
  await click("确认重置");
  await click("复制通用 JSON");
  await modal.getByText(/配置已复制/).waitFor();
  assert.equal(
    await page.evaluate(
      () =>
        JSON.parse(window.copied).mcpServers["utalk-12345678"].env
          .UTALK_MCP_TOKEN,
    ),
    "2".padStart(64, "0"),
  );
  await page.evaluate(() => {
    const m = window.mcp;
    Object.assign(m.clients[0], { last_used: Date.now(), connected: true });
    m.logs.push({
      at: Date.now(),
      name: m.clients[0].name,
      tool: "search_messages",
      ok: true,
      count: 1,
    });
  });
  await click("刷新 MCP 状态");
  await modal.getByText("已连接", { exact: true }).waitFor();
  await shot("mcp-clients");
  await click("调用记录");
  await modal.getByText(/本机助理 · 搜索消息/).waitFor();
  await modal.getByText("返回 1 条").waitFor();
  await click("授权客户端");
  await toggle.click();
  await modal.getByText(/已关闭/).waitFor();
  assert.equal(await modal.getByText("已连接", { exact: true }).count(), 0);
  await click("撤销授权");
  await click("取消");
  assert.equal(await page.evaluate(() => window.mcp.clients.length), 1);
  await click("撤销授权");
  await click("确认撤销");
  await modal.getByText("授权已撤销").waitFor();
  assert.deepEqual(await page.evaluate(() => window.mcp.clients), []);
});

test("MCP 缺少程序时保持停用，排除变更身份和未加入的群，窄窗口按引用定位", async (t) => {
  const { page, click, shot } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.evaluate(() => {
    window.mcp.available = false;
    window.mcp.path = "D:/tools/" + "uTalk/".repeat(15) + "utalk-mcp.exe";
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await click("设置");
  await click("AI 与 MCP");
  await modal.getByText(/找不到可用的 MCP 程序/).waitFor();
  const toggle = modal.getByRole("switch", { name: "本机 MCP 服务" });
  assert.ok(await toggle.isDisabled());
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await page.evaluate(() => {
    window.mcp.available = true;
    window.replaceDevice();
    window.invite();
  });
  await click("刷新 MCP 状态");
  await toggle.click();
  await click("新增客户端");
  await click("自定义");
  assert.equal(
    await modal.getByRole("checkbox", { name: /绘图小组|林清/ }).count(),
    0,
  );
  await modal.getByRole("checkbox", { name: /陈松/ }).check();
  await shot("mcp-small");
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await click("取消");
  await click("消息定位");
  await modal.getByLabel("消息引用").fill("old-ref");
  await click("定位原消息");
  await modal.getByText(/引用已过期/).waitFor();
  await modal.getByLabel("消息引用").fill(" utalk:" + "a".repeat(32) + ":4 ");
  await shot("mcp-lookup");
  await click("定位原消息");
  await modal.waitFor({ state: "hidden" });
  await page.locator('.located[data-id="4"]').waitFor();
});

test("MCP 暗色小窗异常提示，防止重复授权和身份变更后误保存", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.setViewportSize({ width: 760, height: 510 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.locator("html.dark").waitFor();
  await page.evaluate(() => {
    window.mcp.warning = "连接失败，请重启服务";
    window.mcp.clients = [
      {
        id: "a",
        name: "本机助理",
        keys: ["a"],
        days: 7,
        last_used: null,
        connected: false,
      },
    ];
  });
  await click("设置");
  await click("AI 与 MCP");
  const modal = page.getByRole("dialog");
  await modal.getByText("连接失败，请重启服务").waitFor();
  await shot("mcp-warning");
  await page.evaluate(() => (window.mcp.warning = null));
  await modal.getByRole("switch", { name: "本机 MCP 服务" }).click();
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("本机助理");
  await modal.getByText(/客户端名称已存在/).waitFor();
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  await modal.getByLabel("客户端名称").fill("工作助手");
  const search = modal.getByRole("searchbox", { name: "搜索授权会话" });
  await search.press("Enter");
  assert.equal(
    await page.evaluate(() => window.calls.some((c) => c.cmd === "mcp_grant")),
    false,
  );
  await page.evaluate(() => window.replaceDevice());
  await modal.getByText(/已选会话已不可用/).waitFor();
  await modal.getByRole("checkbox", { name: /陈松/ }).check();
  const submit = modal.getByRole("button", { name: "授权并生成配置" });
  assert.ok(await submit.isDisabled());
  await click("移除这些会话");
  await shot("mcp-dark");
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await submit.click();
  await click("暂不复制");
  assert.equal(await page.evaluate(() => window.copied), undefined);
  await modal.getByText("工作助手", { exact: true }).waitFor();
  assert.equal(await modal.getByRole("button", { name: /^复制/ }).count(), 0);
  await click("返回设置");
  await page.getByRole("group", { name: "设置分类" }).waitFor();
});

test("MCP 一键复制 Codex TOML 保留中文路径、空格和反斜线，重置只更换密钥", async (t) => {
  const { page, click, shot } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.mcp.path = "C:\\工作软件\\uTalk Portable\\utalk-mcp.exe";
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("Codex 本机");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  await click("授权并生成配置");
  await modal.getByText("~/.codex/config.toml", { exact: true }).waitFor();
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("mcp-copy");
  const expected = (serial) =>
    [
      "[mcp_servers.utalk-12345678]",
      'command = "C:\\\\工作软件\\\\uTalk Portable\\\\utalk-mcp.exe"',
      'args = ["--endpoint", "' + "a".repeat(32) + '"]',
      'env = { UTALK_MCP_TOKEN = "' + String(serial).padStart(64, "0") + '" }',
      "",
    ].join("\n");
  await click("复制 Codex TOML");
  await modal.getByText(/Codex 配置已复制/).waitFor();
  assert.equal(await page.evaluate(() => window.copied), expected(1));
  assert.equal(await modal.getByRole("button", { name: /^复制/ }).count(), 0);
  await click("重置密钥");
  await click("确认重置");
  await click("复制 Codex TOML");
  await modal.getByText(/Codex 配置已复制/).waitFor();
  assert.equal(await page.evaluate(() => window.copied), expected(2));
  await page.evaluate(() => (window.testServerName = "bad.section"));
  await click("重置密钥");
  await click("确认重置");
  await click("复制 Codex TOML");
  await modal.getByText(/无法生成 Codex 配置/).waitFor();
  assert.equal(await page.evaluate(() => window.copied), expected(2));
  assert.ok(!(await modal.innerText()).includes("0".repeat(63)));
});

test("MCP 配置检查不显示凭证，单聊直接发送默认关闭且不能仅授予群聊", async (t) => {
  const { page, click, shot } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.groupTransfer();
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("配置检查");
  await modal.getByText("D:/uTalk/utalk-mcp.exe").waitFor();
  await modal.getByText("0 / 0 已连接").waitFor();
  assert.ok(!(await modal.innerText()).includes("UTALK_MCP_TOKEN"));
  await shot("mcp-diagnostic");
  await click("授权客户端");
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("单聊助理");
  const toggle = modal.getByRole("switch", { name: "允许直接发送单聊消息" });
  const submit = modal.getByRole("button", { name: "授权并生成配置" });
  await modal.getByRole("checkbox", { name: /绘图小组/ }).check();
  assert.equal(await toggle.getAttribute("aria-checked"), "false");
  await toggle.click();
  await modal.getByText(/至少选择一个单聊联系人/).waitFor();
  assert.ok(await submit.isDisabled());
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  await submit.click();
  await click("暂不复制");
  assert.equal(
    await page.evaluate(() => window.mcp.clients[0].can_draft),
    true,
  );
  await click("编辑授权");
  assert.equal(await toggle.getAttribute("aria-checked"), "true");
  await toggle.click();
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  assert.equal(
    await page.evaluate(() => window.mcp.clients[0].can_draft),
    false,
  );
  await modal.getByText(/个会话 · 最近 7 天 · 只读/).waitFor();
});

test("MCP 关闭或直接发送时无审批入口和浮层，输入中的消息保持焦点", async (t) => {
  const { page, edit, click } = await screen(t);
  const modal = page.getByRole("dialog");
  const assertSilent = async () => {
    assert.equal(
      await page.locator(".draft-toast,.approvals-dialog").count(),
      0,
    );
    assert.equal(
      await page.getByRole("button", { name: /AI 草稿审批/ }).count(),
      0,
    );
    assert.equal(await modal.count(), 0);
    assert.deepEqual(
      await page.evaluate(() =>
        window.calls
          .filter(
            ({ cmd, args }) =>
              /^mcp_(drafts|approve|reject|preview)/.test(cmd) ||
              ["mcp-drafts", "mcp-open-drafts"].includes(args.event),
          )
          .map(({ cmd }) => cmd),
      ),
      [],
    );
  };
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await assertSilent();
  await click("设置");
  await click("AI 与 MCP");
  await modal.getByText(/新客户端默认只读/).waitFor();
  assert.doesNotMatch(await modal.innerText(), /审批|待审/);
  await modal.getByRole("switch", { name: "本机 MCP 服务" }).click();
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("消息助手");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  const send = modal.getByRole("switch", { name: "允许直接发送单聊消息" });
  await send.click();
  await modal.getByText(/无需逐条确认/).waitFor();
  await click("授权并生成配置");
  await click("暂不复制");
  await modal.getByText(/单聊直发/).waitFor();
  await page.keyboard.press("Escape");
  await modal.waitFor({ state: "detached" });
  await page.setViewportSize({ width: 390, height: 680 });
  await edit.fill("正在编辑的内容");
  await page.evaluate(() => {
    window.mcpMessage(88, "由消息助手发出");
    window.mcp.logs.push({
      name: "消息助手",
      tool: "send_message",
      at: Date.now(),
      count: 1,
      ok: true,
    });
    window.dispatchEvent(new Event("focus"));
  });
  await page
    .locator('.line[data-id="88"]')
    .getByText("由消息助手发出")
    .waitFor();
  assert.equal(await edit.textContent(), "正在编辑的内容");
  assert.ok(await edit.evaluate((el) => el.contains(document.activeElement)));
  await assertSilent();
  assert.equal(
    await page.evaluate(() => window.calls.some((c) => c.cmd === "mcp_sends")),
    false,
  );
  await click("设置");
  await click("AI 与 MCP");
  await click("调用记录");
  await modal.getByText(/消息助手 · 发送单聊消息/).waitFor();
  await modal.getByText("调用成功", { exact: true }).waitFor();
  assert.equal(
    await page.evaluate(() => window.calls.some((c) => c.cmd === "mcp_sends")),
    true,
  );
});

test("MCP 群聊和成员权限独立，附件需选目录，关闭发送权限时释放授权目录", async (t) => {
  const { page, click, shot } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.groupTransfer();
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("绘图助理");
  const toggle = (name) => modal.getByRole("switch", { name });
  const group = toggle("允许直接发送群聊消息");
  const members = toggle("允许读取群成员");
  const attachment = toggle("允许直接发送附件");
  const submit = modal.getByRole("button", { name: "授权并生成配置" });
  for (const item of [group, members, attachment])
    assert.equal(await item.getAttribute("aria-checked"), "false");
  assert.ok(await attachment.isDisabled());
  await members.click();
  await modal.getByText(/请至少选择一个已加入的群聊/).waitFor();
  await modal.getByRole("checkbox", { name: /绘图小组/ }).check();
  assert.ok(await submit.isEnabled());
  await group.click();
  await attachment.click();
  assert.ok(await submit.isDisabled());
  const add = modal.getByRole("button", { name: "添加目录" });
  await add.click();
  assert.ok(await submit.isDisabled());
  const root = "D:\\部门\\交付材料\\" + "设计资料".repeat(9);
  await page.evaluate((path) => {
    window.nextRoot = path;
  }, root);
  await add.click();
  await modal.getByText(root).waitFor();
  assert.ok(await submit.isEnabled());
  await add.click();
  await modal.getByText(/该目录已添加/).waitFor();
  assert.equal(await modal.locator(".mcp-root").count(), 1);
  await modal.getByText(/直接发送消息和附件/).waitFor();
  await shot("mcp-grant-group");
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await modal.getByRole("button", { name: /移除目录/ }).click();
  assert.ok(await submit.isDisabled());
  for (let i = 1; i <= 8; i++) {
    await page.evaluate((i) => {
      window.nextRoot = "D:\\共享资料" + i;
    }, i);
    await add.click();
    await modal.getByText("D:\\共享资料" + i).waitFor();
  }
  assert.ok(await add.isDisabled());
  await submit.click();
  await click("暂不复制");
  const client = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(client.can_group, true);
  assert.equal(client.can_members, true);
  assert.equal(client.can_attach, true);
  assert.equal(client.can_draft, false);
  assert.equal(client.roots.length, 8);
  await click("编辑授权");
  assert.equal(await modal.locator(".mcp-root").count(), 8);
  await group.click();
  assert.equal(await attachment.getAttribute("aria-checked"), "false");
  assert.equal(await modal.locator(".mcp-root").count(), 0);
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  const changed = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(changed.can_group, false);
  assert.equal(changed.can_members, true);
  assert.equal(changed.can_attach, false);
  assert.deepEqual(changed.roots, []);
});

test("MCP 直发同时受会话、权限开关和工具白名单约束，记录区分发送与查询", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.groupTransfer();
  });
  const modal = page.getByRole("dialog");
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("发送助手");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  const group = modal.getByRole("switch", { name: "允许直接发送群聊消息" });
  await group.click();
  await modal.getByText(/请至少选择一个已加入的群聊/).waitFor();
  const grant = modal.getByRole("button", { name: "授权并生成配置" });
  assert.ok(await grant.isDisabled());
  await modal.getByRole("checkbox", { name: /绘图小组/ }).check();
  const tools = modal.locator(".mcp-tools");
  await tools.locator("summary").click();
  const tool = (key) => tools.getByRole("checkbox", { name: new RegExp(key) });
  const summary = modal.locator(".mcp-grant-summary");
  await click("清空选择");
  await tool("send_message").check();
  assert.equal(await summary.count(), 0);
  await tool("send_reply").check();
  await summary.getByText("群聊直发").waitFor();
  await tool("send_reply").uncheck();
  assert.equal(await summary.count(), 0);
  await tool("send_group_message").check();
  await tool("list_sends").check();
  await tool("get_send_status").check();
  await summary.getByText("群聊直发").waitFor();
  assert.doesNotMatch(await summary.innerText(), /单聊直发/);
  await tools.locator("summary").click();
  await shot("mcp-direct");
  await grant.click();
  await click("暂不复制");
  const client = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(client.can_group, true);
  assert.equal(client.can_draft, false);
  assert.equal(client.can_attach, false);
  assert.equal(client.can_members, false);
  assert.deepEqual(client.tools, [
    "send_message",
    "send_group_message",
    "list_sends",
    "get_send_status",
  ]);
  await modal.getByText(/群聊直发/).waitFor();
  await page.evaluate(() => {
    window.mcp.logs = [
      "send_group_message",
      "send_reply",
      "send_attachment",
      "retry_send",
      "create_action",
      "get_send_status",
      "list_sends",
    ].map((tool) => ({
      name: "历史客户端",
      tool,
      ok: true,
      at: Date.now(),
      count: 1,
    }));
  });
  await click("刷新 MCP 状态");
  await click("调用记录");
  const audit = modal.locator(".mcp-audit-rows");
  await audit.getByText(/历史客户端 · 发送群聊消息/).waitFor();
  assert.equal(await audit.getByText("调用成功", { exact: true }).count(), 5);
  assert.equal(await audit.getByText("返回 1 条", { exact: true }).count(), 2);
  for (const label of [
    "引用回复",
    "发送图片或文件",
    "重试群聊发送",
    "创建本机待办",
    "查询发送状态",
    "查看发送记录",
  ])
    await audit.getByText("历史客户端 · " + label).waitFor();
});

test("MCP 工具白名单、临时有效期和自定义续期，旧授权保留原时间", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.evaluate(() => {
    window.mcp.enabled = true;
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  const modal = page.getByRole("dialog");
  const period = modal.getByLabel("授权有效期");
  const submit = modal.getByRole("button", { name: "授权并生成配置" });
  const tools = modal.locator(".mcp-tools");
  await modal.getByLabel("客户端名称").fill("待办助手");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  assert.equal(await period.inputValue(), "permanent");
  await tools.locator("summary").click();
  assert.equal(await tools.getByRole("checkbox").count(), 22);
  assert.equal(await tools.locator("input:checked").count(), 19);
  const tool = (name) =>
    tools.getByRole("checkbox", { name: new RegExp(name) });
  for (const key of [
    "list_pending_actions",
    "create_action",
    "wait_for_events",
  ])
    assert.equal(await tool(key).isChecked(), false);
  for (const key of [
    "get_new_messages",
    "list_mentions",
    "get_conversation_context",
    "get_transfer_status",
  ])
    assert.ok(await tool(key).isChecked());
  await click("清空选择");
  await modal.getByText(/请至少选择一个工具/).waitFor();
  assert.ok(await submit.isDisabled());
  await tool("create_action").check();
  await tool("wait_for_events").check();
  assert.ok(await submit.isEnabled());
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("mcp-tool-policy");
  await tools.locator("summary").click();
  await period.selectOption("hour");
  const start = await page.evaluate(() => Date.now());
  await submit.click();
  await click("暂不复制");
  const current = () => page.evaluate(() => window.mcp.clients[0]);
  const created = await current();
  assert.equal(created.can_draft, false);
  assert.deepEqual(created.tools, ["create_action", "wait_for_events"]);
  assert.ok(
    created.expires_at >= start + 3600000 &&
      created.expires_at <= (await page.evaluate(() => Date.now() + 3600000)),
  );
  await modal.getByText(/自定义工具 2\/22/).waitFor();
  await click("编辑授权");
  assert.equal(await period.inputValue(), "custom");
  const save = modal.getByRole("button", { name: "保存授权" });
  await save.click();
  await modal.getByText("授权已更新").waitFor();
  assert.equal((await current()).expires_at, created.expires_at);
  for (const [mode, duration] of [
    ["day", 86400000],
    ["week", 604800000],
  ]) {
    await click("编辑授权");
    await period.selectOption(mode);
    const start = await page.evaluate(() => Date.now());
    await save.click();
    await modal.getByText("授权已更新").waitFor();
    const expires = (await current()).expires_at;
    assert.ok(
      expires >= start + duration &&
        expires <= (await page.evaluate((d) => Date.now() + d, duration)),
    );
  }
  await click("编辑授权");
  const at = modal.getByLabel("到期时间（本地）");
  await at.fill("2001-01-01T10:00");
  assert.ok(await save.isDisabled());
  await at.fill("2090-01-02T17:45");
  await tools.locator("summary").click();
  await click("恢复默认工具");
  await save.click();
  await modal.getByText("授权已更新").waitFor();
  const updated = await current();
  assert.equal(updated.tools, null);
  assert.equal(
    updated.expires_at,
    await page.evaluate(() => new Date("2090-01-02T17:45").getTime()),
  );
});

test("MCP 授权到期自动更新，按客户端诊断异常，长轮询不计平均耗时", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    Object.assign(window.mcp, {
      enabled: true,
      clients: [
        {
          id: "one",
          name: "工作助理",
          keys: ["a"],
          days: 7,
          connected: true,
          last_used: Date.now(),
        },
      ],
      logs: [
        {
          name: "工作助理",
          tool: "create_action",
          at: Date.now(),
          count: 0,
          ok: false,
          error: "工具未授权",
          elapsed_ms: 3,
        },
        {
          name: "工作助理",
          tool: "get_new_messages",
          at: Date.now(),
          count: 2,
          ok: true,
          error: null,
          elapsed_ms: 11,
        },
        {
          name: "工作助理",
          tool: "wait_for_events",
          at: Date.now(),
          count: 1,
          ok: true,
          error: null,
          elapsed_ms: 30000,
        },
        {
          name: "个人助理",
          tool: "list_mentions",
          at: Date.now(),
          count: 0,
          ok: false,
          error: "读取本机记录失败",
          elapsed_ms: 22,
        },
      ],
    });
  });
  await click("设置");
  await click("AI 与 MCP");
  const modal = page.getByRole("dialog");
  await modal.getByText("已连接", { exact: true }).waitFor();
  await page.evaluate(
    () => (window.mcp.clients[0].expires_at = Date.now() + 1200),
  );
  await click("刷新 MCP 状态");
  await modal.getByText("授权已到期", { exact: true }).waitFor();
  assert.equal(await modal.getByText("已连接", { exact: true }).count(), 0);
  await click("重置密钥");
  await modal.getByText(/授权范围和有效期保持不变/).waitFor();
  await click("确认重置");
  await click("暂不复制");
  await modal.getByText("授权已到期", { exact: true }).waitFor();
  await click("配置检查");
  await modal.getByText("0 / 1 已连接").waitFor();
  await modal.getByText(/「工作助理」的授权已到期/).waitFor();
  await click("调用记录");
  await modal.getByLabel("筛选调用客户端").selectOption("工作助理");
  assert.deepEqual(
    await modal.locator(".mcp-audit-stats dd").allTextContents(),
    ["3", "1", "7 ms"],
  );
  await modal.getByText(/工作助理 · 订阅事件/).waitFor();
  await modal.getByLabel("仅看异常").check();
  await modal.getByText("工具未授权").waitFor();
  await modal.getByText(/请在「编辑授权 → 工具权限」/).waitFor();
  assert.equal(await modal.locator(".mcp-audit-rows .mcp-row").count(), 1);
  await shot("mcp-audit");
  await modal.getByLabel("筛选调用客户端").selectOption("个人助理");
  await modal.getByText("读取本机记录失败").waitFor();
  assert.deepEqual(
    await modal.locator(".mcp-audit-stats dd").allTextContents(),
    ["1", "1", "22 ms"],
  );
});

test("MCP 关键词直接创建本机待办，不遮挡新消息", async (t) => {
  const { page, click, edit } = await screen(t);
  await page.evaluate(() => {
    window.mcp.enabled = true;
  });
  const modal = page.getByRole("dialog");
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("待办助手");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  const tools = modal.locator(".mcp-tools");
  await tools.locator("summary").click();
  await tools.getByRole("checkbox", { name: /create_action/ }).check();
  await tools.getByRole("checkbox", { name: /wait_for_events/ }).check();
  await tools.locator("summary").click();
  await modal.getByLabel("待办关键词（选填）").fill("请跟进");
  await modal.getByText(/字直接创建待办/).waitFor();
  await modal.getByText(/客户端可直接创建本机待办/).waitFor();
  await click("授权并生成配置");
  await click("暂不复制");
  await modal.getByText(/关键词规则/).waitFor();
  const client = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(client.can_draft, false);
  assert.equal(client.can_group, false);
  assert.equal(client.action_keyword, "请跟进");
  await page.keyboard.press("Escape");
  await modal.waitFor({ state: "detached" });
  await edit.fill("正在整理跟进事项");
  await page.evaluate(() => {
    const incoming = "请跟进明天的项目进度";
    window.mcpMessage(89, incoming, false);
    // The rule runs in Rust. Its desktop event refreshes the shared reminders list.
    window.mcpAction(89, incoming);
  });
  await page.locator('.line[data-id="89"]').waitFor();
  assert.equal(await modal.count(), 0);
  assert.equal(await page.locator(".draft-toast, .due-toast").count(), 0);
  assert.equal(await edit.textContent(), "正在整理跟进事项");
  await click("消息提醒");
  await modal
    .getByText("请跟进明天的项目进度", { exact: true })
    .first()
    .waitFor();
  await modal.getByText(/无截止时间/).waitFor();
  await click("完成待办");
  await modal.getByText(/暂无提醒/).waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some(({ cmd }) =>
        [
          "send_message",
          "send_composition",
          "mcp_approve",
          "mcp_drafts",
        ].includes(cmd),
      ),
    ),
    false,
  );
});

test("MCP 关键词规则需三项工具，撤掉任一项或留空都会清除", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.mcp.enabled = true;
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  const modal = page.getByRole("dialog");
  const tools = modal.locator(".mcp-tools");
  const keyword = modal.getByLabel("待办关键词（选填）");
  const toggle = (name) =>
    tools.getByRole("checkbox", { name: new RegExp(name) });
  const grant = modal.getByRole("button", { name: "授权并生成配置" });
  const stored = () =>
    page.evaluate(() => window.mcp.clients[0].action_keyword);
  await modal.getByLabel("客户端名称").fill("项目助手");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  assert.equal(await keyword.count(), 0);
  await tools.locator("summary").click();
  await toggle("create_action").check();
  assert.equal(await keyword.count(), 0);
  await toggle("wait_for_events").check();
  assert.equal(await keyword.inputValue(), "");
  await keyword.fill("🙂".repeat(33));
  assert.ok(await grant.isDisabled());
  await keyword.fill("🙂".repeat(32));
  assert.ok(await grant.isEnabled());
  for (const key of ["wait_for_events", "create_action", "get_new_messages"]) {
    await keyword.fill("跟进");
    await toggle(key).uncheck();
    assert.equal(await keyword.count(), 0);
    await toggle(key).check();
    assert.equal(await keyword.inputValue(), "");
  }
  await tools.locator("summary").click();
  await keyword.fill("  跟进  ");
  await shot("mcp-keyword");
  await grant.click();
  await click("暂不复制");
  assert.equal(await stored(), "跟进");
  await click("编辑授权");
  assert.equal(await keyword.inputValue(), "跟进");
  await keyword.fill("   ");
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  assert.equal(await stored(), null);
  await click("编辑授权");
  await keyword.fill("项目确认");
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  assert.equal(await stored(), "项目确认");
  await click("编辑授权");
  await tools.locator("summary").click();
  await toggle("get_new_messages").uncheck();
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  assert.equal(await stored(), null);
});

test("MCP 本机待办可定位原消息，完成无截止时间的待办不会清除同一消息的提醒", async (t) => {
  const { page, click, menu, entry, shot } = await screen(t);
  await menu(4);
  await entry("稍后提醒");
  await click("5 分钟后");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await page.evaluate(() => window.mcpAction(4, "周五前发送第一版"));
  const modal = page.getByRole("dialog");
  await click("消息提醒");
  await modal.getByText("消息提醒与待办").waitFor();
  await modal.getByText(/无截止时间/).waitFor();
  assert.equal(await modal.locator(".phrase-insert").count(), 2);
  await shot("mcp-local-action");
  await modal.getByText("周五前发送第一版").click();
  await page.locator('.located[data-id="4"]').waitFor();
  await click("消息提醒");
  await click("完成待办");
  await modal.getByText("周五前发送第一版").waitFor({ state: "detached" });
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "mark_message").at(-1).args,
    ),
    { key: "a", id: 4, change: { kind: "finish_action" } },
  );
  assert.equal(await modal.locator(".phrase-insert").count(), 1);
  await click("完成提醒");
  await modal.getByText(/暂无提醒/).waitFor();
});

test("按日期跳过空白日并加载后续消息，不在跳转时标记已读", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.shortContext = true;
  });
  await click("搜索聊天记录");
  await click("按日期跳转");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("聊天日期").fill("2000-01-01");
  await dialog.getByText("当天没有记录").waitFor();
  assert.ok(
    await dialog.getByRole("button", { name: "跳到当天首条" }).isDisabled(),
  );
  await click("下个有记录的日期");
  await dialog.getByText(/当天 [1-4] 条记录/).waitFor();
  const reads = await page.evaluate(
    () => window.calls.filter((c) => c.cmd === "mark_read").length,
  );
  await click("跳到当天首条");
  await page.locator('.located[data-id="1"]').waitFor();
  await click("加载后续消息");
  await page
    .getByText("周五可以发第一版吗？", { exact: true })
    .first()
    .waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "history_after").args.after,
    ),
    2,
  );
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "mark_read").length,
    ),
    reads,
  );
});

test("群文字按次开启自动补发，成员详情仅向勾选成员重试", async (t) => {
  const { page, click, edit } = await screen(t);
  await page.evaluate(() => {
    window.testOfflineText = true;
  });
  await click("群聊");
  await click("创建群聊");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("群名称").fill("设计评审");
  await dialog.getByText("林清").click();
  await click("下一步");
  await click("创建并邀请");
  await page.getByText("@我", { exact: true }).waitFor();
  await edit.fill("请周五反馈。");
  const automatic = page.getByRole("checkbox", { name: /仅本条群文字/ });
  assert.equal(await automatic.isChecked(), false);
  await automatic.check();
  await click("发送");
  await page.getByText("已送达 0/1").click();
  await dialog.getByText(/等待上线 · .*自动补发/).waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "post_room").args.automatic,
    ),
    true,
  );
  await dialog.getByLabel("选择补发成员 林清").check();
  await click("补发给所选成员");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "retry_room_text"),
    ),
    false,
  );
  await click("确认补发");
  await page.waitForFunction(() => window.roomTasks.length === 0);
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "retry_room_text").args.members,
    ),
    ["a".repeat(32)],
  );
  await page.keyboard.press("Escape");
  await edit.fill("新的草稿");
  assert.equal(await automatic.isChecked(), false);
});

test("从待处理会话进入原生群，停止未确认文字补发，不影响单聊和其他成员", async (t) => {
  const { page, click } = await screen(t);
  const key = await page.evaluate(() => {
    window.outbox = [{ key: "a", id: 91, body: "单聊任务", state: "manual" }];
    return window.pendingGroup();
  });
  await click("会话");
  await click("只看待处理");
  await page.getByLabel("最近会话").getByText("绘图小组").click();
  await click("已发送 0/2");
  const list = page.getByLabel("群文字补发");
  await list.getByText("未确认 · 仅手动重试").waitFor();
  assert.equal(await list.getByText("单聊任务").count(), 0);
  await list.getByLabel("选择补发成员 林清").check();
  await click("停止补发");
  await click("确认停止补发");
  await page.waitForFunction(() => window.roomTasks.length === 1);
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "cancel_room_text").args,
    ),
    { key, id: 91, members: ["a".repeat(32)] },
  );
  assert.deepEqual(
    await page.evaluate(() => [
      window.roomTasks[0].nick,
      window.outbox[0].body,
    ]),
    ["陈松", "单聊任务"],
  );
});

test("MCP 群附件直接查看结果，按同名成员重试且不再弹出审批", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.mcpSends = [
      {
        send_id: "group-report",
        client: "项目助手",
        name: "测试小组",
        protocol: "内网通原生群",
        created_at: Date.now(),
        text: "本轮测试附件",
        attachment: { name: "QG110.bin" },
        status: "partial",
        deliveries: [
          { id: "a", name: "晓雨", status: "sent", retryable: false },
          { id: "b", name: "晓雨", status: "offline", retryable: true },
          { id: "c", name: "小刚", status: "failed", retryable: true },
        ],
      },
    ];
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("调用记录");
  await page.getByText("发送结果 · 1").click();
  await page.getByText("部分成功", { exact: true }).click();
  await page.getByText(/内网通原生群 · QG110.bin/).waitFor();
  assert.equal(await page.getByLabel("重试 晓雨（同名 1）").count(), 0);
  await page.getByLabel("重试 晓雨（同名 2）").check();
  await click("重试所选 1 人");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "mcp_retry_send"),
  );
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls.filter((c) => c.cmd === "mcp_retry_send").map((c) => c.args),
    ),
    [{ sendId: "group-report", members: ["b"] }],
  );
  assert.equal(await page.getByText(/审批|确认重试/).count(), 0);
});

test("MCP 旧授权仅含已移除工具时保持零权限，可按需开启单聊直发", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.mcp.clients = [
      { id: "old", name: "旧助手", keys: ["a"], days: 7, tools: [] },
    ];
  });
  await click("设置");
  await click("AI 与 MCP");
  await modal.getByText(/暂无可用工具，请编辑授权/).waitFor();
  await click("编辑授权");
  await modal.getByText(/旧授权中的工具已移除/).waitFor();
  const save = modal.getByRole("button", { name: "保存授权" });
  assert.ok(await save.isDisabled());
  const toggle = modal.getByRole("switch", { name: "允许直接发送单聊消息" });
  assert.equal(await toggle.getAttribute("aria-checked"), "false");
  await toggle.click();
  await modal.getByText(/部分发送权限缺少对应工具/).waitFor();
  await modal.locator(".mcp-tools summary").click();
  await modal.getByRole("checkbox", { name: /send_message/ }).check();
  await modal.locator(".mcp-grant-summary").getByText("单聊直发").waitFor();
  await save.click();
  await modal.getByRole("button", { name: "编辑授权" }).waitFor();
  const client = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(client.can_draft, true);
  assert.deepEqual(client.tools, ["send_message"]);
  assert.equal(client.can_group, false);
  assert.equal(client.can_attach, false);
});

test("下拉框在窄屏和深浅主题可完整展开并用键盘选择", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => (window.mcp.enabled = true));
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  const period = page.getByLabel("授权有效期");
  for (const dark of [false, true]) {
    await page.setViewportSize(
      dark ? { width: 360, height: 560 } : { width: 1080, height: 720 },
    );
    await page.evaluate(
      (d) => document.documentElement.classList.toggle("dark", d),
      dark,
    );
    await period.scrollIntoViewIfNeeded();
    const style = await period.evaluate((el) => {
      const s = getComputedStyle(el);
      return {
        fits:
          el.clientHeight >=
          parseFloat(s.lineHeight) +
            parseFloat(s.paddingTop) +
            parseFloat(s.paddingBottom),
        popup: s.appearance === "base-select",
        contrast: s.color !== s.backgroundColor,
        background: s.backgroundColor,
      };
    });
    assert.ok(style.fits && style.contrast);
    if (!style.popup) continue;
    await period.click();
    const option = period.locator("option[value=week]");
    await option.waitFor();
    const visible = await option.evaluate((el, background) => {
      const rect = el.getBoundingClientRect();
      const s = getComputedStyle(el);
      return (
        rect.left >= 0 &&
        rect.right <= innerWidth &&
        rect.top >= 0 &&
        rect.bottom <= innerHeight &&
        s.backgroundColor === background &&
        s.color !== s.backgroundColor
      );
    }, style.background);
    assert.ok(visible);
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Enter");
    assert.equal(await period.inputValue(), dark ? "day" : "hour");
    await period.click();
    await page.keyboard.press("Escape");
    assert.ok(await period.isVisible());
  }
});

test("窄窗口的长部门名不盖住箭头，展开后可换行查看", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => window.presence("native"));
  await page.setViewportSize({ width: 390, height: 600 });
  await click("返回主页");
  await click("联系人");
  const filter = page.getByLabel("按分组筛选");
  await filter.waitFor();
  const custom = await filter.evaluate((el) => {
    if (!el.querySelector("selectedcontent")) return false;
    el.options[1].text = "研发部门界面设计组-A".repeat(12);
    el.selectedIndex = 1;
    return true;
  });
  if (!custom) return;
  assert.ok(
    await filter.evaluate((el) => {
      const label = el.querySelector("selectedcontent");
      return (
        label.scrollWidth > label.clientWidth &&
        getComputedStyle(label).textOverflow === "ellipsis" &&
        el.scrollWidth <= el.clientWidth + 1
      );
    }),
  );
  await filter.click();
  const option = filter.locator("option").nth(1);
  await option.waitFor();
  assert.ok(
    await option.evaluate((el) => {
      const rect = el.getBoundingClientRect();
      return (
        rect.left >= 0 &&
        rect.right <= innerWidth &&
        rect.height > 40 &&
        el.scrollWidth <= el.clientWidth + 1
      );
    }),
  );
});
