import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { acquireSessionLock } from "../deploy/telegram-qr-connector/session-lock.mjs";

test("a different process cannot acquire the same key until the owner dies", async () => {
  const dir = mkdtempSync(join(tmpdir(), "userio-lock-test-"));
  const moduleUrl = new URL("../deploy/telegram-qr-connector/session-lock.mjs", import.meta.url);
  const child = spawn(process.execPath, ["--input-type=module", "-e",
    `import {acquireSessionLock} from ${JSON.stringify(moduleUrl.href)};
      if (!acquireSessionLock(process.argv[1], Buffer.alloc(256, 7))) process.exit(42);
      process.stdout.write("held\\n"); setInterval(()=>{}, 1000);`, dir]);
  const exited = once(child, "exit");
  try {
    const ready = await Promise.race([once(child.stdout,"data").then(([d])=>d.toString()), exited.then(()=>null)]);
    assert.equal(ready, "held\n");
    assert.equal(acquireSessionLock(dir, Buffer.alloc(256, 7)), null);
    const different = acquireSessionLock(dir, Buffer.alloc(256, 8));
    assert.equal(typeof different, "function");
    different();
    child.kill("SIGKILL");
    await exited;
    const successor = acquireSessionLock(dir, Buffer.alloc(256, 7));
    assert.equal(typeof successor, "function");
    successor();
    successor();
  } finally {
    if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
    await exited;
    rmSync(dir, { recursive: true, force: true });
  }
});

