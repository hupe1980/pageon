import { accessSync, constants, statSync } from "node:fs";
import { createRequire } from "node:module";
import { delimiter, join, resolve } from "node:path";
import { PageonError } from "./errors.ts";

const PLATFORM = `pageon-${process.platform}-${process.arch}`;

/** The program that npm installed with this package, for this platform. */
export function installedBinary(): string | undefined {
  try {
    return createRequire(import.meta.url).resolve(`${PLATFORM}/bin/pageon`);
  } catch {
    return undefined;
  }
}

export function notInstalled(): PageonError {
  return new PageonError(
    `the pageon binary was not found: the package ${PLATFORM} is not installed\n` +
      "npm installs it with pageon on macOS (Apple silicon) and Linux (glibc), but not with --omit=optional; " +
      "elsewhere set PAGEON_BIN to a binary (https://hupe1980.github.io/pageon/docs/quick-start/)",
  );
}

/** The pageon program: `given`, `PAGEON_BIN`, the one installed with this package, then `PATH`. */
export function findBinary(given?: string): string {
  const named = given ?? process.env.PAGEON_BIN;
  if (named) {
    if (!isFile(named)) throw new PageonError(`the pageon binary was not found at ${named}`);
    if (!isExecutable(named)) throw new PageonError(`the pageon binary is not executable at ${named}`);
    return resolve(named);
  }
  const installed = installedBinary();
  if (installed) return installed;
  for (const directory of (process.env.PATH ?? "").split(delimiter)) {
    const path = join(directory, "pageon");
    if (directory && isFile(path) && isExecutable(path)) return resolve(path);
  }
  throw notInstalled();
}

function isFile(path: string): boolean {
  return statSync(path, { throwIfNoEntry: false })?.isFile() ?? false;
}

function isExecutable(path: string): boolean {
  try {
    accessSync(path, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}
