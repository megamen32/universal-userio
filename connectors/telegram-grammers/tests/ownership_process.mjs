import { acquireUnknownAdmission, acquireRustAdmission, acquireAccountLock } from '../../../deploy/telegram-qr-connector/ownership-lock.mjs';
import { acquireSessionLock } from '../../../deploy/telegram-qr-connector/session-lock.mjs';

const [directory, kind, account, key] = process.argv.slice(2);
const release = [];
try {
  const take = value => { if (!value) throw Error('busy'); release.push(value); };
  if (kind === 'unknown') take(acquireUnknownAdmission(directory));
  else if (kind === 'rust') take(acquireRustAdmission(directory));
  else { take(acquireAccountLock(directory, account)); take(acquireSessionLock(directory, Buffer.alloc(256, parseInt(key, 16)))); }
  console.log('held');
  process.stdin.resume();
  process.stdin.on('end', () => { for (const close of release.reverse()) close(); });
} catch { for (const close of release.reverse()) close(); process.exitCode = 1; }
