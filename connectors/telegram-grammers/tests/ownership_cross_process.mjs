import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { once } from 'node:events';
import assert from 'node:assert/strict';

const root = mkdtempSync(join(tmpdir(), 'userio-owner-fixture-'));
const fixture = resolve('tests/ownership_process.mjs');
const binary = resolve('target/debug/examples/ownership_process');
const args = (kind, account = 'telegram:123', key = '11') => [root, kind, account, key];
const launch = (language, ...a) => spawn(language === 'node' ? process.execPath : binary,
  language === 'node' ? [fixture, ...a] : a, {stdio: ['pipe', 'pipe', 'inherit']});
async function hold(language, ...a) {
  const p = launch(language, ...a);
  const [data] = await once(p.stdout, 'data');
  assert.equal(data.toString().trim(), 'held');
  return p;
}
function attempt(language, ...a) {
  return spawnSync(language === 'node' ? process.execPath : binary,
    language === 'node' ? [fixture, ...a] : a, {input: '', encoding: 'utf8'}).status;
}
async function stop(p, signal = 'SIGTERM') {
  p.kill(signal);
  await once(p, 'exit');
}
try {
  for (const [first, second] of [['node','rust'], ['rust','node']]) {
    let p = await hold(first, ...args('account'));
    assert.notEqual(attempt(second, ...args('account')), 0, `${first} must fence ${second}`);
    assert.equal(attempt(second, ...args('account', 'telegram:456', '22')), 0);
    assert.notEqual(attempt(second, ...args('account', 'telegram:456', '11')), 0, 'key fence');
    await stop(p, 'SIGKILL');
    assert.equal(attempt(second, ...args('account')), 0, 'crash releases account and key');
    p = await hold(first, ...args(first === 'node' ? 'unknown' : 'rust'));
    assert.notEqual(attempt(second, ...args(first === 'node' ? 'rust' : 'unknown')), 0, 'admission fence');
    await stop(p, 'SIGKILL');
    assert.equal(attempt(second, ...args(first === 'node' ? 'rust' : 'unknown')), 0, 'crash releases admission');
  }
  console.log('cross-process ownership: PASS');
} finally { rmSync(root, {recursive:true, force:true}); }
