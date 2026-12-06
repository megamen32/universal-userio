import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { closeSync, constants, fstatSync, mkdirSync, openSync } from "node:fs";
import { join } from "node:path";

// flock(2) belongs to the shared open file description. The helper locks the
// inherited descriptor; Node retains it for the lifetime of the connection.
// Never unlink a lock file: a second inode would bypass a held lock.
export function acquireSessionLock(directory, authKey) {
  if (!Buffer.isBuffer(authKey) || authKey.length !== 256) throw Error("telegram_session_key_invalid");
  const id = createHash("sha256").update(authKey).digest("hex");
  return acquireNamedLock(directory, id);
}

export function acquireSlotLock(directory, slot) {
  return acquireNamedLock(directory, `slot-${String(slot)}`);
}

function acquireNamedLock(directory, id) {
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  const fd = openSync(join(directory, id + ".lock"), constants.O_CREAT | constants.O_RDONLY | constants.O_NOFOLLOW, 0o600);
  let held = false;
  try {
    if (!fstatSync(fd).isFile()) throw Error("telegram_session_lock_not_regular");
    const result = spawnSync("/usr/bin/flock", ["--nonblock", "--conflict-exit-code", "75", "3"],
      { stdio: ["ignore", "ignore", "ignore", fd], timeout: 2000 });
    if (result.status === 75) return null;
    if (result.error || result.signal || result.status !== 0) throw Error("telegram_session_lock_unavailable");
    held = true;
    return () => {
      if (held) {
        held = false;
        closeSync(fd);
      }
    };
  } finally {
    // Until successfully acquired no caller owns this descriptor.
    if (!held) closeSync(fd);
  }
}

