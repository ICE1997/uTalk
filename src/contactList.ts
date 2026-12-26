export type Card = { ip: string; name: string; department: string };
const maxBytes = 1024 * 1024;

export function validIp(ip: string) {
  const parts = ip.split(".");
  return (
    parts.length === 4 &&
    parts.every((s) => /^(0|[1-9]\d{0,2})$/.test(s) && Number(s) <= 255) &&
    ![0, 127].includes(Number(parts[0])) &&
    Number(parts[0]) < 224
  );
}

export async function readList(file: File) {
  if (file.size > maxBytes) throw Error("文件不能超过 1 MB");
  const bytes = new Uint8Array(await file.arrayBuffer());
  const bom = bytes[0] * 256 + bytes[1];
  const encoding =
    bom === 0xfffe ? "utf-16le" : bom === 0xfeff ? "utf-16be" : "utf-8";
  try {
    return new TextDecoder(encoding, { fatal: true }).decode(bytes);
  } catch {
    try {
      return new TextDecoder("gbk", { fatal: true }).decode(bytes);
    } catch {
      throw Error("无法识别文件编码，请另存为 UTF-8 CSV。");
    }
  }
}

// One record per line. Newlines and other control characters in names are invalid.
function columns(line: string, separator: string) {
  const fields: string[] = [];
  let value = "",
    quoted = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (ch === '"') {
      if (quoted && line[i + 1] === '"') {
        value += '"';
        i++;
      } else quoted = !quoted;
    } else if (ch === separator && !quoted) {
      fields.push(value.trim());
      value = "";
    } else value += ch;
  }
  if (quoted) throw Error("字段引号不完整");
  fields.push(value.trim());
  return fields;
}
function parse(text: string) {
  const cards: Card[] = [];
  if (text.length > maxBytes) throw Error("名单过长，请分批导入");
  const lines = text.trim().split(/\r\n|\n|\r/);
  if (!lines[0]) return cards;
  const separator = lines[0].includes("\t") ? "\t" : ",";
  const header = columns(lines[0], separator).map((s) =>
    s.toLowerCase().replace(/\s/g, ""),
  );
  let ipIndex = header.findIndex((h) =>
    ["ip", "ip地址", "ipv4", "地址"].includes(h),
  );
  const start = ipIndex === -1 ? 0 : 1;
  if (!start) ipIndex = validIp(header[1] ?? "") ? 1 : 0;
  const nameIndex = start
    ? header.findIndex((h) =>
        [
          "昵称",
          "姓名",
          "姓名/昵称",
          "name",
          "用户名",
          "联系人",
          "显示名称",
        ].includes(h),
      )
    : 1 - ipIndex;
  const groupIndex = start
    ? header.findIndex((h) =>
        ["部门", "分组", "部门分组", "department", "group"].includes(h),
      )
    : 2;
  if (nameIndex < 0) throw Error("请提供姓名或昵称列");
  const addresses = new Set<string>();
  for (let i = start; i < lines.length; i++) {
    if (!lines[i].trim()) continue;
    const row = columns(lines[i], separator);
    const ip = row[ipIndex] ?? "",
      name = row[nameIndex] ?? "";
    const department = (row[groupIndex] ?? "")
      .split("/")
      .map((s) => s.trim())
      .join("/");
    const prefix = "第 " + (i + 1) + " 行";
    if (!start && row.length > 3) throw Error(prefix + "超过三列，请添加列名");
    if (!validIp(ip)) throw Error(prefix + "的 IPv4 地址无效");
    if (addresses.has(ip)) throw Error(prefix + "的 IP 重复");
    if (
      !name ||
      Array.from(name).length > 64 ||
      /[\p{Cc}]/u.test(name + department)
    )
      throw Error(prefix + "的姓名或部门无效");
    const parts = department.split("/");
    if (
      department &&
      (parts.length > 3 || parts.some((s) => !s || Array.from(s).length > 32))
    )
      throw Error(prefix + "的部门最多三级，每级 1 至 32 字");
    cards.push({ ip, name, department });
    if (cards.length > 2048) throw Error("一次最多导入 2048 人");
    addresses.add(ip);
  }
  if (!cards.length) throw Error("请在列名下方添加联系人");
  return cards;
}
export function previewList(text: string) {
  try {
    return { cards: parse(text), error: "" };
  } catch (e) {
    return { cards: [], error: (e as Error).message };
  }
}
