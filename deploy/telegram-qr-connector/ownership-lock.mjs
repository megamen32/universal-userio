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

function admission(directory, own, opposing) {
  const mutex = lock(directory, 'admission-mutex.lock');
  if (!mutex) return null;
  let other;
  try {
    other = lock(directory, opposing + '-admission.lock');
    if (!other) return null;
    return lock(directory, own + '-admission.lock', true);
  } finally { other?.(); mutex(); }
}
export function acquireUnknownAdmission(directory) { return admission(directory, 'unknown', 'rust'); }
export function acquireRustAdmission(directory) { return admission(directory, 'rust', 'unknown'); }
export function acquireAccountLock(directory, account) {
  if (!/^telegram:[1-9][0-9]*$/.test(account)) throw Error('telegram_account_identity_required');
  return lock(directory, 'account-' + createHash('sha256').update(account).digest('hex') + '.lock');
}
