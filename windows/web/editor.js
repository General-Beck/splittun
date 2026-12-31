"use strict";
// In the distributed EXE data-mode is always "local". The separate design
// preview has mock data only and never communicates with a local service.
const $=id=>document.getElementById(id);
const demo=document.documentElement.dataset.mode==="sample";
const key=demo?"":location.hash.slice(1);
if(!demo&&key) history.replaceState(null,"",location.pathname);
const strings={
 proxy:["Маршрут HTTPS","HTTPS routing"],guard:["Фильтр WFP и сети","WFP guard and networks"],port:["Порт","Port"],
 proxyHelp:["Настройте прокси только в выбранных программах или службах. Поддерживаются CONNECT и внешний IPv4:443.","Configure the proxy only in selected programs or services. CONNECT to external IPv4:443 only."],
 serviceHelp:["Запущенные службы с отдельным процессом и доступным путём. Общие процессы не выбираются.","Running services with a dedicated process and readable path. Shared hosts are excluded."],
 services:["Службы","Services"],svcsearch:["Имя службы или путь","Service name or path"],nosvc:["Нет подходящих служб","No matching services"],
 edit:["Путь","Path"],replace:["Заменить","Replace"],cancel:["Отменить замену пути","Cancel path change"],
 unavailable:["Недоступно","Unavailable"],startProxy:["Сохраните JSON, откройте пункт 7 и подтвердите START. Укажите прокси только в выбранных клиентах.","Save JSON, open option 7 and confirm START. Configure the proxy only in selected clients."],
 routeNote:["Вне прокси соединения не перехватываются. Системные маршруты не меняются.","Other connections are not intercepted. No system route changes."],
 badport:["Порт должен быть от 1024 до 65535.","Port must be between 1024 and 65535."],
 title:["Профиль маршрутизации","Routing profile"],refresh:["Обновить","Refresh"],import:["Открыть JSON","Open JSON"],
 subtitle:["Выберите сетевой адаптер и приложения для этого профиля.","Choose a network adapter and applications for this profile."],
 sample:["Пример с вымышленными данными. Доступа к компьютеру нет.","Sample data only. This preview has no access to your PC."],
 adapter:["Сетевой адаптер","Network adapter"],apps:["Приложения","Applications"],add:["Добавить EXE","Add EXE"],
 net:["Сети IPv4","IPv4 networks"],netnote:["Для всех программ на компьютере. Только частные сети /16…/32, до 600 секунд.","All applications on this PC. Private /16 to /32 networks only, up to 600 seconds."],
 cidr:["Подсети, по одной в строке","One network per line"],gateway:["Шлюз IPv4","IPv4 gateway"],
 onlink:["0.0.0.0 означает прямой маршрут, а не автоматический выбор шлюза.","0.0.0.0 is on-link, not an automatic gateway."],
 scope:["Другие выходы для выбранных EXE блокируются. Маршрут через VPN не создаётся автоматически.","Other exits are blocked for selected EXEs. A VPN route is not created automatically."],
 review:["Проверить профиль","Review profile"],privacy:["Сеть изменяется только после подтверждения в консоли.","Network changes require console confirmation."],
 full:["Полный путь к EXE","Full EXE path"],browse:["Обзор…","Browse…"],include:["Добавить","Add"],result:["Проверка профиля","Profile review"],
 next:["Скачайте JSON и откройте его через пункт 3 в SplitTun. Пункт 4 запускает сеанс только после подтверждения.","Download JSON, then use option 3 in SplitTun to preview it. Option 4 starts a session only after confirmation."],
 back:["Назад","Back"],download:["Скачать JSON","Download JSON"],close:["Закрыть","Close"],
 local:["Локально","Local only"],test:["Демо","Demo"],loading:["Загрузка…","Loading…"],offline:["Нет связи","Offline"],
 search:["Найти по названию или пути","Search by name or path"],all:["Все","All"],sel:["Выбрано","Selected"],clear:["Снять все","Deselect"],up:["Активен","Up"],down:["Отключён","Down"],
 visible:["Открыто","Open"],choose:["Адаптер не выбран","No adapter selected"],none:["Нет доступных адаптеров. Подключите адаптер и обновите список.","No adapters available. Connect one and refresh."],
 empty:["Совпадений нет. Измените запрос или добавьте EXE.","No matches. Change the search or add an EXE."],noapps:["Нет выбранных приложений. Откройте вкладку «Все».","No selection. Open the All tab."],
 optional:["Необязательно","Optional"],missing:["Адаптер профиля недоступен. Выберите другой активный адаптер.","Profile adapter unavailable. Choose an active one."],
 filename:["Имя профиля","Profile name"],save:["Сохранить JSON","Save JSON"],
 saved:["JSON передан браузеру для скачивания. Сеть не изменена: ","JSON download requested. Network unchanged: "],
 added:["Добавлено: ","Added: "],badname:["Введите имя файла без пути и служебных символов Windows.","Use a filename without a path or Windows reserved characters."],
 missingExe:["Добавьте приложение или укажите сеть IPv4.","Add an application or IPv4 network."],
 badexe:["Укажите полный путь к локальному .exe, например C:\\Apps\\Client.exe.","Enter an absolute local .exe path, e.g. C:\\Apps\\Client.exe."],
 waiting:["Ожидание окна Windows…","Waiting for Windows…"],limit:["Выберите не более 16 приложений.","Select up to 16 applications."],
 badjson:["Нужен профиль SplitTun для Windows (JSON до 64 КиБ, схема 1 или 2).","Expected a SplitTun Windows profile (JSON up to 64 KiB, schema 1 or 2)."],
 invalidnet:["Проверьте частные подсети IPv4 /16…/32, пересечения и шлюз.","Check private IPv4 networks /16 to /32, overlaps and gateway."],
 auth:["Откройте полную ссылку с ключом из консоли SplitTun. Не пересылайте её.","Open the complete private URL from the SplitTun console. Do not share it."],
 lost:["Нет связи со SplitTun. Запустите web и откройте новую ссылку из консоли.","Cannot reach SplitTun. Start web and use the new console URL."],
 checked:["Проверено на этом компьютере. Настройки ещё не применены.","Checked on this computer. Settings have not been applied."],
 samplecheck:["Демо: проверен только формат. Для работы на ПК замените тестовый адаптер и пути.","Demo: format check only. Replace the sample adapter and paths on your PC."],
 filter:["Ограничение EXE · IPv4 и IPv6","EXE guard · IPv4 and IPv6"],routes:["Маршруты для всех программ · 600 с","PC-wide routes · 600 s"],bind:["Только сети, без ограничения приложений","Networks only, no application restrictions"],
 wait:["Проверка…","Checking…"],pickfail:["Не удалось открыть окно выбора. Вставьте полный путь.","Could not open the file picker. Paste the path."],
 count:["Приложений","Apps"],nets:["Сетей","Networks"],active:["активно","active"],unknown:["Проверьте параметры профиля.","Check profile settings."],
 listnote:["Выбрано","Selected"],of:["из","of"],pathConflict:["Это приложение уже выбрано.","This application is already selected."]
};
let en=false,ready=false,initialized=false,busy=false,only=false,adapter="",checked=null,version="0.13.0-win.preview.4";
let proxy=true,services=[],chosen=new Map(),editing=null;
let adapters=[],apps=[],extra=new Map(),selected=new Map();
const t=k=>strings[k][en?1:0];
const text=(id,v)=>{$(id).textContent=v};
function node(tag,cls,content){const n=document.createElement(tag);if(cls)n.className=cls;if(content!=null)n.textContent=content;return n}
function icon(name){const svg=document.createElementNS("http://www.w3.org/2000/svg","svg"),u=document.createElementNS(svg.namespaceURI,"use");u.setAttribute("href","#"+name);svg.append(u);return svg}
function error(s){text("error",s);$("error").hidden=!s;if(s)$("error").scrollIntoView({block:"nearest"})}
function message(e){return e instanceof Error?e.message:String(e)}
function sample(){
 const base="C:\\Program Files\\";
 const data=[["AmneziaVPN","vpn",12],["Ethernet","adapter",5],["Wi-Fi","wifi",8],["ZeroTier One","nodes",19]];
 return {version,adapters:data.map(([name,kind,index],i)=>({name,kind,index,up:i!==3,guid:"00000000-0000-4000-8000-00000000000"+i})),
 services:["BackupAgent","SyncWorker","MetricsRelay"].map(name=>({name,path:base+name+"\\"+name+".exe"})),
 apps:["Mozilla Firefox\\firefox.exe","Google\\Chrome\\Application\\chrome.exe","Microsoft\\Edge\\Application\\msedge.exe","Telegram Desktop\\Telegram.exe","Microsoft VS Code\\Code.exe","VideoLAN\\VLC\\vlc.exe","Windows Terminal\\WindowsTerminal.exe"].map((p,i)=>({path:base+p,running:[0,3].includes(i)}))};
}
async function api(route,body={}){
 if(demo)throw Error(t("lost"));
 if(!/^[a-f0-9]{64}$/.test(key))throw Error(t("auth"));
 let r;
 try{r=await fetch("/api/"+route,{method:"POST",credentials:"omit",cache:"no-store",redirect:"error",headers:{"Content-Type":"application/json","Authorization":"Bearer "+key,"X-Language":en?"en":"ru"},body:JSON.stringify(body)})}catch{throw Error(t("lost"))}
 if(r.status===403)throw Error(t("auth"));
 const result=await r.json().catch(()=>null);
 if(!r.ok)throw Error(result?.error||(route==="choose"?t("pickfail"):t("unknown")));
 if(!result)throw Error(t("lost"));
 return result;
}
function appName(path){
 const name=path.split("\\").pop().slice(0,-4);
 const names={chrome:"Google Chrome",firefox:"Mozilla Firefox",code:"Visual Studio Code",msedge:"Microsoft Edge",telegram:"Telegram",vlc:"VLC media player",windowsterminal:"Windows Terminal",discord:"Discord",spotify:"Spotify",explorer:"Windows Explorer"};
 return Object.hasOwn(names,name.toLowerCase())?names[name.toLowerCase()]:name;
}
function glyph(path){
 const box=node("span","logo");box.setAttribute("aria-hidden","true");
 const drawings={
 chrome:'<circle cx="16" cy="16" r="15" fill="#ed5045"/><path d="M3 8l13 22a15 15 0 0 0 14-19H16L9 18Z" fill="#fbc13e"/><path d="M3 8a15 15 0 0 0 14 23l8-14-11 4Z" fill="#23a665"/><circle cx="16" cy="16" r="7" fill="#3783ef" stroke="#fff" stroke-width="2"/>',
 firefox:'<circle cx="16" cy="17" r="14" fill="#7141e1"/><path d="M17 2c0 6 7 6 6 14-3-5-10-6-14-1l4-6-6 2-2-5c-8 13 0 25 12 25 15 0 20-18 0-29" fill="#ff7333"/><path d="M17 2c5 7 12 12 7 20C20 29 8 27 6 17c-2 11 11 18 20 10C37 17 26 6 17 2" fill="#ffb52b"/><circle cx="16" cy="18" r="6.5" fill="#8840db"/>',
 telegram:'<circle cx="16" cy="16" r="15" fill="#269fdd"/><path d="m6 15 19-7-4 17-7-5 7-8-10 6Z" fill="white"/>',
 msedge:'<circle cx="16" cy="16" r="15" fill="#17b9b1"/><path fill="#0879d5" d="M1 16C4 6 16 9 18 14 7 20 20 31 30 20 25 36 0 34 1 16"/><path fill="#0754af" d="M12 16c-4 9 16 10 18 4-1 8-21 14-23-1Z"/>',
 code:'<path fill="#1687d7" d="m2 10 4-3 17 11V1l8 4v22l-8 4L6 14l-4-2Z"/><path fill="#29a9ee" d="M2 22 23 1v9L6 25Z"/><path fill="#0864a3" d="m23 1 8 4v22l-8 4Z"/>',
 vlc:'<path d="M13 2h6l8 24H5Z" fill="#f58419"/><path d="M10 11h12l1 3H9Zm-3 8h18l1 3H6Z" fill="white"/><rect x="2" y="25" width="28" height="5" rx="2" fill="#ed7710"/>',
 windowsterminal:'<rect x="1" y="3" width="30" height="26" rx="5" fill="#253348"/><path d="m7 10 6 6-6 6m8 0h9" stroke="#fff" stroke-width="2" fill="none"/>'
 };
 const id=path.split("\\").pop().slice(0,-4).toLowerCase();
 // The SVG comes only from this constant table; executable paths are text.
 if(Object.hasOwn(drawings,id))box.innerHTML='<svg viewBox="0 0 32 32">'+drawings[id]+'</svg>';
 else box.textContent=id.slice(0,2).toUpperCase();
 return box;
}
function current(){return adapters.find(a=>a.guid===adapter&&a.up)}
function networkList(){return proxy?[]:$("nets").value.trim().split(/[,;\s]+/).filter(Boolean)}
function renderServices(){
 const list=$("services"),q=$("findSvc").value.toLowerCase();
 list.replaceChildren();
 const available=new Map(services.map(v=>[v.name.toLowerCase(),v]));
 for(const [id,item] of new Map([...available,...chosen])){
  if(!(item.name+" "+item.path).toLowerCase().includes(q))continue;
  const row=node("label","program"),info=node("span","info"),cb=node("input");
  const offline=available.get(id)?.path!==item.path;
  info.append(node("strong","",item.name),node("small","",item.path));row.title=item.path;
  cb.type="checkbox";cb.checked=chosen.has(id);
  cb.onchange=()=>{
   if(cb.checked&&chosen.size>=16){cb.checked=false;error(t("services")+": 16");return}
   if(cb.checked)chosen.set(id,item);else chosen.delete(id);
   statusLine();if(offline)renderServices();
  };
  row.append(info);if(offline)row.append(node("small","",t("unavailable")));row.append(cb);list.append(row);
 }
 if(!list.children.length)list.append(node("p","empty",t("nosvc")));
}
function mode(){
 $("network").hidden=proxy;$("serviceBox").hidden=$("portBox").hidden=!proxy;
 $("proxyMode").setAttribute("aria-pressed",String(proxy));$("guardMode").setAttribute("aria-pressed",String(!proxy));
 text("modeHint",t(proxy?"proxyHelp":"scope"));
 $("findSvc").placeholder=t("svcsearch");$("findSvc").setAttribute("aria-label",t("svcsearch"));
 $("add").querySelector("span").textContent=t(editing?"replace":"include");$("cancelEdit").hidden=!editing;
 renderServices();statusLine();
}
function items(){
 const all=new Map(apps.map(a=>[a.path.toLowerCase(),a]));
 for(const [k,path] of [...extra,...selected])if(!all.has(k))all.set(k,{path,running:false});
 return [...all.values()];
}
function renderAdapters(){
 const list=$("adapters");list.replaceChildren();
 text("ad-count",adapters.filter(a=>a.up).length+" "+t("of")+" "+adapters.length+" "+t("active"));
 if(!adapters.length)list.append(node("p","empty",ready?t("none"):t("offline")));
 for(const a of adapters){
  const row=node("label","device"),tile=node("span","tile"),info=node("span","info"),radio=node("input");
  const name=a.name||"#"+a.index;
  const kind=/wi-?fi|wireless|wlan/i.test(name)?"wifi":/zero.?tier|tailscale/i.test(name)?"nodes":/tun|vpn|wireguard|amnezia|awg/i.test(name)?"vpn":"adapter";
  tile.append(icon(kind));info.append(node("strong","",name),node("small","state"+(a.up?"":" off"),t(a.up?"up":"down")+"  ·  ID "+a.index));
  radio.type="radio";radio.name="adapter";radio.value=a.guid;radio.checked=adapter===a.guid;radio.disabled=!a.up;
  radio.onchange=()=>{adapter=a.guid;error("");statusLine()};
  row.title=name+" · "+a.guid;row.append(tile,info,radio);list.append(row);
 }
}
function statusLine(){
 const n=networkList().length;
 text("status",(current()?.name||t("choose"))+"   ·   "+t("count")+": "+selected.size+"   ·   "+t(proxy?"services":"nets")+": "+(proxy?chosen.size:n));
 text("svcCount",chosen.size+" / 16");
 text("net-count",n||t("optional"));text("limit",en?"Profile limit: 16 applications":"Лимит профиля: 16 приложений");
 text("selected",t("sel")+" ("+selected.size+")");
 $("clear").disabled=selected.size===0;
 const pending=$("path").value.trim();
 $("check").disabled=$("saveProfile").disabled=busy||!ready||!current()||(!selected.size&&!n&&!pending&&!(proxy&&chosen.size))||$("browse").disabled;
 notice("");
 text("checkLabel",busy?t("wait"):t("review"));
 document.querySelector('[data-t="scope"]').textContent=proxy?"http://127.0.0.1:"+$("port").value+" · "+t("routeNote"):t(n&&!selected.size?"bind":"scope");
}
function renderApps(){
 const all=items(),q=$("search").value.trim().toLowerCase(),list=$("apps"),previous=list.scrollTop;
 list.replaceChildren();text("all",t("all")+" ("+all.length+")");
 $("all").setAttribute("aria-pressed",String(!only));$("selected").setAttribute("aria-pressed",String(only));
 for(const {path,running} of all){
  const id=path.toLowerCase(),name=appName(path);
  if(only&&!selected.has(id)||!id.includes(q)&&!name.toLowerCase().includes(q))continue;
  const row=node("label","program"),info=node("span","info"),cb=node("input");
  info.append(node("strong","",name),node("small","",path));
  cb.type="checkbox";cb.checked=selected.has(id);cb.setAttribute("aria-label",name);
  cb.onchange=()=>{
   if(cb.checked&&selected.size>=16){cb.checked=false;error(t("limit"));return}
   error("");if(cb.checked)selected.set(id,path);else selected.delete(id);
   if(only)renderApps();else statusLine();
  };
  const change=node("button","pathEdit",t("edit"));change.type="button";change.title=t("edit")+": "+path;
  change.onclick=e=>{e.preventDefault();editing=id;$("path").value=path;text("invalid","");text("picknote","");mode();$("path").focus();$("path").select()};
  row.title=path;row.append(glyph(path),info);if(running)row.append(node("span","live",t("visible")));row.append(change,cb);list.append(row);
 }
 if(!list.children.length)list.append(node("p","empty",only&&!selected.size?t("noapps"):t("empty")));
 list.scrollTop=previous;statusLine();
}
function render(){
 document.documentElement.lang=en?"en":"ru";
 document.querySelectorAll("[data-t]").forEach(e=>e.textContent=t(e.dataset.t));
 document.querySelectorAll(".icon.cancel").forEach(e=>e.setAttribute("aria-label",t("close")));
 $("ru").setAttribute("aria-pressed",String(!en));$("en").setAttribute("aria-pressed",String(en));
 $("search").placeholder=t("search");$("search").setAttribute("aria-label",t("search"));
 text("subtitle",t(demo?"sample":"subtitle"));text("version","SplitTun  "+version);
 text("connection",t(demo?"test":ready?"local":"offline"));$("connection").className="badge"+(demo?" demo":ready?"":" off");
 text("clear",t("clear"));text("picknote","");$("browse").hidden=demo;
 renderAdapters();renderApps();mode();
}
async function refresh(){
 $("reload").disabled=true;ready=false;statusLine();error("");text("connection",t("loading"));
 try{
  const data=demo?sample():await api("catalog");
  adapters=data.adapters;apps=data.apps;services=data.services||[];version=data.version;
  if(!demo)apps.sort((a,b)=>Number(b.running)-Number(a.running)||appName(a.path).localeCompare(appName(b.path)));
  if(!initialized){
   if(demo){adapter=adapters[0].guid;for(const i of [0,3])selected.set(apps[i].path.toLowerCase(),apps[i].path)}
   else en=data.en;
   initialized=true;
  }
  if(adapter&&!current()){adapter="";error(t("missing"))}
  ready=true;
 }catch(e){ready=false;error(message(e))}
 finally{$("reload").disabled=false;render()}
}
function reserved(s){return /^(con|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³])$/i.test(s.split(".")[0].trimEnd())}
function exeOK(s){return typeof s==="string" && /^[a-z]:\\[^<>:"/|?*\x00-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]+\.exe$/i.test(s)&&s.slice(3).split("\\").every(p=>p&&!/[. ]$/.test(p)&&!reserved(p))&&new TextEncoder().encode(s).length<=1024}
function ip(s){if(!/^(\d{1,3}\.){3}\d{1,3}$/.test(s))return -1;const parts=s.split(".");return parts.some(n=>+n>255||String(+n)!==n)?-1:parts.reduce((a,x)=>a*256+Number(x),0)}
function validate(p){
 if(!p||![1,2].includes(p.schema)||typeof p.adapter!=="string"||!/^[\da-f]{8}(-[\da-f]{4}){3}-[\da-f]{12}$/i.test(p.adapter)||!Array.isArray(p.apps)||!Array.isArray(p.networks)||Object.keys(p).some(k=>!["schema","adapter","networks","gateway","apps","services","https_port"].includes(k)))throw Error(t("badjson"));
 const sv=p.services===undefined?[]:p.services;
 if(!Array.isArray(sv)||sv.length>16||sv.some(v=>!v||!exeOK(v.path)||typeof v.name!=="string"||!v.name||new TextEncoder().encode(v.name).length>256||/[\\/\x00-\x1f]/.test(v.name)||Object.keys(v).length!==2)||new Set(sv.map(v=>v.name.toLowerCase())).size!==sv.length)throw Error(t("badjson"));
 if(p.schema===1&&(sv.length||p.https_port!=null)||p.schema===2&&p.networks.length||!sv.length&&!p.apps.length&&!p.networks.length)throw Error(t("badjson"));
 if(p.schema===2&&(!Number.isInteger(p.https_port)||p.https_port<1024||p.https_port>65535))throw Error(t("badport"));
 if(p.apps.length>16)throw Error(t("limit"));
 if(!p.apps.every(exeOK)||new Set(p.apps.map(a=>a.toLowerCase())).size!==p.apps.length)throw Error(t("badexe"));
 if(!p.networks.length){if(p.gateway!=null)throw Error(t("invalidnet"));return}
 const g=ip(p.gateway),ranges=[];
 if(p.networks.length>16||typeof p.gateway!=="string"||g<0||g!==0&&(g<16777216||g>>>24===127||g>>>24>=224||g>>>16===0xa9fe))throw Error(t("invalidnet"));
 for(const cidr of p.networks){
  if(typeof cidr!=="string"||!/^(\d+\.){3}\d+\/(1[6-9]|2\d|3[0-2])$/.test(cidr))throw Error(t("invalidnet"));
  const [address,bits]=cidr.split("/"),a=ip(address),size=2**(32-Number(bits)),end=a+size;
  if(a<0||!(a>>>24===10||a>>>20===0xac1||a>>>16===0xc0a8)||a%size||a<=g&&g<end||ranges.some(([l,r])=>a<r&&end>l))throw Error(t("invalidnet"));
  ranges.push([a,end]);
 }
}
function plan(){
 if(proxy)return {schema:2,adapter,apps:[...selected.values()],services:[...chosen.values()],https_port:Number($("port").value),networks:[],gateway:null};
 const networks=networkList();return {schema:1,adapter,apps:[...selected.values()],networks,gateway:networks.length?$("gateway").value.trim():null};
}
async function review(){
 if(!flushPath())return;
 error("");busy=true;statusLine();const p=plan(),a=current();
 try{
  validate(p);const result=demo?p:await api("preview",p);
  if(!current()||current().guid!==a.guid||JSON.stringify(p)!==JSON.stringify(plan()))return;
  checked=result;const group=$("summary");group.replaceChildren();
  function part(title,values){group.append(node("b","",title));for(const v of values)group.append(node("div","",v))}
  part(t("adapter"),[a.name+" · ID "+a.index,a.guid]);
  if(result.schema===2)part(t("proxy"),["http://127.0.0.1:"+result.https_port]);
  if(result.apps.length)part(t(result.schema===2?"apps":"filter"),result.apps);
  if(result.services?.length)part(t("services"),result.services.map(v=>v.name+" · "+v.path));
  document.querySelector('[data-t="next"]').textContent=t(result.schema===2?"startProxy":"next");
  if(result.networks.length)part(t("routes"),result.networks.map(n=>n+" → "+result.gateway));
  text("reviewNote",t(demo?"samplecheck":"checked"));$("review").showModal();
 }catch(e){error(message(e))}finally{busy=false;statusLine()}
}
function include(value){
 const p=value.trim().replace(/^"(.*)"$/,"$1").replaceAll("/","\\");if(!exeOK(p))throw Error(t("badexe"));
 const k=p.toLowerCase();if(k!==editing&&selected.has(k))throw Error(t("pathConflict"));if(selected.size>=16&&!selected.has(editing))throw Error(t("limit"));
 if(editing){selected.delete(editing);extra.delete(editing);editing=null;mode()}
 extra.set(k,p);selected.set(k,p);only=true;$("search").value="";$("path").value="";
 $("path").removeAttribute("aria-invalid");text("invalid","");text("picknote",t("added")+p);
 error("");renderApps();$("apps").scrollTop=$("apps").scrollHeight;
}
function flushPath(required=false){
 if(!required&&!editing&&!$("path").value.trim())return true;
 try{include($("path").value);return true}
 catch(e){text("invalid",message(e));text("picknote","");$("path").setAttribute("aria-invalid","true");$("path").focus();return false}
}
function notice(msg,warn=false){text("saveNotice",msg);$("saveNotice").classList.toggle("warning",warn)}
function filename(){
 const name=$("filename").value.trim().replace(/(?:\.json)+$/i,"").trim();
 if(!name||name.length>100||/[<>:"/\\|?*\x00-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]/.test(name)||name.endsWith(".")||reserved(name)){
  $("filename").setAttribute("aria-invalid","true");throw Error(t("badname"));
 }
 $("filename").value=name;$("filename").removeAttribute("aria-invalid");return name+".json";
}
function saveJSON(fromReview=false){
 if(!fromReview&&!flushPath())return;
 try{
  if(!ready||!current())throw Error(t("choose"));
  const profile=fromReview?checked:plan();
  if(!profile||!profile.apps.length&&!profile.networks.length&&!profile.services?.length)throw Error(t("missingExe"));
  validate(profile);
  const name=filename(),data=new Blob([JSON.stringify(profile,null,2)+"\n"],{type:"application/json;charset=utf-8"});
  if(data.size>65536)throw Error(t("badjson"));
  const a=node("a");a.href=URL.createObjectURL(data);a.download=name;
  document.body.append(a);a.click();a.remove();setTimeout(()=>URL.revokeObjectURL(a.href),30000);
  error("");notice(t("saved")+name);
 }catch(e){notice(message(e),true)}
 if(fromReview)$("review").close();
 if($("filename").hasAttribute("aria-invalid"))$("filename").focus();
 $("saveNotice").scrollIntoView({block:"nearest"});
}
$("check").querySelector("span").id="checkLabel";
$("proxyMode").onclick=()=>{proxy=true;mode()};$("guardMode").onclick=()=>{proxy=false;mode()};
$("port").oninput=statusLine;$("findSvc").oninput=renderServices;
$("cancelEdit").onclick=()=>{editing=null;$("path").value="";$("path").oninput();mode()};
$("ru").onclick=()=>{en=false;render()};$("en").onclick=()=>{en=true;render()};
$("reload").onclick=refresh;$("search").oninput=()=>{$("apps").scrollTop=0;renderApps()};
for(const v of ["all","selected"])$(v).onclick=()=>{only=v==="selected";$("apps").scrollTop=0;renderApps()};
$("clear").onclick=()=>{selected.clear();only=false;renderApps();error("")};
$("nets").oninput=$("gateway").oninput=statusLine;
$("path").oninput=()=>{text("invalid","");text("picknote","");$("path").removeAttribute("aria-invalid");statusLine()};
$("filename").oninput=()=>{$("filename").removeAttribute("aria-invalid");notice("")};
$("filename").onblur=()=>{$("filename").value=$("filename").value.trim().replace(/(?:\.json)+$/i,"")};
$("exeform").onsubmit=e=>{e.preventDefault();if(flushPath(true))$("path").focus()};
$("browse").onclick=async()=>{
 const b=$("browse");b.disabled=true;text("invalid","");text("picknote",t("waiting"));statusLine();
 try{const r=await api("choose");text("picknote","");if(r.path){$("path").value=r.path;flushPath(true)}}
 catch(e){text("picknote","");text("invalid",message(e)||t("pickfail"))}finally{b.disabled=false;statusLine()}
};
document.querySelectorAll(".cancel").forEach(b=>b.onclick=()=>b.closest("dialog").close());
$("import").onclick=()=>$("file").click();
$("file").onchange=async e=>{
 const f=e.target.files[0];e.target.value="";if(!f)return;
 try{
  if(f.size>65536)throw Error(t("badjson"));
  const p=JSON.parse(await f.text());validate(p);
  proxy=p.schema===2;editing=null;$("port").value=p.https_port||18761;$("findSvc").value="";
  chosen=new Map((p.services||[]).map(v=>[v.name.toLowerCase(),v]));
  $("path").value="";$("path").removeAttribute("aria-invalid");text("invalid","");
  $("filename").value=f.name.replace(/\.json$/i,"");$("filename").removeAttribute("aria-invalid");
  adapter=p.adapter.toLowerCase();selected=new Map(p.apps.map(p=>[p.toLowerCase(),p]));extra=new Map(selected);
  $("nets").value=p.networks.join("\n");$("gateway").value=p.gateway||"";$("network").open=!!p.networks.length;
  only=!!selected.size;$("search").value="";if(!current()){adapter="";error(t("missing"))}else error("");
  render();
 }catch(e){error(e instanceof SyntaxError?t("badjson"):message(e))}
};
$("check").onclick=review;
$("saveProfile").onclick=()=>saveJSON();
$("download").onclick=()=>saveJSON(true);
if(demo)$("filename").value="splittun-example";
refresh();
