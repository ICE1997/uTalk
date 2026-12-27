import { useEffect, useMemo, useState } from "react";
import type { Contact } from "./session";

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

function phonetic(item: Entry, romanize: Romanize) {
  if (item.phonetic !== undefined) return item.phonetic;
  const variants: string[] = [];
  for (const field of item.fields) {
    if (!/\p{Script=Han}/u.test(field)) {
      variants.push(compact(field));
      continue;
    }
    const parts = romanize(field, {
      toneType: "none",
      type: "array",
      nonZh: "consecutive",
      v: true,
    });
    variants.push(
      compact(parts.join("")),
      compact(
        parts.map((part) => (/^[a-z]+$/i.test(part) ? part[0] : part)).join(""),
      ),
    );
  }
  item.phonetic = variants.join("\n");
  return item.phonetic;
}

export function useContactSearch(query: string, recent: boolean) {
  const [module, load] = useState<typeof import("pinyin-pro")>();
  const term = fold(query.trim());
  const needsPinyin = /[a-z]/.test(term);
  useEffect(() => {
    if (!needsPinyin || module) return;
    let active = true;
    void import("pinyin-pro").then((lib) => {
      if (active) load(lib);
    });
    return () => {
      active = false;
    };
  }, [needsPinyin, module]);
  return useMemo(() => {
    const words = term.split(/\s+/);
    return (contact: Contact) => {
      if (!term) return true;
      const item = entry(contact);
      let last: string | undefined;
      return words.every((word) => {
        if (item.direct.includes(word)) return true;
        if (recent && contact.last) {
          last ??= contact.last.text.toLowerCase();
          if (last.includes(word)) return true;
        }
        return (
          !!module &&
          /[a-z]/.test(word) &&
          phonetic(item, module.pinyin).includes(compact(word))
        );
      });
    };
  }, [term, module, recent]);
}
