import { useMemo, useState, type ReactNode } from "react";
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
export function DepartmentTree({
  people,
  searching,
  row,
}: {
  people: Contact[];
  searching: boolean;
  row: (p: Contact) => ReactNode;
}) {
  const [collapsed, setCollapsed] = useState(new Set<string>());
  const [limits, setLimits] = useState(new Map<string, number>());
  const roots = useMemo(() => tree(people), [people]);
  function branches(nodes: Map<string, Branch>, depth: number): ReactNode {
    return [...nodes.values()]
      .sort(
        (a, b) =>
          Number(a.name === "未分组") - Number(b.name === "未分组") ||
          a.name.localeCompare(b.name, "zh"),
      )
      .map(({ name, path, children, members, online, total }) => {
        const id = depth + ":" + path;
        const expanded = searching || !collapsed.has(id);
        const limit = limits.get(id) ?? page;
        return (
          <div className="contact-section" key={id} data-depth={depth}>
            <button
              className="department-heading"
              title={path + " · 在线 " + online + " 人，共 " + total + " 人"}
              aria-expanded={expanded}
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
            {expanded && (
              <>
                {members.slice(0, limit).map(row)}
                {limit < members.length && (
                  <button
                    className="department-more"
                    onClick={() =>
                      setLimits(new Map(limits).set(id, limit + page))
                    }
                  >
                    再显示 {Math.min(page, members.length - limit)} 人
                  </button>
                )}
                {branches(children, depth + 1)}
              </>
            )}
          </div>
        );
      });
  }
  return branches(roots, 0);
}
