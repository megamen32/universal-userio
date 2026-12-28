import assert from 'node:assert/strict';
import test from 'node:test';
import { readOwnReaction, setOwnReaction, scopedReactionTarget } from './message-reaction.mjs';

const api={messages:{SendReaction:class{constructor(args){Object.assign(this,args)}}},
  ReactionEmoji:class{constructor(args){Object.assign(this,args);this.className='ReactionEmoji'}}};
function fixture() {
  const calls=[];
  const message={id:77,reactions:{results:[{reaction:{className:'ReactionEmoji',emoticon:'👍'},count:5}]}};
  const client={async getMessages(peer,{ids}) {assert.equal(peer,'exact-peer');assert.deepEqual(ids,[77]);return [message]},
    async invoke(req){calls.push(req);message.reactions={results:req.reaction.map(reaction=>({reaction,chosenOrder:0,count:1}))};throw new Error('dropped acknowledgement')}};
  return {client,api,peer:'exact-peer',messageId:77,emoji:'👍',message,calls};
}
test('exact target cannot be overwritten by label, embedded peer or account',()=>{
  assert.deepEqual(scopedReactionTarget({account_id:'telegram:1',chat_id:'123',message_id:'telegram:1|123:77',emoji:'👍'}),{accountId:'telegram:1',peerId:'123',messageId:77,emoji:'👍'});
  for(const payload of [{account_id:'telegram:2',chat_id:'123',message_id:'telegram:1|123:77',emoji:'👍'},{account_id:'telegram:1',chat_id:'456',message_id:'123:77',emoji:'👍'},{chat:'display name',message_id:'77',emoji:'👍'}])assert.throws(()=>scopedReactionTarget(payload));
});
test('aggregate reaction is not own reaction; dropped ACK recovers exact choice',async()=>{
  const f=fixture();
  assert.deepEqual(await readOwnReaction(f),[]);
  assert.deepEqual(await setOwnReaction(f),['👍']);
  assert.equal(f.calls.length,1);
  assert.deepEqual(await setOwnReaction(f),['👍']);
  assert.equal(f.calls.length,1);
  assert.deepEqual(await setOwnReaction({...f,emoji:''}),[]);
  assert.equal(f.calls.length,2);
});
test('unscoped or partial native response cannot be proof',async()=>{
  const f=fixture();
  f.message.id=78;assert.equal(await readOwnReaction(f),null);
  f.message.id=77;f.message.reactions.min=true;assert.equal(await readOwnReaction(f),null);
  await assert.rejects(setOwnReaction(f));assert.equal(f.calls.length,0);
});
