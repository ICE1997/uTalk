import { useMemo, useState, type ReactNode } from "react";
import { WindowedRows } from "./WindowedRows";
import { ChevronRight } from "lucide-react";
import { department, type Contact } from "./session";

type Branch = {
  name: string;
  path: string;
  children: Map<string, Branch>;
  members: Contact[];
  online: number;
  total: number;
};

function tree(people: Contact[]) {
  const roots = new Map<string, Branch>();
  for (const person of people) {
    const manual = person.details?.category.trim();
    const parts = manual
      ? [manual]
      : (department(person) || "未分组").split("/");
    // Cap nesting even for legacy clients with arbitrary group strings.
    if (parts.length > 3) parts.push(parts.splice(2).join("/"));
    let nodes = roots;
    for (let i = 0; i < parts.length; i++) {
      const name = parts[i];
      let node = nodes.get(name);
      if (!node) {
        node = {
          name,
          path: parts.slice(0, i + 1).join("/"),
          children: new Map(),
          members: [],
          online: 0,
          total: 0,
        };
        nodes.set(name, node);
      }
      node.total++;
      if (person.online) node.online++;
      if (i === parts.length - 1) node.members.push(person);
      nodes = node.children;
    }
  }
  return roots;
}

const page = 60;
const collate = new Intl.Collator("zh-CN", { numeric: true });
type Line = {
  id: string;
  depth: number;
  branch: Branch;
} & (
  | { kind: "heading"; expanded: boolean }
  | { kind: "member"; person: Contact }
  | { kind: "more"; limit: number }
);
const keyOf = (line: Line) => line.id;
const estimate = (line: Line) => (line.kind === "member" ? 68 : 36);
export function DepartmentTree({
  people,
  searching,
  row,
  viewport,
}: {
  people: Contact[];
  searching: boolean;
  row: (p: Contact) => ReactNode;
  viewport: HTMLElement | null;
}) {
  const [collapsed, setCollapsed] = useState(new Set<string>());
  const [limits, setLimits] = useState(new Map<string, number>());
  const roots = useMemo(() => tree(people), [people]);
  // A tree with hundreds of small departments needs one shared scroll window.
  const lines = useMemo(() => {
    const result: Line[] = [];
    function visit(nodes: Map<string, Branch>, depth: number) {
      const sorted = [...nodes.values()].sort(
        (a, b) =>
          Number(a.name === "未分组") - Number(b.name === "未分组") ||
          collate.compare(a.name, b.name),
      );
      for (const branch of sorted) {
        const id = depth + ":" + branch.path;
        const expanded = searching || !collapsed.has(id);
        result.push({ kind: "heading", id, depth, branch, expanded });
        if (!expanded) continue;
        const limit = limits.get(id) ?? page;
        for (const person of branch.members.slice(0, limit))
          result.push({
            kind: "member",
            id: "peer:" + person.key,
            depth,
            branch,
            person,
          });
        if (limit < branch.members.length)
          result.push({ kind: "more", id: "more:" + id, depth, branch, limit });
        visit(branch.children, depth + 1);
      }
    }
    visit(roots, 0);
    return result;
  }, [roots, collapsed, limits, searching]);
  function render(line: Line) {
    const {
      id,
      depth,
      branch: { name, path, online, total, members },
    } = line;
    return (
      <div className="contact-section" key={id} data-depth={depth}>
        {line.kind === "member" ? (
          row(line.person)
        ) : line.kind === "more" ? (
          <button
            className="department-more"
            onClick={() =>
              setLimits(
                new Map(limits).set(depth + ":" + path, line.limit + page),
              )
            }
          >
            再显示 {Math.min(page, members.length - line.limit)} 人
          </button>
        ) : (
          <button
            className="department-heading"
            title={path + " · 在线 " + online + " 人，共 " + total + " 人"}
            aria-expanded={line.expanded}
            disabled={searching}
            onClick={() => {
              const next = new Set(collapsed);
              if (!next.delete(id)) next.add(id);
              setCollapsed(next);
            }}
          >
            <ChevronRight className="size-3.5 shrink-0" />
            <strong className="truncate">{name}</strong>
            <span>
              {online} / {total}
            </span>
          </button>
        )}
      </div>
    );
  }
  return (
    <WindowedRows
      rows={lines}
      getKey={keyOf}
      estimate={estimate}
      viewport={viewport}
      render={render}
    />
  );
}
