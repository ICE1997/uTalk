// Verify the Rust package graph without building or starting a client.
// Cross-platform; run on its own or through `pnpm check:frontend`.
//   node scripts/check-architecture.mjs
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

// Workspace packages each package may depend on (normal and build edges).
// Keep in step with the diagram in docs/architecture.md.
export const allowed = {
  "utalk-domain": [],
  "utalk-protocol": ["utalk-domain"],
  "utalk-core": ["utalk-domain", "utalk-protocol"],
  "utalk-storage": ["utalk-domain"],
  "utalk-service": ["utalk-domain", "utalk-core", "utalk-storage"],
  "utalk-cli": ["utalk-core", "utalk-service"],
  // The adapter and host share only the tool contract and endpoint naming.
  "utalk-mcp-contract": [],
  "utalk-mcp": ["utalk-mcp-contract"],
  "utalk-mcp-host": [
    "utalk-mcp-contract",
    "utalk-domain",
    "utalk-core",
    "utalk-storage",
    "utalk-service",
  ],
  utalk: [
    "utalk-domain",
    "utalk-core",
    "utalk-storage",
    "utalk-service",
    "utalk-mcp-host",
  ],
};

const RUNTIME = /^(tokio|rusty_enet|async-std)($|-)/;
const DESKTOP = /^tauri($|-)/;
const DATABASE = /^(sqlx|rusqlite|libsqlite3-sys)($|-)/;

function cargo(args, what) {
  const run = spawnSync("cargo", args, {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
  });
  if (run.status !== 0) {
    process.stderr.write(run.stderr ?? "");
    throw Error(`Cannot read ${what}`);
  }
  return run.stdout;
}

// `cargo tree --prefix none` prints one "name vX.Y.Z ..." line per package.
function tree(packages, edges, what) {
  const args = ["tree", "--locked", "--edges", edges, "--prefix", "none"];
  for (const name of packages) args.push("-p", name);
  return new Set(
    cargo(args, what)
      .split(/\r?\n/)
      .map((line) => line.split(" ")[0])
      .filter(Boolean),
  );
}

export function checkArchitecture() {
  const metadata = JSON.parse(
    cargo(
      ["metadata", "--locked", "--format-version", "1", "--no-deps"],
      "Cargo metadata",
    ),
  );
  const packages = metadata.packages;
  const names = new Set(packages.map((p) => p.name));
  const errors = [];
  for (const pkg of packages) {
    const name = pkg.name;
    if (!(name in allowed)) {
      errors.push(`Missing dependency rules for ${name}`);
      continue;
    }
    for (const dependency of pkg.dependencies) {
      if (dependency.kind === "dev") continue;
      const target = dependency.name;
      if (names.has(target) && !allowed[name].includes(target))
        errors.push(`Invalid dependency ${name} -> ${target}`);
      if (name !== "utalk" && DESKTOP.test(target))
        errors.push(`Desktop dependency in ${name}: ${target}`);
      if (name !== "utalk-storage" && DATABASE.test(target))
        errors.push(`Database dependency in ${name}: ${target}`);
      if (
        ["utalk-domain", "utalk-protocol", "utalk-mcp-contract"].includes(name) &&
        RUNTIME.test(target)
      )
        errors.push(`Runtime dependency in ${name}: ${target}`);
    }
  }

  // The codec, domain model and tool contract must also stay free of runtime
  // dependencies introduced transitively by another library's default features.
  const models = tree(
    ["utalk-domain", "utalk-protocol", "utalk-mcp-contract"],
    "normal",
    "the codec, domain and contract dependency graph",
  );
  for (const name of models)
    if (RUNTIME.test(name) || DESKTOP.test(name) || DATABASE.test(name))
      errors.push(`Domain, protocol or contract pulls in ${name}`);

  // Storage tests use domain events. The live socket integration lives in service.
  for (const name of tree(["utalk-storage"], "normal,dev", "the storage dependency graph"))
    if (/^utalk-/.test(name) && !["utalk-storage", "utalk-domain"].includes(name))
      errors.push(`Storage must build and test without networking: ${name}`);

  // Check the actual normal feature graph. Workspace builds can unify features
  // and conceal an accidental history dependency in standalone CLI builds.
  for (const name of tree(["utalk-cli"], "normal", "the command-line dependency graph"))
    if (name === "utalk-storage" || DESKTOP.test(name) || DATABASE.test(name))
      errors.push(`utalk-cli unexpectedly pulls in ${name}`);

  // The stdio adapter must never be able to open the database or drive the
  // engine: all record access goes through the authorizing desktop.
  for (const name of tree(["utalk-mcp"], "normal", "the MCP adapter dependency graph"))
    if (
      ["utalk-storage", "utalk-core", "utalk-service", "utalk-mcp-host"].includes(name) ||
      DESKTOP.test(name) ||
      DATABASE.test(name)
    )
      errors.push(`utalk-mcp unexpectedly pulls in ${name}`);

  // The MCP host runs inside the desktop but must not depend on it.
  if (names.has("utalk-mcp-host"))
    for (const name of tree(["utalk-mcp-host"], "normal,dev", "the MCP host dependency graph"))
      if (DESKTOP.test(name) || name === "utalk")
        errors.push(`utalk-mcp-host unexpectedly pulls in ${name}`);

  // History is encrypted at rest: the only SQLite library on any target,
  // including test and bench builds, must be the SQLCipher build.
  const sqlite = cargo(
    [
      "tree",
      "--locked",
      "--workspace",
      "--target",
      "all",
      "--edges",
      "normal,build,dev,features",
      "--invert",
      "libsqlite3-sys",
      "--prefix",
      "none",
    ],
    "the SQLite dependency graph",
  ).split(/\r?\n/);
  const versions = new Set(sqlite.filter((line) => /^libsqlite3-sys v/.test(line)));
  if (versions.size !== 1)
    errors.push(`Expected one libsqlite3-sys, found ${versions.size}: ${[...versions].join(", ")}`);
  if (!sqlite.some((line) => line.startsWith('libsqlite3-sys feature "bundled-sqlcipher"')))
    errors.push("libsqlite3-sys is not the bundled SQLCipher build");
  const workspace = cargo(
    [
      "tree",
      "--locked",
      "--workspace",
      "--target",
      "all",
      "--edges",
      "normal,build,dev",
      "--prefix",
      "none",
    ],
    "the workspace dependency graph",
  ).split(/\r?\n/);
  for (const line of workspace)
    if (/^(rusqlite|sqlite3-src|sqlite) /.test(line))
      errors.push(`Second SQLite binding in the workspace: ${line}`);

  if (errors.length) throw Error(errors.join("\n"));
  return packages.length;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    const count = checkArchitecture();
    console.log(
      `Verified ${count} Rust packages and domain, protocol, storage, CLI and MCP dependencies.`,
    );
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
