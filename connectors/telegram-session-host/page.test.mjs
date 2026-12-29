import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';

const page=readFileSync(new URL('./src/account-link.html',import.meta.url),'utf8');
const script=page.split('<script nonce="__NONCE__">')[1].split('</script>')[0];

// Drive the actual inline script with a deterministic clock, without a browser install.
function fixture(responses,hash=''){
  const nodes=new Map(), calls=[];
  const node=id=>{
    if(!nodes.has(id))nodes.set(id,{classList:{toggle(){}},removeAttribute(){}});
    return nodes.get(id);
  };
  let timer,visible;
  runInNewContext(script,{
    URLSearchParams,AbortSignal,location:{search:'',hash},history:{replaceState(){}},
    document:{getElementById:node,querySelector:node,querySelectorAll:()=>[],visibilityState:'visible',
      addEventListener:(_,fn)=>{visible=fn}},
    setTimeout(fn,ms){timer={fn,ms}},clearTimeout(){timer=null},
    async fetch(path){
      calls.push(path.slice(2));
      const next=responses.shift();
      if(!next)throw Error();
      return {ok:typeof next==='object',status:next,json:async()=>next};
    },
  });
  const settle=()=>new Promise(resolve=>setImmediate(resolve));
  return {node,calls,settle,visible,delay:()=>timer?.ms,async tick(){timer.fn();await settle()}};
}

const waiting={request_id:'fixture',state:'awaiting_person',consent:true,image:'synthetic'};

test('status backs off, keeps the QR, resets on success and stops on refusal',async()=>{
  const f=fixture([waiting,0,429,500,502,503,504,waiting,404]);
  await f.settle();
  for(const ms of [1000,2000,4000,8000,10000,10000]){
    await f.tick();
    assert.equal(f.delay(),ms);
    assert.equal(f.node('scan').hidden,false);
    assert.equal(f.node('notice').textContent,'Нет связи, пробуем снова');
  }
  await f.tick();
  assert.equal(f.delay(),1800);
  await f.tick();
  f.visible();
  assert.equal(f.delay(),undefined);
  assert.equal(f.calls.length,9);
  assert.match(f.node('notice').textContent,/Ссылка недоступна/);
});

test('an already consumed claim tells the person how to start again',async()=>{
  const f=fixture([0,403],'#fixture');
  await f.settle();
  await f.tick();
  assert.deepEqual(f.calls,['claim','claim']);
  assert.match(f.node('notice').textContent,/заново в приложении/);
  assert.equal(f.delay(),undefined);
});

for(const action of ['consent','password','cancel','revoke']){
  test(`lost ${action} response leads only to status reads`,async()=>{
    const f=fixture([waiting,0,{state:'disconnected',reason:'logout_pending'},waiting]);
    await f.settle();
    if(action==='password')f.node('form').onsubmit({preventDefault(){}});
    else f.node(action).onclick();
    await f.settle();
    await f.tick();
    await f.tick();
    assert.deepEqual(f.calls,['status',action,'status','status']);
  });
}
