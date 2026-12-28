import type { Contact } from "@/types/session";

// The store replaces a Contact on profile or presence changes. Cache only
// its grouping data; an old address can then be collected with its contact.
const paths = new WeakMap<Contact, { department: string; parts: string[] }>();
const defaults = new Set(["内网通联系人", "内网通", "uTalk", "未分组"]);
export function groupPath(p: Contact) {
  const cached = paths.get(p);
  if (cached) return cached;
  const value = p.group?.trim();
  const parts =
    !value || defaults.has(value)
      ? []
      : value
          .split("/")
          .map((s) => s.trim())
          .filter(Boolean);
  const department = parts.join("/");
  // The tree has at most three levels. A local category is a single label,
  // even if its name contains slashes. Keep the full original department
  // available to the search and group filter in either case.
  if (parts.length > 3) parts.push(parts.splice(2).join("/"));
  const manual = p.details?.category.trim();
  const path = {
    department,
    parts: manual ? [manual] : parts.length ? parts : ["未分组"],
  };
  paths.set(p, path);
  return path;
}

export const department = (p: Contact) => groupPath(p).department;
export const contactGroup = (p: Contact) =>
  p.details?.category.trim() || department(p) || "未分组";
export function belongsToGroup(p: Contact, name: string) {
  const path = department(p);
  return (
    contactGroup(p) === name || path === name || path.startsWith(name + "/")
  );
}

// Keep address-scoped history and local notes intact. A previous address
// with a saved profile must not appear as a second device in the directory.
export function directoryContacts(peers: Record<string, Contact>) {
  const rows: Contact[] = [];
  const devices = new Set<string>();
  for (const p of Object.values(peers)) {
    if (p.seat || !(p.online || p.details || p.remembered)) continue;
    rows.push(p);
    if (p.nwt_uid && (p.online || p.remembered)) devices.add(p.nwt_uid);
  }
  return devices.size
    ? rows.filter(
        (p) =>
          p.online || p.remembered || !p.nwt_uid || !devices.has(p.nwt_uid),
      )
    : rows;
}

const collate = new Intl.Collator("zh");
export function categories(rows: Contact[]) {
  const result = new Set<string>();
  const seen = new Set<string>();
  for (const p of rows) {
    if (p.details?.category) result.add(p.details.category);
    const path = department(p);
    if (!path || seen.has(path)) continue;
    seen.add(path);
    const parts = path.split("/");
    for (let i = 1; i <= Math.min(3, parts.length); i++)
      result.add(parts.slice(0, i).join("/"));
    result.add(path);
  }
  return Array.from(result).sort(collate.compare);
}
