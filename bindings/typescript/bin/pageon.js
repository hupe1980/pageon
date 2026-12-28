#!/usr/bin/env node
// `npx pageon …`: runs the binary that npm installed for this platform.
import { spawn } from "node:child_process";
import { installedBinary, notInstalled } from "../dist/binary.js";

// Never a `pageon` from PATH: under npx that is this file.
const binary = process.env.PAGEON_BIN || installedBinary();
if (!binary) {
  console.error(notInstalled().message);
  process.exit(127);
}
const child = spawn(binary, process.argv.slice(2), { stdio: "inherit" });
// Ctrl+C reaches the browser by itself; it decides when to exit.
process.on("SIGINT", () => {});
for (const signal of ["SIGTERM", "SIGHUP"]) process.on(signal, () => child.kill(signal));
child.on("error", (error) => {
  console.error(`pageon did not start: ${error.message}`);
  process.exit(126);
});
child.on("exit", (status, signal) => {
  if (!signal) process.exit(status);
  process.removeAllListeners(signal);
  process.kill(process.pid, signal);
});
