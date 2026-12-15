const test = require('node:test');
const assert = require('node:assert/strict');
const root = process.env.GRAMJS_ROOT || '/opt/userio-telegram-qr/node_modules/telegram';
const {Api} = require(root);
const {BinaryReader} = require(root + '/extensions/BinaryReader');
const bigInt = require(require.resolve('big-integer', {paths:[root]}));

// Test-only projection: trustedId must originate from a fresh exact message,
// not from the poll update itself. No voter identities leave this function.
async function probe({client, peer, messageId, trustedId}) {
  if (!peer || !Number.isSafeInteger(messageId) || messageId < 1 || messageId > 2147483647) throw Error('invalid_scope');
  const response = await client.invoke(new Api.messages.GetPollResults({peer, msgId:messageId}));
  const updates = (response.updates || []).filter(u => u instanceof Api.UpdateMessagePoll);
  const evidence = {responseType:response.className, pollUpdates:updates.length,
    definitionPresent:updates.length === 1 && !!updates[0].poll,
    independentBinding:false, status:'unavailable'};
  if (updates.length !== 1 || trustedId == null || !updates[0].poll ||
      String(updates[0].pollId) !== String(trustedId) ||
      String(updates[0].poll.id) !== String(trustedId)) return evidence;
  evidence.independentBinding = true;
  return evidence;
}
const long = n => bigInt(n);
const text = s => new Api.TextWithEntities({text:s,entities:[]});
const poll = n => new Api.Poll({id:long(n),question:text('synthetic'),answers:[new Api.PollAnswer({text:text('option'),option:Buffer.from('a')})]});
const update = (id, definition = true) => new Api.UpdateMessagePoll({pollId:long(id),poll:definition?poll(id):undefined,results:new Api.PollResults({totalVoters:1,results:[new Api.PollAnswerVoters({option:Buffer.from('a'),voters:1})],recentVoters:[new Api.PeerUser({userId:long(99)})]})});
const envelope = rows => new Api.Updates({updates:rows,users:[],chats:[],date:1,seq:1});
const roundtrip = obj => new BinaryReader(obj.getBytes()).tgReadObject();
function clientFor(rows) { return {invoke:async request => {
  assert.ok(request instanceof Api.messages.GetPollResults);
  const decoded=roundtrip(request); assert.equal(decoded.msgId,7); assert.equal(decoded.peer.userId.toString(),'42');
  return roundtrip(envelope(rows));
}}; }
const peer = new Api.InputPeerUser({userId:long(42),accessHash:long(1)});
test('unsupported source has no independent binding, even with internally matching poll', async()=>{
  const result=await probe({client:clientFor([update(23)]),peer,messageId:7});
  assert.deepEqual(result,{responseType:'Updates',pollUpdates:1,definitionPresent:true,independentBinding:false,status:'unavailable'});
  assert.equal(JSON.stringify(result).includes('synthetic'),false);
});
test('trusted exact-source ID matches; mismatch, missing definition and ambiguity fail closed', async()=>{
  assert.equal((await probe({client:clientFor([update(23)]),peer,messageId:7,trustedId:'23'})).independentBinding,true);
  for (const [rows,id] of [[[update(23)],'24'],[[update(23,false)],'23'],[[update(23),update(23)],'23'],[[],'23']]) {
    const r=await probe({client:clientFor(rows),peer,messageId:7,trustedId:id});
    assert.equal(r.independentBinding,false); assert.equal(r.status,'unavailable');
  }
});
test('invalid scopes never invoke a sender', async()=>{
  let calls=0; const client={invoke:async()=>{calls++;}};
  await assert.rejects(probe({client,peer:null,messageId:7}),/invalid_scope/);
  await assert.rejects(probe({client,peer,messageId:0}),/invalid_scope/);
  assert.equal(calls,0);
});
