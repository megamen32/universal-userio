// Offline only: uses installed pinned GramJS and a checked official Web K schema.
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const root = process.env.GRAMJS_ROOT || '/opt/userio-telegram-qr/node_modules/telegram';
const schemaPath = process.env.TWEB_SCHEMA || '/home/roomhacker/source_codes/tweb/src/scripts/in/schema.json';
const schema = JSON.parse(fs.readFileSync(schemaPath, 'utf8'));
assert.equal(require(root + '/package.json').version, '2.26.22');
assert.equal(schema.layer, 228);
const mode = process.argv[2];
if (!mode) {
  console.log('schema sha256', crypto.createHash('sha256').update(fs.readFileSync(schemaPath)).digest('hex'));
  for (const m of ['old', 'new', 'mixed']) {
    const r = spawnSync(process.execPath, [__filename, m], {encoding:'utf8', env:process.env});
    process.stdout.write(r.stdout); process.stderr.write(r.stderr);
    assert.equal(r.status, 0, m + ' subprocess');
  }
  process.exit(0);
}
const original = require(root + '/tl/apiTl');
const oldMedia = original.match(/^messageMedia\w+#[^\n]+/gm);
const newer = schema.API.constructors.filter(x => x.type === 'MessageMedia');
const oldNames = new Set(oldMedia.map(x => x.split('#')[0]));
if (mode === 'old') {
  console.log('old layer', require(root + '/tl/AllTLObjects').LAYER);
  console.log('new media', newer.filter(x => !oldNames.has(x.predicate)).map(x => x.predicate).join(','));
  console.log('changed media', newer.filter(x => {const a=oldMedia.find(y=>y.startsWith(x.predicate+'#'));return a && parseInt(a.split('#')[1],16)!==(Number(x.id)>>>0)}).map(x=>x.predicate).join(','));
  process.exit(0);
}
const registry = require(root + '/tl/AllTLObjects');
const oldRegistry = {...registry.tlobjects};
const line = x => `${x.predicate || x.method}#${(Number(x.id)>>>0).toString(16)}${x.params.length ? ' '+x.params.map(p=>`${p.name}:${p.type}`).join(' ') : ''} = ${x.type};`;
const content = schema.API.constructors.map(line).join('\n')+'\n---functions---\n'+schema.API.methods.map(line).join('\n');
// Re-load only the TL generator in this subprocess. No client or transport is started.
const apiTl = require.resolve(root+'/tl/apiTl');
require.cache[apiTl].exports = content;
delete require.cache[require.resolve(root+'/tl/api')];
delete require.cache[require.resolve(root+'/tl/index')];
delete require.cache[require.resolve(root+'/tl/AllTLObjects')];
const {Api} = require(root+'/tl/api');
require(root+'/tl/index').Api = Api;
const active = require(root+'/tl/AllTLObjects');
for (const id of Object.keys(registry.tlobjects)) delete registry.tlobjects[id];
Object.assign(registry.tlobjects, active.tlobjects);
if (mode === 'mixed') for (const [id, cls] of Object.entries(oldRegistry)) if (!active.tlobjects[id]) registry.tlobjects[id]=cls;
const {BinaryReader} = require(root+'/extensions/BinaryReader');
const read = bytes => new BinaryReader(bytes).tgReadObject();
const oldMessage = Buffer.from('e9bbfd96000200000000000001000000221751590100000000000000010000000766697874757265d750516900000000','hex');
if (mode==='new') assert.throws(()=>read(oldMessage),/matching Constructor ID/);
else {const x=read(oldMessage); assert.equal(x.className,'Message'); assert.equal(x instanceof Api.Message,false); console.log(mode,'old message decoded but fails current instanceof');}
for (const [name, obj] of Object.entries({photo:new Api.MessageMediaPhoto({}),document:new Api.MessageMediaDocument({}),todo:new Api.MessageMediaToDo({todo:new Api.TodoList({id:1,title:new Api.TextWithEntities({text:'fixture',entities:[]}),list:[]})}),authorization:new Api.auth.Authorization({user:new Api.UserEmpty({id:1})}),init:new Api.InitConnection({apiId:1,deviceModel:'fixture',systemVersion:'fixture',appVersion:'fixture',systemLangCode:'en',langPack:'',langCode:'en',query:new Api.help.GetConfig({})})})) {
  assert.equal(read(obj.getBytes()).className,obj.className); console.log(mode,name,'roundtrip PASS');
}
async function handlers() {
  const updates=require(root+'/client/updates');
  const seen=[];
  const client={_entityCache:{add(){}},session:{processEntities(){}},_eventBuilders:[[ {resolved:true,build:u=>u,filter:async()=>true},async u=>seen.push(u)]],_selfInputPeer:{userId:1}};
  const current=new Api.UpdateNewMessage({message:new Api.Message({id:1,peerId:new Api.PeerUser({userId:1}),date:1,message:'fixture'}),pts:1,ptsCount:1});
  updates._handleUpdate(client,read(new Api.Updates({updates:[current],users:[],chats:[],date:1,seq:1}).getBytes()));
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(seen.length,1); console.log(mode,'actual update dispatch PASS');
  const auth=require(root+'/client/auth');
  const syntheticUser=new Api.UserEmpty({id:1});
  const stub={sendCode:async()=>({phoneCodeHash:'fixture',isCodeViaApp:false}),invoke:async()=>read(new Api.auth.Authorization({user:syntheticUser}).getBytes())};
  const user=await auth.signInUser(stub,{apiId:1,apiHash:'synthetic'},{phoneNumber:'synthetic',phoneCode:async()=> 'synthetic',onError:async()=>true});
  assert.equal(user.className,'UserEmpty'); console.log(mode,'actual auth response handler PASS (stub only)');
  const downloads=require(root+'/client/downloads');
  const todo=new Api.MessageMediaToDo({todo:new Api.TodoList({id:1,title:new Api.TextWithEntities({text:'fixture',entities:[]}),list:[]})});
  const bytes=await downloads.downloadMedia({},read(todo.getBytes()));
  assert.equal(bytes.length,0); console.log(mode,'new ToDo media download EMPTY (not a file)');
  if(mode==='mixed') {
    const old=read(oldMessage);
    const result=await downloads.downloadMedia({},old);
    assert.equal(result.length,0); console.log(mode,'old message download EMPTY: instanceof mismatch');
  }
}
handlers().catch(e=>{console.error(e);process.exitCode=1});
