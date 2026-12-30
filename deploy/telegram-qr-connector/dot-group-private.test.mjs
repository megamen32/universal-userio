import './dot-test-policy.mjs';
import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DotRelay,ROOM} from './dot-relay.mjs';
import {DotMirror} from './dot-mirror.mjs';
import {accessGroupSettings} from './dot-group-settings.mjs';
import {installGroupMemberPrivate,privateReplyClarifications} from './dot-group-private.mjs';

const group='-100123456', bot='999999', account='telegram:'+bot;
const id=name=>`${ROOM}~${ROOM}~CalpicoMessage~${name}`;
const row=(name,role,text,reply_to=null)=>({id:id(name),role,text,reply_to});
const event=(peer,text,privateChat=true)=>({
 accountId:account,peerId:privateChat?peer:group,senderId:peer,senderIsBot:false,
 private:privateChat,membershipVerified:privateChat,messageId:'7',text,
});

function fixture(t){
 const directory=mkdtempSync(join(tmpdir(),'dot-private-'));
 t.after(()=>rmSync(directory,{recursive:true,force:true}));
 const binding={peerId:group,botAccountId:account,privateMembers:true,owner:'user_fixture'};
 let rows=[row('base','user','baseline')],relay,mirror;
 const sends=[],publicSends=[],lookups=[],members=new Set(['111','222']);
 let wrongReceipt=false;
 const fetcher=async(url,options)=>{
  const method=new URL(url).pathname.split('/').at(-1), body=JSON.parse(options.body);
  if(method==='getChatMember'){
   lookups.push(body);
   assert.equal(body.chat_id,group);
   return {ok:true,json:async()=>({ok:true,result:{
    user:{id:Number(body.user_id),is_bot:false},status:members.has(body.user_id)?'member':'left',
   }})};
  }
  assert.equal(method,'sendMessage');sends.push(body);
  return {ok:true,json:async()=>({ok:true,result:{
   chat:{id:wrongReceipt?333:Number(body.chat_id)},from:{id:Number(bot)},message_id:100+sends.length,
  }})};
 };
 const config={
  statePath:join(directory,'journal.json'),botAccountId:account,agentId:'fake',tabId:1,room:ROOM,peerId:group,group:true,
  browserCall:async(method,args)=>{
   if(method==='dot_send'){rows.push(row(args.text,'user',args.text,args.reply_to));return {ok:true};}
   assert.equal(method,'dot_snapshot');
   return {ok:true,room:ROOM,cursor:rows.at(-1).id,messages:rows};
  },
  send:async(peer,_text,replyTo)=>{publicSends.push({peer,replyTo});return 900;},
  wait:async()=>{},
 };
 const restart=()=>{
  relay=new DotRelay(config);
  installGroupMemberPrivate({relay,binding,token:bot+':'+ 'a'.repeat(35),boundLive:()=>{},fetcher});
  mirror=new DotMirror(relay,{stableMs:0});
 };
 restart();
 return {restart,members,sends,publicSends,lookups,binding,settingsPath:join(directory,'settings.json'),badReceipt:()=>{wrongReceipt=true;},
  get relay(){return relay;},get mirror(){return mirror;},
  append:m=>rows.push(m),scroll:()=>{rows=rows.slice(-1);},
  receive:async e=>relay.prepareReceive(e,async()=> ''),
 };
}

test('native private reply goes to exactly its member, even with overlapping message IDs',async t=>{
 const f=fixture(t);await f.mirror.tick();
 assert.equal((await f.receive(event('111','first'))).status,'accepted');
 assert.equal((await f.receive(event('222','second'))).status,'accepted');
 assert.equal((await f.receive(event('333','public',false))).status,'accepted');
 assert.equal(f.relay.replyTarget('7','111'),id('first'));
 assert.equal(f.relay.replyTarget('7','222'),id('second'));
 assert.equal(f.relay.replyTarget('7',group),id('public'));
 f.append(row('answer','assistant','private answer',id('first')));
 await f.mirror.tick();
 assert.deepEqual(f.sends.map(x=>[x.chat_id,x.reply_parameters.message_id]),[['111',7]]);
 assert.deepEqual(f.publicSends,[]);
 assert.equal(f.relay.state.mirror.published[id('answer')].peer_id,'111');
 assert.deepEqual(f.relay.state.mirror.published[id('answer')].receipts,['101']);
 f.scroll();f.restart();
 f.append(row('follow-up','assistant','follow-up',id('answer')));
 await f.mirror.tick();await f.mirror.tick();
 assert.deepEqual(f.sends.map(x=>[x.chat_id,x.reply_parameters.message_id]),[['111',7],['111',101]]);
 f.append(row('public-answer','assistant','public answer',id('public')));
 await f.mirror.tick();
 assert.deepEqual(f.publicSends,[{peer:group,replyTo:'7'}]);
});

test('ambiguous and unanchored replies ask for clarification without sending to anyone',async t=>{
 const f=fixture(t);await f.mirror.tick();
 const first=await f.receive(event('111','first')),second=await f.receive(event('222','second'));
 f.relay.state.incoming[account+':222:8']={...second,echo:first.echo,source_message_ids:['8']};f.relay.save();
 f.append(row('conflict','assistant','do not disclose',id('first')));
 f.append(row('unanchored','assistant','also do not disclose'));
 f.append({...row('conflicting-native','assistant','also do not disclose',id('second')),reply_ambiguous:true});
 await f.mirror.tick();f.restart();await f.mirror.tick();
 assert.deepEqual(f.sends,[]);assert.deepEqual(f.publicSends,[]);
 const request={path:f.settingsPath,binding:f.binding,method:'GET',principal:{user_id:f.binding.owner,can_manage:true},
  readPrivateClarifications:()=>privateReplyClarifications(f.relay.state)};
 assert.throws(()=>accessGroupSettings({...request,principal:{user_id:'user_other',can_manage:true}}),/group_settings_forbidden/);
 const questions=accessGroupSettings(request).private_reply_clarifications;
 assert.deepEqual(questions.map(q=>q.source_message_id),[id('conflicting-native'),id('unanchored'),id('conflict')]);
 assert.ok(questions.every(q=>q.question.includes('Кому')));
 assert.doesNotMatch(JSON.stringify(questions),/do not disclose/);
});

test('membership denial and a different-peer receipt never authorize delivery or fallback',async t=>{
 const f=fixture(t);await f.mirror.tick();
 assert.equal((await f.receive({...event('111','forged'),senderId:'222'})).status,'ignored');
 assert.equal((await f.receive(event('333','non-member'))).status,'ignored');
 assert.equal((await f.receive(event('111','first'))).status,'accepted');
 f.members.delete('111');
 f.append(row('former','assistant','no longer authorized',id('first')));
 await f.mirror.tick();
 assert.deepEqual(f.sends,[]);assert.equal(f.relay.state.mirror.held[id('former')].reason,'private_group_member_required');
 f.members.add('111');f.badReceipt();
 f.append(row('bad-receipt','assistant','receipt must match',id('first')));
 assert.equal((await f.mirror.tick()).status,'delivery_unknown');
 f.restart();await f.mirror.tick();
 assert.equal(f.sends.length,1);
 assert.deepEqual(f.publicSends,[]);
 assert.notEqual(f.relay.state.mirror.published[id('bad-receipt')].status,'accepted');
 assert.deepEqual(f.relay.state.mirror.published[id('bad-receipt')].receipts,[]);
});
