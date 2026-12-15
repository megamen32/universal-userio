import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

test('startup before passive capture loads removes the legacy alarm without scheduling a sweep', async () => {
  const created = [], cleared = [], listeners = [];
  const chrome = { alarms: {
    create: name => created.push(name), clear: async name => cleared.push(name),
    onAlarm: { hasListener: fn => listeners.includes(fn), addListener: fn => listeners.push(fn) },
  }};
  const self = {};
  vm.runInNewContext(fs.readFileSync(new URL('../lib/chatgpt.js', import.meta.url), 'utf8'), { self, chrome });
  await self.ChatGPT.start();
  assert.deepEqual(created, []);
  assert.deepEqual(cleared, ['userio-gpt-sync']);
  assert.deepEqual(listeners, []);
});
