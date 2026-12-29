// Run solely against a brand new application instance on the disposable runner.
import assert from "node:assert/strict";
import { setTimeout as pause } from "node:timers/promises";
if (process.env.RUNNER_ENVIRONMENT !== "github-hosted") throw Error("Hosted test only");
const [port, fresh, legacy, stage] = process.argv.slice(2);
assert.match(port, /^\d{4,5}$/);
let target;
let last;
function describe(message) {
  if (last !== message) console.log(message);
  last = message;
}
const appUrl = /^https?:[/][/]tauri[.]localhost(?:[/]|$)/;
for(let i=0; i<120; i++){
  try {
    const response=await fetch("http://127.0.0.1:"+port+"/json/list",{
      redirect:"error",signal:AbortSignal.timeout(2000)
    });
    if(!response.ok)throw Error("CDP HTTP "+response.status);
    const entries=await response.json();
    describe("CDP targets: "+entries.map(t=>{
      const kind=["webview","page","iframe"].includes(t.type)?t.type:"other";
      return kind+" "+(appUrl.test(t.url)?"public app":t.url==="about:blank"?"blank":"other URL");
    }).join(", "));
    target=entries.find(t=>["webview","page"].includes(t.type) && appUrl.test(t.url));
    if(target)break;
  } catch(e) {
    describe(e.cause?.code==="ECONNREFUSED"?"CDP port not listening":"CDP endpoint unavailable");
  }
  await pause(500);
}
assert.ok(target,"Expected the installed public app on the WebView2 debugging port");
const endpoint = new URL(target.webSocketDebuggerUrl);
assert.equal(endpoint.protocol,"ws:");
assert.ok(["localhost","127.0.0.1"].includes(endpoint.hostname) && endpoint.port === port);
const socket = new WebSocket(endpoint.href);
await new Promise((resolve,reject) => {socket.onopen=resolve;socket.onerror=()=>reject(Error("WebView connection failed"));});
let serial=0;
async function evaluate(expression) {
  const id=++serial;
  return new Promise((resolve,reject)=>{
    const timer=setTimeout(()=>reject(Error("Timed out waiting for WebView")),30000);
    socket.onmessage=e=>{
      const response=JSON.parse(e.data);
      if(response.id!==id)return;
      clearTimeout(timer);
      if(response.error || response.result.exceptionDetails)return reject(Error("WebView evaluation failed"));
      resolve(response.result.result.value);
    };
    socket.send(JSON.stringify({id,method:"Runtime.evaluate",params:{expression,awaitPromise:true,returnByValue:true}}));
  });
}
const invoke=(cmd,args={})=>evaluate('window.__TAURI_INTERNALS__.invoke('+JSON.stringify(cmd)+','+JSON.stringify(args)+')').catch(()=>{throw Error(cmd+' failed');});
try {
  let ready=false;
  for(let i=0;i<60;i++){
    if(await evaluate('!!window.__TAURI_INTERNALS__?.invoke && !!document.getElementById("root")?.childElementCount')){ready=true;break;}
    await pause(500);
  }
  assert.ok(ready,"UI not ready");
  assert.ok(appUrl.test(await evaluate("location.href")));
  assert.ok(await evaluate('document.getElementById("root").innerText.trim().length > 0'),"Empty application UI");
  console.log("Installed UI loaded and rendered on the expected origin");
  assert.equal(await invoke("get_version"),"0.1.0");
  const info=await invoke("system_info");
  assert.ok(info.data_dir.endsWith("com.clanceypang.aiimagemanager.public"));
  const setup=await invoke("setup_state");
  assert.equal(setup.has_root,stage==="again");
  if(stage==="again") {
    const rows=await invoke("assets_list",{limit:200,offset:0});
    assert.equal(rows.total,1);
    assert.equal(rows.items[0].rating,4);
  }
  const ai=await invoke("ai_status");
  assert.equal(ai.available,false);
  assert.ok(stage==="again" ? ai.reason.includes("模型") : ai.reason.includes("边车"));
  await invoke("scan_library",{root:legacy});
  assert.ok((await invoke("setup_state")).read_only);
  const listed=await invoke("assets_list",{limit:200,offset:0});
  assert.equal(listed.total,1);
  for(const cmd of ["assets_set_rating","trash_assets","organize_start","characters_create"]){
    const code='window.__TAURI_INTERNALS__.invoke('+JSON.stringify(cmd)+',{assetId:'+listed.items[0].id+',rating:5,name:"Example",assetIds:['+listed.items[0].id+']}).then(()=>false,e=>String(e).includes("只允许浏览"))';
    assert.equal(await evaluate(code),true,cmd+" should be rejected");
  }
  await invoke("scan_library",{root:fresh});
  assert.equal((await invoke("setup_state")).read_only,false);
  const items=(await invoke("assets_list",{limit:200,offset:0})).items;
  assert.equal(items.length,1);
  await invoke("assets_set_rating",{assetId:items[0].id,rating:4});
  assert.equal((await invoke("assets_list",{limit:200,offset:0})).items[0].rating,4);
  console.log("Passed "+stage+" UI, isolated state, runtime status, read-only and writable roots");
} finally { socket.close(); }

