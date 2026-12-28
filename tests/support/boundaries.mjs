// 功能目录之间的依赖边界。src/features/<名称> 只能通过下面登记的公开模块被其他
// 功能或 app 引用；共享的逻辑、hook 和组件放在 src/lib、src/hooks、
// src/components 或 src/stores，这些目录不能反过来引用 features 或 app。
// 单独运行：node tests/support/boundaries.mjs
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, normalize, relative } from "node:path";
import { fileURLToPath } from "node:url";

const src = join(dirname(fileURLToPath(import.meta.url)), "../../src");

/** Modules another feature (or the app shell) may import. Add one only for a
 *  screen or panel meant to be embedded; move shared helpers out instead. */
export const publicModules = new Set([
  "chat/Conversation",
  "chat/Outbox",
  "contacts/ContactEditor",
  "contacts/Contacts",
  "contacts/Directory",
  "groups/GroupRoster",
  "groups/RoomActions",
  "groups/RoomForm",
  "history/HistoryDate",
  "history/Library",
  "history/Reminders",
  "mcp/McpPanel",
  "settings/LockScreen",
  "settings/Preferences",
  "settings/Relocation",
  "settings/SettingsPage",
  "transfers/TransferCenter",
]);

const shared = ["api", "components", "hooks", "lib", "stores", "types"];

function walk(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory()
      ? walk(join(dir, e.name))
      : /\.tsx?$/.test(e.name)
        ? [join(dir, e.name)]
        : [],
  );
}

/** Resolve an import to a path below src/, or null for packages. */
function target(file, spec) {
  if (spec.startsWith("@/")) return spec.slice(2);
  if (spec.startsWith("."))
    return relative(src, normalize(join(dirname(file), spec)));
  return null;
}

export function violations() {
  const found = [];
  for (const file of walk(src)) {
    const from = relative(src, file).split("/");
    const text = readFileSync(file, "utf8");
    for (const [, spec] of text.matchAll(
      /(?:\bfrom\s*|\bimport\s*\(\s*|^import\s+)["']([^"']+)["']/gm,
    )) {
      const to = target(file, spec)
        ?.replace(/\.(tsx?|css)$/, "")
        .split("/");
      if (!to) continue;
      const where = from.join("/") + " → " + spec;
      if (shared.includes(from[0]) && (to[0] === "features" || to[0] === "app"))
        found.push(where + "（共享目录不能引用 " + to[0] + "）");
      else if (
        to[0] === "features" &&
        !(from[0] === "features" && from[1] === to[1]) &&
        !publicModules.has(to.slice(1).join("/"))
      )
        found.push(where + "（不是公开模块）");
    }
  }
  return found;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const found = violations();
  for (const line of found) console.error(line);
  process.exit(found.length ? 1 : 0);
}
