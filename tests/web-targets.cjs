const {JSDOM} = require("jsdom");
const fs = require("node:fs");
const assert = require("node:assert/strict");
const tick = () => new Promise(r=>setImmediate(r));
async function check(edition,lang){
  const html=fs.readFileSync("web/index.html","utf8").replace("{{EDITION}}",edition).replace("{{LANG}}",lang);
  const {window:w}=new JSDOM(html,{url:"http://127.0.0.1:9177/#key="+"0".repeat(64),runScripts:"outside-only"});
  const $=id=>w.document.getElementById(id);
  w.HTMLDialogElement.prototype.showModal=function(){this.open=true};
  w.HTMLDialogElement.prototype.close=function(){this.open=false;this.onclose?.()};
  const calls=[];
  let old, stale=false;
  const state={revision:7,mode:"demo",warnings:[],networks:[],draft:{rules:[]},active:null,
    interfaces:["lo","tun0","off"].map(name=>({name,kind:"tun",ipv4:[],ipv6:[],up:name!=="off"}))};
  const ok=data=>({ok:true,json:async()=>({type:"status",data:structuredClone(data)})});
  w.fetch=async(url,o)=>{
    const q=JSON.parse(o.body);
    if(q.op.startsWith("target_")){
      assert.equal(url,"/api/desktop");
      assert.equal(o.headers.Authorization,"Bearer "+"0".repeat(64));
      if(q.op==="target_units"){
        if(q.scope==="system") return new Promise(r=>old=()=>r(ok([{name:"old.service",group:"/system.slice/old.service"}])));
        return ok([{name:"user.service",group:"/example/user.service"}]);
      }
      calls.push(q);
      if(stale)return {ok:false,status:409,json:async()=>({type:"error",data:"Conflict"})};
      return ok({...state,revision:++state.revision});
    }
    assert.ok(["status","list","startup","icons","health","events"].includes(q.op));
    return ok(({status:state,list:[],startup:{apps:[]},icons:{},health:{mode:"off",groups:[]},events:[]})[q.op]);
  };
  try {
    w.eval(fs.readFileSync("web/app.js","utf8"));
    await tick();
    $("local-target-open").click();
    assert.equal($("local-dev").options.length,1);
    $("local-file").value="/opt/Работа/client";
    $("local-save").click();await tick();
    assert.deepEqual(calls[0],{op:"target_add",scope:"file",input:"/opt/Работа/client",expected:null,interface:"tun0",revision:7});
    $("local-target-open").click();
    const scope=$("local-scope");
    scope.value="system";scope.onchange();
    scope.value="user";await scope.onchange();old();await tick();
    assert.equal($("local-unit").value,"user.service");
    stale=true;$("local-save").click();await tick();
    assert.equal($("local-error").textContent,"Conflict");
    assert.equal($("local-target").open,true);
    assert.deepEqual(calls[1],{op:"target_add",scope:"user",input:"user.service",expected:"/example/user.service",interface:"tun0",revision:8});
    assert.equal(calls.length,2);
  } finally {w.close();}
}
(async()=>{for(const ed of ["desktop","cli"])for(const lang of ["en","ru"])await check(ed,lang);
  console.log("PASS: file, service, stale revision and asynchronous replies in both editions / languages");
})().catch(e=>{console.error(e);process.exitCode=1});
