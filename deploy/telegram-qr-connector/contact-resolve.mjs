import { createHash } from "node:crypto";
import { invokeTelegramAdminOnce } from "./telegram-admin.mjs";
// Resolve a Telegram username or phone number into a peer entity; never sends.
export async function resolveTelegramContact(client, identifier, Api) {
  const value = String(identifier || "").trim().replace(/^@/, "");
  if (!value || !client) return null;
  const phone = phoneNumber(value);
  if (phone) return await resolvePhone(client, phone, Api);
  try {
    // getEntity rewrites USERNAME_NOT_OCCUPIED into an untyped exception.
    // The same read RPC preserves the native reason before that conversion.
    const result = await client.invoke(new Api.contacts.ResolveUsername({username:value}));
    const peer = result && result.peer;
    const id = peer && (peer.userId ?? peer.channelId ?? peer.chatId);
    const entities = peer && peer.userId != null ? result.users : result.chats;
    const entity = (entities || []).find(item => String(item.id) === String(id));
    if (!entity) throw Object.assign(Error('invalid identity response'),{errorMessage:'INVALID_RESPONSE'});
    return entity;
  } catch (error) {
    throw identityReadError(error);
  }
}

function identityReadError(error) {
  const native = String(error && (error.errorMessage || error.code) || '');
  const name = error && error.constructor && error.constructor.name;
  const flood = /^FLOOD_(?:PREMIUM_)?WAIT(?:_\d+)?$/.test(native)
    || name === 'FloodWaitError' || name === 'FloodPremiumWaitError';
  const allowed = new Set(['USERNAME_NOT_OCCUPIED','USERNAME_INVALID','TIMEOUT',
    'ETIMEDOUT','ECONNRESET','ECONNREFUSED','AUTH_KEY_UNREGISTERED','SESSION_REVOKED',
    'USER_DEACTIVATED','INVALID_RESPONSE']);
  const code = flood ? (native.startsWith('FLOOD_PREMIUM') || name === 'FloodPremiumWaitError'
    ? 'FLOOD_PREMIUM_WAIT' : 'FLOOD_WAIT')
    : allowed.has(native) ? native : 'UNKNOWN_NATIVE_ERROR';
  const seconds = Number(error && error.seconds || native.match(/_(\d+)$/)?.[1]);
  // Preserve only typed, non-private fields through the existing HTTP error string.
  return Error(JSON.stringify({schema:'userio.identity-read-error.v1', code,
    retry_after_seconds:flood && Number.isSafeInteger(seconds) && seconds>0 ? seconds : null,
    observed_at:Date.now()/1000}));
}

// Register only a confirmed unresolved phone. Exact ResolvePhone is the
// authoritative counter-read; never trust an arbitrary user in ImportContacts.
async function resolvePhone(client, phone, Api) {
  const contacts=Api?.contacts;
  if(!contacts?.ResolvePhone)return null;
  async function read(){
    try{
      const data=await client.invoke(new contacts.ResolvePhone({phone}));
      const id=String(data?.peer?.userId||"");
      if(!/^[1-9][0-9]*$/.test(id))return {status:"unknown"};
      const user=(data.users||[]).find(row=>String(row.id)===id);
      return user?{status:"found",user}:{status:"unknown"};
    }catch(error){
      return {status:String(error?.errorMessage||"")==="PHONE_NOT_OCCUPIED"?"absent":"unknown"};
    }
  }
  const before=await read();
  if(before.status==="found")return before.user;
  if(before.status!=="absent"||!contacts.ImportContacts)return null;
  // Stable client identity for this exact canonical phone; no random duplicate
  // request, no shared client's reconnect or RPC mutation retry.
  const key=createHash("sha256").update(phone).digest("hex").slice(0,16);
  const fields={clientId:BigInt("0x"+key)&((1n<<63n)-1n),phone,firstName:"UserIO",lastName:""};
  try{
    await invokeTelegramAdminOnce(client,new contacts.ImportContacts({
      contacts:[Api.InputPhoneContact?new Api.InputPhoneContact(fields):fields],
    }));
  }catch{/* An uncertain import still gets an exact provider read, never blind replay. */}
  const after=await read();
  return after.status==="found"?after.user:null;
}

function phoneNumber(value) {
  const raw = value.replace(/[\s()\-.]/g, "");
  if (!/^\+?\d{7,15}$/.test(raw)) return "";
  const digits = raw.replace(/\D/g, "");
  return digits.length >= 7 && digits.length <= 15 ? `+${digits}` : "";
}

// The peer label the approved send addresses by id.
export function peerProfile(entity) {
  if (!entity) return { peer_id: "", username: "", name: "", phone: "" };
  const username = String(entity.username || "");
  const name = [entity.firstName, entity.lastName].filter(Boolean).join(" ").trim();
  return {
    peer_id: "", username,
    name: name || username || "",
    phone: String(entity.phone || ""),
  };
}
