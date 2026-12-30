import {createGroupBotSender,createGroupBotMediaSender} from './dot-group-send.mjs';

export const groupMemberPeer=id=>typeof id==='string'&&/^[1-9][0-9]{0,19}$/.test(id);
const messageId=id=>typeof id==='string'&&/^[1-9][0-9]*$/.test(id)&&Number.isSafeInteger(Number(id));
const clarification='Кому предназначен ответ? Создайте новый ответ в Dot, явно ответив на исходное сообщение. Удержанный ответ не отправится автоматически.';

export function memberAllowed(member,id){
 return member?.user?.is_bot===false&&String(member.user.id)===id&&
  (['creator','administrator','member'].includes(member.status)||(member.status==='restricted'&&member.is_member===true));
}

export function createGroupMemberAccess({token,groupId,fetcher=fetch}){
 if(!/^-100[1-9][0-9]+$/.test(groupId))throw Error('invalid_member_group');
 return async id=>{
  if(!groupMemberPeer(id))return false;
  const response=await fetcher('https://api.telegram.org/bot'+token+'/getChatMember',{
   method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({chat_id:groupId,user_id:id}),
   signal:AbortSignal.timeout(7000),
  });
  const result=await response.json();
  if(!response.ok||result.ok!==true)throw Error('group_membership_unavailable');
  return memberAllowed(result.result,id);
 };
}

const hasPrivateIngress=state=>Object.values(state.incoming||{}).some(record=>record.private_member===true);
export const scopedGroupReplies=relay=>relay.group&&(relay.memberPrivateEnabled===true||hasPrivateIngress(relay.state));

// No recency, display name, text, or legacy guessed peer may choose a recipient.
// The terminal anchor must be an accepted, account- and peer-bound Telegram origin
// (or a published group post). A private published receipt never establishes a peer.
export function privateReplyRoute(relay,message,rows=[]){
 const group=relay.peerId, publicRoute={peerId:group,private:false,receipt:null};
 const hold={hold:'private_reply_recipient_requires_clarification'};
 if(message.reply_ambiguous||rows.filter(row=>row.id===message.id).length>1)return hold;
 if(message.reply_to==null)return hasPrivateIngress(relay.state)?hold:publicRoute;
 const incoming=Object.entries(relay.state.incoming||{}),published=relay.state.mirror?.published||{};
 const seen=new Set([message.id]),prefix=`${relay.botAccountId}:`;
 const dotPrefix=`${relay.room}~${relay.room}~CalpicoMessage~`;
 let target=message.reply_to,privateParent=null;
 for(let depth=0;depth<64;depth++){
  if(typeof target!=='string'||!target.startsWith(dotPrefix)||target.length<=dotPrefix.length||seen.has(target))return hold;
  seen.add(target);
  const visibleRows=rows.filter(row=>row.id===target);
  if(visibleRows.length>1||visibleRows[0]?.reply_ambiguous)return hold;
  const visible=visibleRows[0];
  const post=Object.hasOwn(published,target)?published[target]:null;
  const origins=incoming.filter(([,record])=>record.echo===target);
  if(origins.length>1||(origins.length&&post))return hold;
  if(origins.length===1){
   const [key,record]=origins[0];
   const [peer,receipt,...rest]=key.slice(prefix.length).split(':');
   if(!key.startsWith(prefix)||rest.length||record.status!=='accepted'||record.source!=='telegram'||
      !messageId(receipt)||record.source_message_ids?.[0]!==receipt)return hold;
   if(peer===group&&record.private_member!==true&&!privateParent)return {...publicRoute,receipt,anchor:target};
   if(!groupMemberPeer(peer)||record.private_member!==true||record.delivery_peer_id!==peer||
      (privateParent&&privateParent.peer_id!==peer))return hold;
   return {peerId:peer,private:true,receipt:privateParent?.receipts[0]??receipt,anchor:target};
  }
  if(post){
   if(post.status!=='accepted'||!post.receipts?.length||!post.receipts.every(messageId))return hold;
   if(post.private_member!==true){
    // Historical public rows did not record peer_id.
    if(privateParent||(post.peer_id!==undefined&&post.peer_id!==group))return hold;
    return {...publicRoute,receipt:post.receipts[0],anchor:target};
   }
   if(!groupMemberPeer(post.peer_id)||(privateParent&&privateParent.peer_id!==post.peer_id))return hold;
   privateParent??=post;
   if(visible&&(visible.reply_to??null)!==post.reply_to)return hold;
   target=post.reply_to;
  }else{
   target=visible?.reply_to;
  }
 }
 return hold;
}

export function privateReplyClarifications(state){
 return Object.entries(state?.mirror?.held||{})
  .filter(([,record])=>record.reason==='private_reply_recipient_requires_clarification')
  .slice(-20).reverse().map(([source_message_id])=>({source_message_id,question:clarification}));
}

export function installGroupMemberPrivate({relay,binding,token,boundLive,fetcher}){
 if(!relay.group||relay.peerId!==binding.peerId||relay.botAccountId!==binding.botAccountId||
    binding.privateMembers!==true)throw Error('invalid_private_group_binding');
 const isMember=createGroupMemberAccess({token,groupId:binding.peerId,fetcher});
 const botId=binding.botAccountId.split(':')[1];
 const checkPrivateMember=async peer=>{
  boundLive();
  const allowed=await isMember(peer);
  boundLive();
  return allowed;
 };
 const authorize=async peer=>{if(!await checkPrivateMember(peer))throw Error('private_group_member_required');};
 relay.memberPrivateEnabled=true;
 relay.checkPrivateMember=checkPrivateMember;
 relay.sendPrivate=async(peer,text,replyTo,entities)=>{
  await authorize(peer);
  return createGroupBotSender({token,peerId:peer,botId,fetcher,allowPrivate:true})(peer,text,replyTo,entities);
 };
 relay.sendPrivateMedia=async(peer,media,caption,replyTo,origin,entities)=>{
  if(typeof origin?.source_message_id!=='string'||!origin.source_message_id.startsWith(`${relay.room}~${relay.room}~CalpicoMessage~`))throw Error('wrong_private_media_source');
  await authorize(peer);
  return createGroupBotMediaSender({token,peerId:peer,botId,fetcher,allowPrivate:true})(peer,media,caption,replyTo,entities);
 };
}
