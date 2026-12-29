const {JSDOM}=require("jsdom");
const fs=require("node:fs"),assert=require("node:assert/strict");
const dom=new JSDOM(fs.readFileSync("web/index.html","utf8"),{url:"http://127.0.0.1:9177/#key="+"0".repeat(64),runScripts:"outside-only"});
const w=dom.window,d=w.document, $=id=>d.getElementById(id);
w.HTMLDialogElement.prototype.showModal=function(){this.open=true};
w.HTMLDialogElement.prototype.close=function(){this.open=false};
w.structuredClone=structuredClone;
const names=["lan0","zttest","podman0","docker0","vpn0"];
const group={name:"Full",interface:"vpn0",direct:names.slice(0,3).map(i=>({interface:i}))};
const app={id:"test.desktop",name:"Test app",draft_interface:group.interface,active_interface:group.interface,draft_group:"Full",active_group:"Full",draft_direct:group.direct,active_direct:group.direct};
const cfg={rules:[{kind:"app",interface:group.interface,group:group.name,direct:group.direct,value:"/a.slice",name:"test",enabled:true}],groups:[group]};
const state={revision:8,mode:"live",installed:true,draft:structuredClone(cfg),active:cfg,warnings:[],interfaces:names.map((name,i)=>({name,kind:i==0?"ethernet":"bridge",up:i!=3,ipv4:[],ipv6:[],default4:i==4})),networks:names.slice(0,3).map((name,i)=>({interface:name,network:"10.0."+i+".0/24"}))};
let last, failList = false, saveResult, launched, lookupFailed = false;
const items = [app], requests = [];
w.fetch=async (url,options)=>{
 const q=JSON.parse(options.body);
 requests.push([q.op, options.headers["Accept-Language"]]);
 if(q.op==="events"){
   assert.equal(q.group,"Full");assert.equal(q.limit,20);
   return {ok:true,json:async()=>({type:"events",data:[{sequence:42,timestamp:"2026-12-29T17:00:00.000Z",previous:{mode:"primary",interface:"vpn0"},new:{mode:"backup",interface:"lan0"},reason:"route_missing"}]})};
 }
 if(q.op==="list" && failList) return {ok:false,json:async()=>({type:"error",data:"list failed"})};
 if(q.op==="launch_group") launched=q.group;
 let data=({status:state,list:items,icons:{},startup:{apps:[],tray:true},gateways:[],trace:{destination:q.address,decision:"application",interface:"vpn0",kernel_interface:"vpn0"},
   launch_group:{launched:[app.name],waiting:[],failed:[]}})[q.op];
 if(["assign","save"].includes(q.op)){last=q;data=saveResult ?? state}
 if(q.op==="trace" && lookupFailed) data={destination:q.address,decision:"application",lookup:"unavailable"};
 if(!data)throw Error(q.op);
 return {ok:true,json:async()=>({type:"ok",data:structuredClone(data)})};
};
const fire=id=>$(id).dispatchEvent(new w.Event("change",{bubbles:true}));
const tick=()=>new Promise(resolve=>setImmediate(resolve));
const fields=id=>[...$(id).querySelectorAll("input")];
const checked=id=>fields(id).filter(b=>b.checked).map(b=>JSON.parse(b.value).interface).sort();
(async()=>{
 w.eval(fs.readFileSync("web/app.js","utf8"));
 await tick();assert.equal($("notice").textContent,"");
 assert.equal(d.documentElement.lang, "ru");
 assert(requests.every(([,lang])=>lang==="ru"));
 $("about-open").click();
 assert($("about").open);
 assert.equal($("about").getAttribute("aria-labelledby"), "about-title");
 $("about-close").click();
 assert(!$("about").open);
 assert.equal(last, undefined);
 console.log("PASS: opening and closing About sends no draft changes");
 const open=()=>d.querySelector("#apps-rows .app-commands button").click();
 open(); assert($("profile-editor").open); assert.equal($("profile-group").value,"Full");
 assert.equal(checked("profile-networks").length,3);
 assert(fields("profile-networks").every(b=>b.disabled));
 $("profile-group").value=""; fire("profile-group");
 assert(!$("profile-main").disabled);
 assert.equal(fields("profile-networks").length,4);
 fields("profile-networks").find(b=>JSON.parse(b.value).interface==="podman0").click();
 $("profile-save").click();await tick();
 assert.deepEqual(last.direct.map(x=>x.interface).sort(),["lan0","zttest"]);
 assert(last.direct.every(x=>!x.network));assert(!last.group);assert.equal(last.interface,"vpn0");
 open();$("profile-save").click();await tick();assert.equal(last.group,"Full");
 d.querySelector('#groups button[aria-label^="Изменить группу"]').click();
 assert.equal(checked("group-networks").length,3);
 $("group-interface").value="lan0"; fire("group-interface");
 $("group-save").click();await tick();
 assert.equal(last.config.groups[0].direct.length,2);
 assert(!JSON.stringify(last.config).includes("local_dns"));
 $("apps-target").value="vpn0";fire("apps-target");
 assert.equal(fields("direct-list").length,4);
 assert(!$("direct-list").textContent.includes("10.0."));
 console.log("PASS: Full, per-app override, rejoin, group change, automatic network choices without IPs");
 const refresh=async()=>{ $("refresh").click(); await tick(); };
 const launch=()=>d.querySelector("#groups .actions button");
 const blocked=async()=>{
   await refresh();
   assert(launch().disabled);
   assert.match($("groups").textContent,/Примените черновик перед запуском/);
   launch().click(); assert.equal(launched, undefined);
 };
 const original=structuredClone(app);
 app.draft_group=null; app.draft_interface=null;
 await blocked();
 assert.match($("groups").textContent,/Приложений нет/);
 Object.assign(app,original);
 items.push({...app,id:"extra.desktop",active_group:null});
 await blocked(); // Added draft member alongside an unchanged active one.
 items[1].active_group=group.name; items[1].draft_group=null;
 await blocked(); // Removed active member alongside an unchanged draft one.
 items.pop();
 app.draft_interface="lan0"; await blocked();
 app.draft_interface=group.interface; app.draft_direct=[]; await blocked();
 Object.assign(app,original);
 state.draft.groups[0].direct=[]; await blocked();
 state.draft=structuredClone(cfg);
 state.draft.gateways={vpn0:"10.0.0.1"}; await blocked();
 state.draft=structuredClone(cfg);
 state.draft.rules.push({kind:"domain",name:"Other",value:"example.org",interface:"lan0",enabled:true});
 await refresh();
 assert(!launch().disabled);
 launch().click();await tick();
 assert.equal(launched,group.name);
 console.log("PASS: group launch checks both snapshots and the target, not unrelated edits");

 const switchLanguage=async lang=>{ $("language").value=lang;fire("language");await tick(); };
 await switchLanguage("en");
 assert.equal(d.documentElement.lang,"en");
 assert.equal(w.localStorage.getItem("splittun-language"),"en");
 assert.equal($("status").textContent,"Policy enabled");
 assert.equal(launch().textContent,"Launch all");
 assert.match($("login-note").textContent,/Selected: 0 of 1/);
 assert.match($("rows").textContent,/group “Full”/);
 assert.match($("apps-rows").textContent,/NetworksLaunch/);
 assert.equal($("apps-search").placeholder,"App name or ID");
 open(); assert.match($("profile-note").textContent,/Custom profile/); $("profile-cancel").click();
 $("apply").click(); assert.equal($("confirm-title").textContent,"Apply draft?"); $("cancel-confirm").click();
 $("group-new").click(); $("group-name").value="Full"; $("group-save").click(); await tick();
 assert.match($("group-error").textContent,/already exists/); $("group-cancel").click();
 app.name="Сеть"; app.unavailable="Требуется отдельный терминал";
 await refresh();
 assert.equal(requests.at(-1)[1],"en");
 assert.match($("apps-rows").textContent,/Сеть/);
 assert.match($("apps-rows").textContent,/terminal/);
 assert(launch().disabled);
 delete app.unavailable; app.name=original.name;
 await switchLanguage("ru");await refresh();
 assert.equal($("status").textContent,"Политика включена");
 assert.equal(launch().textContent,"Запустить все");
 assert.equal(requests.at(-1)[1],"ru");
 console.log("PASS: RU/EN switching, dynamic controls, validation and unchanged user data");
 $("names-open").click();
 $("connection-names").querySelector('[data-dev="vpn0"]').value="Office";
 $("names-save").click(); await tick();
 assert.equal(last.config.connections.vpn0,"Office");
 $("group-new").click(); $("group-name").value="BackupTest";
 $("group-interface").value="vpn0";fire("group-interface");
 $("group-loss").value="backup";fire("group-loss");
 assert(!$("backup-box").hidden);
 $("group-backup").value="lan0"; $("group-save").click(); await tick();
 assert.equal(last.config.groups.at(-1).fallback.backup,"lan0");
 state.exits={Full:{mode:"backup",interface:"lan0"}};
 await refresh(); assert.match($("groups").textContent,/резерв · lan0/);
 assert.match($("groups").textContent,/Обновите службу/);
 state.exit_reasons={Full:"route_missing"};state.waiting=[0];
 const start=requests.length;
 const saved=structuredClone(state.draft);
 for(const [lang,history,reason,waiting,found,error] of [
    ["en","History of group","required primary route missing","waiting for launch","remote reachability not tested","lookup failed"],
    ["ru","История группы","нет подходящего основного маршрута","ожидает запуска","связь с узлом не проверялась","ошибка поиска"]
 ]){
    await switchLanguage(lang);await refresh();
    d.querySelector('#groups button[aria-label^="'+history+'"]').click();await tick();
    for(const text of ["#42","17:00:00.000Z",reason,waiting]) assert($("groups").textContent.includes(text),text);
    open();$("route-ip").value="192.0.2.9";$("route-check").click();await tick();
    assert($("route-result").textContent.includes(found));
    lookupFailed=true;$("route-check").click();await tick();
    assert($("route-result").textContent.includes(error));lookupFailed=false;$("profile-cancel").click();
 }
 assert(!requests.slice(start).some(([op])=>["launch","launch_group","save","apply","assign"].includes(op)));
 assert.deepEqual(state.draft,saved);
 delete state.exit_reasons;delete state.waiting;
 console.log("PASS: old daemon, localized group history, waiting, lookup failure and no launch or write");
 open(); $("route-ip").value="192.0.2.8";$("route-check").click();await tick();
 assert.match($("route-result").textContent,/192.0.2.8.*vpn0/);$("profile-cancel").click();
 delete state.exits;
 console.log("PASS: connection labels, backup choice, effective exit and app route diagnostics");

 // A successful write returns a new authoritative snapshot; the list RPC then fails.
 state.interfaces.at(-1).ipv4=["192.0.2.2/24"];
 await refresh();
 for (const action of ["rule","group","profile","bulk","gateway"]) {
   assert.equal($("apps-rows").children.length,1);
   saveResult=structuredClone(state);
   saveResult.revision=state.revision+1;
   saveResult.draft.rules[0].name="saved-"+action;
   failList=true;
   if(action==="rule") {
     $("new").click(); $("name").value="New"; $("value").value="10.1.0.0/16"; $("save").click();
   } else if(action==="group") {
     $("group-new").click(); $("group-name").value="New"; $("group-save").click();
   } else if(action==="profile") {
     open(); $("profile-save").click();
   } else if(action==="gateway") {
     $("apps-target").value="vpn0";fire("apps-target");await tick();
     $("gateway").value="manual";fire("gateway");
     $("gateway-manual").value="192.0.2.1";
     $("gateway-manual").dispatchEvent(new w.Event("input"));
     $("gateway-save").click();
   } else {
     fields("apps-rows")[0].click(); $("apps-assign").click();
   }
   await tick();
   assert(!d.querySelector("dialog[open]"),action);
   assert.equal($("revision").textContent,"#"+saveResult.revision,action);
   assert($("rows").textContent.includes("saved-"+action));
   assert(!$("notice").hidden && $("notice").classList.contains("error"));
   assert.match($("notice").textContent,/сохран.*list failed/i);
   assert.match($("apps-empty").textContent,/Обновить список/);
   assert.equal($("apps-rows").children.length,0);
   assert.equal($("login-apps").children.length,0);
   assert(!$("groups").textContent.includes(app.name));
   assert(launch().disabled);
   assert(!$("apps-refresh").disabled);
   Object.assign(state,saveResult); failList=false;
   $("apps-refresh").click();await tick();
   assert.equal($("apps-rows").children.length,1);
   assert(!launch().disabled);
 }
 console.log("PASS: rule, group, profile, bulk and gateway saves survive list failure and recover on refresh");
 w.close();
})().catch(e=>{console.error(e);process.exitCode=1});
