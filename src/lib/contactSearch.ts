import { useEffect, useMemo, useState } from "react";
import type { Contact } from "@/types/session";

type Romanize = typeof import("pinyin-pro").pinyin;
type Entry = { fields: string[]; direct: string; phonetic?: string };
// A peer update replaces its Contact. Avoid retaining a departed device or its
// previous name in a long-running client.
const index = new WeakMap<Contact, Entry>();
const fold = (s: string) => s.normalize("NFKC").toLowerCase();
const compact = (s: string) => s.replace(/[\s./_-]+/g, "");

function entry(contact: Contact) {
  let item = index.get(contact);
  if (!item) {
    const fields = [
      contact.nick,
      contact.details?.alias,
      contact.details?.category,
      contact.group,
      ...(contact.seat ? [] : [contact.host, contact.user, contact.addr]),
    ]
      .filter((value): value is string => !!value)
      .map(fold);
    item = { fields, direct: fields.join("\n") };
    index.set(contact, item);
  }
  return item;
}

function phonetic(item: Entry, romanize: Romanize, cache: Map<string, string>) {
  if (item.phonetic !== undefined) return item.phonetic;
  const variants: string[] = [];
  for (const field of item.fields) {
    if (!/\p{Script=Han}/u.test(field)) {
      variants.push(compact(field));
      continue;
    }
    let spelling = cache.get(field);
    if (spelling === undefined) {
      const parts = romanize(field, {
        toneType: "none",
        type: "array",
        nonZh: "consecutive",
        v: true,
      });
      const initials = parts.map((part) =>
        /^[a-z]+$/i.test(part) ? part[0] : part,
      );
      spelling = compact(parts.join("")) + "\n" + compact(initials.join(""));
      cache.set(field, spelling);
    }
    variants.push(spelling);
  }
  item.phonetic = variants.join("\n");
  return item.phonetic;
}

type Pinyin = typeof import("pinyin-pro");
// Loaded once on first use and shared by every search box.
let pinyin: Pinyin | undefined;
let loading: Promise<Pinyin> | undefined;
/** Start loading the pinyin table, e.g. when a search box gets focus. */
export function preloadPinyin() {
  loading ??= import("pinyin-pro").then((lib) => (pinyin = lib));
  return loading;
}

// 调用方先按协议、在线状态及授权范围确定候选人。仅会话列表允许匹配最近消息。
export function useContactSearch(query: string, recent = false) {
  const [module, load] = useState(pinyin);
  const term = fold(query.trim());
  const needsPinyin = /[a-z]/.test(term);
  useEffect(() => {
    if (!needsPinyin || module) return;
    let active = true;
    void preloadPinyin().then((lib) => {
      if (active) load(lib);
    });
    return () => {
      active = false;
    };
  }, [needsPinyin, module]);
  return useMemo(() => {
    const words = term.split(/\s+/).map((word) => ({
      word,
      spelling: /[a-z]/.test(word) ? compact(word) : "",
    }));
    return (contacts: Contact[]) => {
      if (!term) return contacts;
      // Departments are shared by many people. Reuse each spelling during
      // this scan only, so there is no unbounded cache of former names.
      const cache = new Map<string, string>();
      return contacts.filter((contact) => {
        const item = entry(contact);
        let last: string | undefined;
        return words.every(({ word, spelling }) => {
          if (item.direct.includes(word)) return true;
          if (recent && contact.last) {
            last ??= contact.last.text.toLowerCase();
            if (last.includes(word)) return true;
          }
          if (!spelling) return false;
          // Until the table loads, a spelled word does not narrow the list:
          // the rest of the query filters now, and the spelling once loaded.
          return (
            !module || phonetic(item, module.pinyin, cache).includes(spelling)
          );
        });
      });
    };
  }, [term, module, recent]);
}
