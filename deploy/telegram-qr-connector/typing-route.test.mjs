// Execute the existing /typing route body with a fake native client.
// The legacy server itself is not imported, started, or connected.
import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';

const source=readFileSync(new URL('./server.mjs',import.meta.url),'utf8');
const start=source.indexOf('  if (url.pathname === "/typing"');
const end=source.indexOf('  // REMOVE_AFTER',start);
assert.ok(start>=0 && end>start);
const AsyncFunction=Object.getPrototypeOf(async function(){}).constructor;
const route=new AsyncFunction('url','req','res','loginAuthorized','readJsonBody','liveSlots','Api',
    source.slice(start,end));

class SendMessageTypingAction {}
class SendMessageCancelAction {}
class SetTyping {constructor(fields){Object.assign(this,fields);}}
const Api={SendMessageTypingAction,SendMessageCancelAction,messages:{SetTyping}};

async function call(payload,{peer={className:'User'},accepted=true,authorized=true}={}){
    const calls=[];
    const item={accountId:'telegram:123',labelPeers:{idPeers:new Map([['456',peer]])},
        client:{invoke:async request=>{calls.push(request);return accepted;},
                getEntity:async value=>value}};
    let status,body;
    const res={writeHead:value=>{status=value;},end:value=>{body=JSON.parse(value);}};
    await route({pathname:'/typing'},{method:'POST',headers:{}},res,
        ()=>authorized,async()=>payload,new Map([['fixture',item]]),Api);
    return {status,body,calls};
}
const base={account_id:'telegram:123',peer_id:'456',thread_id:'70'};

test('legacy typing route start and cancel produce exact native command and receipt',async()=>{
    for(const active of [true,false]){
        const result=await call({...base,active});
        assert.equal(result.status,200);
        assert.equal(result.calls.length,1);
        assert.equal(result.calls[0].topMsgId,70);
        assert.ok(result.calls[0].action instanceof (active?SendMessageTypingAction:SendMessageCancelAction));
        assert.deepEqual(result.body,{ok:true,account_id:'telegram:123',peer_id:'456',
            thread_id:'70',active,provider_read_acknowledged:false});
    }
});
test('legacy broadcast refusal, lost acceptance and account mismatch are not success',async()=>{
    const broadcast=await call({...base,active:true},{peer:{className:'Channel',megagroup:false}});
    assert.equal(broadcast.status,400);
    assert.equal(broadcast.body.submitted,false);
    assert.equal(broadcast.calls.length,0);
    const falseAck=await call({...base,active:true},{accepted:false});
    assert.equal(falseAck.status,502);
    assert.equal(falseAck.body.submitted,'unknown');
    assert.equal(falseAck.calls.length,1);
    const foreign=await call({...base,account_id:'telegram:999',active:true});
    assert.equal(foreign.status,404);
    assert.equal(foreign.body.submitted,false);
    assert.equal(foreign.calls.length,0);
});
