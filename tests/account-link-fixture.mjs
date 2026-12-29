// Loopback-only browser fixture. No Telegram dependencies or provider network.
import http from 'node:http';
import {accountLinkHandler,beginLogin,logoutVerified} from '../deploy/telegram-qr-connector/account-link.mjs';

let handle,scans=0,reads=0,exits=0,authorized=false;
const server=http.createServer((req,res)=>{
  if(req.url==='/counts')return res.end(JSON.stringify({scans,reads,exits}));
  handle(req,res,req.url.split('?')[0].replace('/telegram-qr',''));
});
server.listen(0,'127.0.0.1',()=>{
  const origin='http://127.0.0.1:'+server.address().port;
  handle=accountLinkHandler({secret:process.env.USERIO_LINK_SECRET,origin,base:process.env.FIXTURE_CORE,
    body:async req=>{let text='';for await(const chunk of req)text+=chunk;return JSON.parse(text)},
    async start(state,id,core){
      const client={connect:async()=>{scans++},async signInUserWithQrCode(_,cb){
        await cb.qrCode({token:Buffer.alloc(20,7)});
        await new Promise(resolve=>setTimeout(resolve,process.env.FIXTURE_IMAGE?2350:350));
        while(await cb.password()!=='fixture-correct')cb.onError({errorMessage:'PASSWORD_HASH_INVALID'});
        authorized=true;
        return {id:2,firstName:'Fixture',premium:true};
      }};
      await beginLogin(state,{client,render:async()=>process.env.FIXTURE_IMAGE||'data:image/png;base64,AA==',
        finish:identity=>core('finish',{...identity,slot:'account-2'})});
    },
    async control(id,logout){
      const probe=async()=>{reads++;return authorized?{authorized:true}:{code:'revoked_auth_key'}};
      if(!logout)return authorized?'active':'ended';
      return await logoutVerified(probe,async()=>{exits++;authorized=false})?'revoked':'pending';
    }});
  console.log(origin);
});
