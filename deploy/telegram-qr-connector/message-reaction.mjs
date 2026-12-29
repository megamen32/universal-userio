/** Native own-reaction state, not aggregate reaction counts. */
export function scopedReactionTarget(payload) {
  const accountId=String(payload.account_id||'').trim();
  const peerId=String(payload.chat_id||payload.peer_id||'').trim();
  let reference=String(payload.message_id||'').trim();
  if(reference.includes('|')) {
    const [scope,...parts]=reference.split('|');
    if(scope!==accountId||parts.length!==1)throw Error('reaction account scope conflict');
    reference=parts[0];
  }
  if(reference.includes(':')) {
    const cut=reference.lastIndexOf(':');
    if(reference.slice(0,cut)!==peerId)throw Error('reaction peer scope conflict');
    reference=reference.slice(cut+1);
  }
  const messageId=Number(reference);
  const emoji=typeof payload.emoji==='string'?payload.emoji.trim():null;
  if(!accountId||!(/^-?[1-9]\d*$/.test(peerId))||!(/^[1-9]\d*$/.test(reference))||
      !Number.isSafeInteger(messageId)||messageId>2147483647||emoji===null||emoji.length>16)
    throw Error('exact account, native peer, message and emoji are required');
  return {accountId,peerId,messageId,emoji};
}

export async function resolveReactionPeer(item,peerId) {
  const peer=item?.labelPeers.idPeers.get(peerId);
  return item?.client&&peer&&String(await item.client.getPeerId(peer,true))===peerId?peer:null;
}

export async function readOwnReaction({client,peer,messageId}) {
  const message=(await client.getMessages(peer,{ids:[messageId]}))?.[0];
  if(!message||Number(message.id)!==messageId||message.className==='MessageEmpty')return null;
  if(message.reactions==null)return [];
  if(message.reactions.min===true||!Array.isArray(message.reactions.results))return null;
  const chosen=[];
  for(const entry of message.reactions.results) {
    if(entry==null||typeof entry!=='object')return null;
    if(entry.chosenOrder==null)continue; // Other people's reactions are not ours.
    if(!Number.isSafeInteger(entry.chosenOrder)||entry.chosenOrder<0)return null;
    const reaction=entry.reaction;
    let value;
    if(reaction?.className==='ReactionEmoji'&&typeof reaction.emoticon==='string'&&reaction.emoticon)
      value=reaction.emoticon;
    else if(reaction?.className==='ReactionCustomEmoji'&&/^[1-9]\d*$/.test(String(reaction.documentId)))
      value='custom:'+String(reaction.documentId);
    else return null;
    if(chosen.some(x=>x.order===entry.chosenOrder))return null;
    chosen.push({order:entry.chosenOrder,value});
  }
  return chosen.sort((a,b)=>a.order-b.order).map(x=>x.value);
}

const same=(actual,emoji)=>actual!==null && (emoji?actual.length===1&&actual[0]===emoji:actual.length===0);
export async function setOwnReaction({client,api,peer,messageId,emoji}) {
  const before=await readOwnReaction({client,peer,messageId});
  if(before===null)throw Object.assign(Error('cannot read exact own reaction before mutation'),{submitted:false});
  if(same(before,emoji))return before;
  let error;
  try {
    await client.invoke(new api.messages.SendReaction({
      peer,msgId:messageId,reaction:emoji?[new api.ReactionEmoji({emoticon:emoji})]:[],
    }));
  } catch(e) {error=e;}
  // A dropped RPC ACK can follow a committed reaction. Read, never resend.
  const after=await readOwnReaction({client,peer,messageId});
  if(same(after,emoji))return after;
  throw error||Error('native readback did not confirm own reaction');
}
