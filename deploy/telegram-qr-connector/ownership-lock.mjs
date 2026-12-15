import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { closeSync, constants, fstatSync, mkdirSync, openSync } from 'node:fs';
import { join } from 'node:path';

function lock(directory, name, shared = false) {
  mkdirSync(directory, {recursive:true, mode:0o700});
  const fd = openSync(join(directory, name), constants.O_CREAT | constants.O_RDONLY | constants.O_NOFOLLOW, 0o600);
  let held = false;
  try {
    if (!fstatSync(fd).isFile()) throw Error('ownership_lock_not_regular');
    const result = spawnSync('/usr/bin/flock', [shared ? '--shared' : '--exclusive', '--nonblock', '--conflict-exit-code', '75', '3'],
      {stdio:['ignore','ignore','ignore',fd], timeout:2000});
    if (result.status === 75) return null;
    if (result.error || result.signal || result.status !== 0) throw Error('ownership_lock_unavailable');
    held = true;
    return () => { if (held) { held = false; closeSync(fd); } };
  } finally { if (!held) closeSync(fd); }
}

export function acquireUnknownAdmission(directory) { return lock(directory, 'migration-admission.lock'); }
export function acquireRustAdmission(directory) { return lock(directory, 'migration-admission.lock', true); }
export function acquireAccountLock(directory, account) {
  if (!/^telegram:[1-9][0-9]*$/.test(account)) throw Error('telegram_account_identity_required');
  return lock(directory, 'account-' + createHash('sha256').update(account).digest('hex') + '.lock');
}
