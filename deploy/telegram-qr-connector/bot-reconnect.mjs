// An unresolved provider attempt is durably reserved by the caller before IO.
export async function reconnectSavedBot({principal,accountId,slot,owns,registered,disconnected,
    reserve,loadToken,newClient,credentials,confirmRegistration,adopt,inFlight,acquireLease}) {
  const id=/^telegram:(\d{5,20})$/.exec(accountId || '')?.[1];
  if (!id || !/^account-\d+$/.test(slot || '') || !principal?.can_manage || !principal.user_id ||
      !owns(slot,principal.user_id) || !await registered(accountId) || !disconnected(slot,accountId))
    throw Error('reconnect_not_allowed');
  const key=principal.user_id+':'+accountId;
  if (inFlight.has(key)) throw Error('reconnect_in_progress');
  inFlight.add(key); let client,lease;
  try {
    lease=acquireLease(accountId);
    if(!lease)throw Error('telegram_account_owned_by_another_worker');
    const token=loadToken(principal.user_id,id);
    if (!new RegExp('^'+id+':[A-Za-z0-9_-]{30,80}$').test(token)) throw Error('credential_mismatch');
    reserve(principal.user_id,id);
    client=newClient(); await client.connect();
    const user=await client.signInBot(credentials(),{botAuthToken:token});
    if (user?.bot !== true || String(user.id)!==id) throw Error('bot_identity_mismatch');
    await confirmRegistration(slot,user);
    await adopt(slot,client,user,lease);
  } finally {
    if (client) await client.disconnect();
    lease?.release();
    inFlight.delete(key);
  }
}
