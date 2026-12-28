import assert from 'node:assert/strict'
import test from 'node:test'
import {stageWithCounterRead} from './upload-counter-read.mjs'

test('lost upload receipt recovers the same staged file without another write', async () => {
  let writes = 0
  const receipt = {upload_id:'upload_a',filename:'report.txt',size:7,mime_type:'text/plain',state:'staged'}
  const value = await stageWithCounterRead(async () => {writes++;throw new Error('lost response')},
    async () => receipt,{filename:'report.txt',size:7,mime_type:'text/plain'})
  assert.equal(value.upload_id,'upload_a')
  assert.equal(writes,1)
})

test('proven absence retries the same write once, while a mismatched receipt never retries', async () => {
  const receipt = {upload_id:'upload_a',filename:'report.txt',size:7,mime_type:'text/plain',state:'staged'}
  const expected={filename:'report.txt',size:7,mime_type:'text/plain'}
  let writes=0
  const write=async () => {if (++writes===1) throw new Error('before write');return receipt}
  assert.equal((await stageWithCounterRead(write,async () => ({state:'absent'}),expected)).upload_id,'upload_a')
  assert.equal(writes,2)
  writes=0
  await assert.rejects(stageWithCounterRead(async () => {writes++;throw new Error('lost')},
    async () => ({...receipt,filename:'wrong'}),expected))
  assert.equal(writes,1)
})
