import { readFileSync, readdirSync } from "node:fs";
import { posix as path } from "node:path";
import ts from "typescript";
import { checkArchitecture } from "./check-architecture.mjs";

const read = (file) => readFileSync(file, "utf8");
function sources(root, extension) {
  return readdirSync(root, { recursive: true })
    .map((file) => path.join(root, file.replaceAll("\\", "/")))
    .filter((file) => extension.test(file));
}

// Only names cross this check. Parameter and result shape are checked at each TypeScript call site.
const main = read("src-tauri/src/main.rs");
const registration = main.match(/tauri::generate_handler!\[([\s\S]*?)\]/)?.[1];
if (!registration) throw Error("未找到 Tauri 命令注册表");
const registered = new Set(
  registration.split(",").map((item) => item.trim().split("::").at(-1)),
);
const emitted = new Set();
for (const file of sources("src-tauri/src", /\.rs$/)) {
  for (const match of read(file).matchAll(/\.emit\(\s*"([^"]+)"/g))
    emitted.add(match[1]);
}

const files = new Set(sources("src", /\.tsx?$/));
const dependencies = new Map();
const commands = new Set();
const events = new Set();
const errors = [];
const transport = "src/api/transport.ts";

function targetOf(file, specifier) {
  const local = specifier.startsWith("@/")
    ? path.join("src", specifier.slice(2))
    : specifier.startsWith(".")
      ? path.join(path.dirname(file), specifier)
      : undefined;
  if (!local) return;
  return ["", ".ts", ".tsx", "/index.ts", "/index.tsx"]
    .map((ext) => local + ext)
    .find((candidate) => files.has(candidate));
}

function checkFile(file) {
  const ast = ts.createSourceFile(
    file,
    read(file),
    ts.ScriptTarget.Latest,
    true,
  );
  const isApi = file.startsWith("src/api/");
  const isTypes = file.startsWith("src/types/");
  const imports = [];
  dependencies.set(file, imports);
  function report(node, message) {
    const { line } = ast.getLineAndCharacterOfPosition(node.getStart());
    errors.push(file + ":" + (line + 1) + " " + message);
  }
  function checkImport(node, specifier, dynamic = false) {
    const clause = node.importClause;
    const typeOnly = clause?.isTypeOnly || node.isTypeOnly;
    const target = targetOf(file, specifier);
    if (!typeOnly && !dynamic && target) imports.push(target);
    if (specifier.startsWith("@tauri-apps/api") && file !== transport) {
      const bindings = clause?.namedBindings;
      const environmentOnly =
        specifier === "@tauri-apps/api/core" &&
        !clause?.name &&
        bindings &&
        ts.isNamedImports(bindings) &&
        bindings.elements.every(
          (item) => (item.propertyName ?? item.name).text === "isTauri",
        );
      if (!environmentOnly)
        report(node, "Tauri 命令与事件应由 api/transport.ts 接入");
    }
    if (target === transport && !isApi) report(node, "请调用所属功能的 API");
    if (isTypes && (!typeOnly || !target?.startsWith("src/types/")))
      report(node, "共享类型只能引用其他共享类型");
    if (isApi && file !== transport && !target?.match(/^src\/(api|types)\//))
      report(node, "桌面接口不得依赖视图或状态模块");
    if (
      file.startsWith("src/stores/") &&
      (target?.endsWith(".tsx") || specifier === "react")
    )
      report(node, "状态模块不得依赖 React 视图");
  }
  function visit(node) {
    if (
      (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) &&
      node.moduleSpecifier
    )
      checkImport(node, node.moduleSpecifier.text);
    if (ts.isCallExpression(node)) {
      const arg = node.arguments[0];
      if (
        node.expression.kind === ts.SyntaxKind.ImportKeyword &&
        arg &&
        ts.isStringLiteral(arg)
      )
        checkImport(node, arg.text, true);
      if (
        isApi &&
        ts.isIdentifier(node.expression) &&
        ["query", "command", "subscription"].includes(node.expression.text)
      ) {
        const event = node.expression.text === "subscription";
        if (!arg || !ts.isStringLiteral(arg))
          report(node, "使用固定的命令或事件名称");
        else {
          (event ? events : commands).add(arg.text);
          if (!(event ? emitted : registered).has(arg.text))
            report(
              node,
              "Rust 端未找到" + (event ? "事件 " : "命令 ") + arg.text,
            );
        }
      }
    }
    ts.forEachChild(node, visit);
  }
  for (const statement of ast.statements) {
    if (
      isTypes &&
      !ts.isImportDeclaration(statement) &&
      !ts.isTypeAliasDeclaration(statement) &&
      !ts.isInterfaceDeclaration(statement) &&
      !(ts.isExportDeclaration(statement) && statement.isTypeOnly)
    )
      report(statement, "共享类型文件中不可定义运行时逻辑");
  }
  visit(ast);
}

const done = new Set();
function checkCycles(file, chain = []) {
  if (done.has(file)) return;
  const start = chain.indexOf(file);
  if (start >= 0) {
    errors.push("静态循环依赖 " + [...chain.slice(start), file].join(" → "));
    return;
  }
  for (const dependency of dependencies.get(file))
    checkCycles(dependency, [...chain, file]);
  done.add(file);
}

for (const file of files) checkFile(file);
for (const file of files) checkCycles(file);
if (!commands.size || !events.size) errors.push("没有检测到桌面命令或事件");

// The UI tests drive the real views through tests/support/desktop.mjs. A
// command the frontend calls must have a case there, or its view goes
// untested and the mock throws only when a test happens to reach it.
const mock = "tests/support/desktop.mjs";
const mocked = new Set(
  [...read(mock).matchAll(/case "([^"]+)":/g)].map((match) => match[1]),
);
for (const command of commands)
  if (registered.has(command) && !mocked.has(command))
    errors.push(mock + " 未模拟桌面命令 " + command);
let packages = 0;
try {
  packages = checkArchitecture();
} catch (error) {
  errors.push(error.message);
}
if (errors.length) {
  console.error(errors.join("\n"));
  process.exitCode = 1;
} else {
  console.log(
    "Checked",
    files.size,
    "modules,",
    commands.size,
    "commands,",
    events.size,
    "events and",
    packages,
    "Rust packages.",
  );
}
