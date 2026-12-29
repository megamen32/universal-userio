import {createCipheriv,createDecipheriv,createHash,randomBytes} from 'node:crypto';
import {readFileSync} from 'node:fs';

const digest = value => createHash('sha256').update(value).digest();
const key = secret => digest('userio/account-link/session/v1:'+secret);

export function sealSession(secret,slot,value){
  const nonce=randomBytes(12);
  const cipher=createCipheriv('aes-256-gcm',key(secret),nonce);
  cipher.setAAD(Buffer.from(slot));
  const bytes=Buffer.concat([cipher.update(value),cipher.final()]);
  return Buffer.concat([nonce,cipher.getAuthTag(),bytes]).toString('base64');
}

export function openSession(secret,slot,value){
  const bytes=Buffer.from(value,'base64');
  const cipher=createDecipheriv('aes-256-gcm',key(secret),bytes.subarray(0,12));
  cipher.setAAD(Buffer.from(slot));
  cipher.setAuthTag(bytes.subarray(12,28));
  return Buffer.concat([cipher.update(bytes.subarray(28)),cipher.final()]).toString();
}

export async function logoutVerified(probe,logout){
  const before=await probe();
  if(!before.authorized) return before.code==='revoked_auth_key';
  await logout().catch(()=>{});
  return (await probe()).code==='revoked_auth_key';
}

export async function beginLogin(state,{client,credentials,render,finish}){
  if(!state.consent) throw Error('consent_required');
  try {
    await client.connect();
    const user=await client.signInUserWithQrCode(credentials,{
      qrCode:async({token})=>{
        if(state.cancelled) throw Error('cancelled');
        state.image=await render('tg://login?token='+token.toString('base64url'));
      },
      password:()=>new Promise((resolve,reject)=>{
        delete state.image;
        if(state.cancelled) return reject(Error('cancelled'));
        state.answer=value=>{delete state.answer; value?resolve(value):reject(Error('cancelled'))};
      }),
      onError:error=>{
        state.retry=error?.errorMessage==='PASSWORD_HASH_INVALID';
        return state.cancelled===true || !state.retry;
      },
    });
    await finish({account_ref:`telegram:${user.id}`,
      display_name:[user.firstName,user.lastName].filter(Boolean).join(' ')||user.username||'Telegram',
      premium:user.premium??null});
  } finally {delete state.answer;delete state.image;}
}

export function accountLinkHandler({secret,origin,base,body,start,control}){
  const pending=new Map();
  async function core(op,data){
    const response=await fetch(new URL('/v1/account-links/internal/'+op,base),{
      method:'POST',redirect:'error',signal:AbortSignal.timeout(15000),
      headers:{Authorization:'Bearer '+secret,'Content-Type':'application/json'},body:JSON.stringify(data)});
    if(!response.ok) throw Error('link_unavailable');
    return response.json();
  }
  function cancel(id){
    const state=pending.get(id);
    if(!state) return;
    state.cancelled=true;
    state.answer?.(null);
    state.stop?.();
    pending.delete(id);
  }
  return async(req,res,path)=>{
    const send=(status,data)=>{res.writeHead(status,{'Content-Type':'application/json'});res.end(JSON.stringify(data))};
    res.setHeader('Cache-Control','no-store');
    res.setHeader('Referrer-Policy','no-referrer');
    res.setHeader('X-Content-Type-Options','nosniff');
    try {
      if(!secret||!origin) return send(404,{});
      if(path==='/link/'&&req.method==='GET'){
        const nonce=randomBytes(18).toString('base64');
        const page=readFileSync(new URL('./account-link.html',import.meta.url),'utf8').replaceAll('__NONCE__',nonce);
        res.writeHead(200,{'Content-Type':'text/html; charset=utf-8',
          'Content-Security-Policy':`default-src 'none'; script-src 'nonce-${nonce}'; style-src 'nonce-${nonce}'; connect-src 'self'; img-src data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'`});
        return res.end(page);
      }
      if(req.method!=='POST') return send(405,{});
      if(['/link/internal/probe','/link/internal/logout'].includes(path)){
        if(req.headers.authorization!=='Bearer '+secret) return send(403,{});
        const {request_id}=await body(req,1024);
        return send(200,{status:await control(request_id,path.endsWith('/logout'))});
      }
      if(req.headers.origin!==origin||req.headers['content-type']!=='application/json') return send(403,{});
      const op=path.slice(6);
      if(!['claim','status','consent','password','cancel','revoke'].includes(op)) return send(404,{});
      const input=await body(req,4096);
      let id=input.request_id, data, view;
      if(op==='claim'){
        const cookie=randomBytes(32).toString('hex');
        view=await core('claim',{ticket:input.ticket,browser:digest(cookie).toString('hex')});
        id=view.request_id;
        res.setHeader('Set-Cookie',`__Host-link-${id}=${cookie}; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=31536000`);
      } else {
        if(!/^[a-f0-9]{32}$/.test(id)) return send(403,{});
        const cookie=(req.headers.cookie||'').split(/; */).find(v=>v.startsWith('__Host-link-'+id+'='))?.split('=')[1];
        if(!cookie) return send(403,{});
        data={request_id:id,browser:digest(cookie).toString('hex')};
        view=await core(op==='password'?'status':op,data);
      }
      if(view.state!=='awaiting_person') cancel(id);
      else if(op==='consent' && view.consent && !pending.has(id)){
        const state={consent:true};
        pending.set(id,state);
        const timer=setTimeout(()=>cancel(id),Math.max(0,view.expires_at*1000-Date.now()));
        timer.unref();
        void start(state,id,async(action,fields)=>core(action,{...data,...fields}))
          .catch(()=>core('fail',data)).catch(()=>{}).finally(()=>{clearTimeout(timer);pending.delete(id)});
      }
      const state=pending.get(id);
      if(op==='password' && typeof input.password==='string' && input.password) state?.answer?.(input.password);
      return send(200,{...view,image:state?.image,password_needed:!!state?.answer,retry:state?.retry});
    } catch {return send(403,{error:'link_unavailable'})}
  };
}
