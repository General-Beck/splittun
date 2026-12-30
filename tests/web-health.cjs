// Run the real UI against synthetic RPC replies and a deterministic poll clock.
const {JSDOM} = require("jsdom");
const fs = require("node:fs");
const assert = require("node:assert/strict");
const tick = () => new Promise(resolve => setImmediate(resolve));
const html = fs.readFileSync("web/index.html", "utf8");
const js = fs.readFileSync("web/app.js", "utf8");

async function check(edition) {
  const {window:w} = new JSDOM(html.replace("{{EDITION}}", edition).replace("{{LANG}}", "ru"), {
    url:"http://127.0.0.1:9177/#key=" + "0".repeat(64), runScripts:"outside-only", pretendToBeVisual:true
  });
  const d = w.document, $ = id => d.getElementById(id);
  w.HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  w.HTMLDialogElement.prototype.close = function () { this.open = false; };
  const initial = {failback_delay:0,primary_stable:0};
  let policy = {timers:initial,locked:false}, conflict = false;
  const writes = [];
  const group = name => ({name, interface:"vpn0"});
  const primary = {mode:"primary", interface:"vpn0"};
  const state = {
    mode:"live", installed:true, revision:1, warnings:[], interfaces:[], networks:[],
    draft:{rules:[], groups:[{...group("Full"), interface:"vpn1"}, group("New"), group("Idle")]},
    active:{rules:[], groups:["Full","Removed","Idle"].map(group)},
    exits:{Full:primary}, exit_reasons:{Full:"primary_ready"}
  };
  const row = {group:"Full", interface:"vpn0", exit:primary, state:"unknown",
    observation:"route_present", fresh:true, last_checked_utc:"2026-12-30T13:02:03.123Z"};
  const removed = {...row, group:"Removed", fresh:false, last_checked_utc:null, observation:null};
  const report = {mode:"routes", groups:[removed, row]};
  const calls = [], settings = [], timers = new Map();
  let hidden = false, delay = false, release, fail = false, denied = false;
  Object.defineProperty(d, "hidden", {get:() => hidden});
  w.setTimeout = (fn, ms) => { timers.set(fn, ms); return fn; };
  w.clearTimeout = fn => timers.delete(fn);
  const next = async () => {
    assert.deepEqual([...timers.values()], [5000]);
    const [fn] = timers.keys();
    timers.delete(fn);
    fn();
    await tick();
  };
  const visibility = async value => {
    hidden = value;
    d.dispatchEvent(new w.Event("visibilitychange"));
    await tick();
  };
  w.fetch = async (url, options) => {
    const q = JSON.parse(options.body);
    calls.push(q.op);
    if (q.op === "failback_settings" || q.op === "set_failback") {
      assert.equal(url,"/api");
      assert.equal(options.headers.Authorization, "Bearer " + "0".repeat(64));
      if (q.op === "set_failback") {
        writes.push(q);
        if (conflict) return {ok:false,status:409,json:async()=>({type:"error",data:"Reopen settings."})};
        policy = {timers:q.timers,locked:false};
      }
      return {ok:true,json:async()=>({type:"failback_settings",data:structuredClone(policy)})};
    }
    if (q.op === "set_group_monitor") {
      settings.push(q);
      row.paused=q.paused;
      return {ok:true,json:async()=>({type:"health",data:structuredClone(report)})};
    }
    if (q.op === "health_events") {
      assert.deepEqual(q,{op:"health_events",group:"Full",limit:20});
      return {ok:true,json:async()=>({type:"health_events",data:[{sequence:8,timestamp:"2026-12-30T13:01:00.000Z",previous:"waiting",new:"route_present"}]})};
    }
    if (q.op === "health") {
      assert.equal(url, "/api");
      assert.equal(options.headers.Authorization, "Bearer " + "0".repeat(64));
      assert.deepEqual(q, {op:"health"});
      if (delay) return new Promise(resolve => {
        release = () => resolve({ok:true, json:async () => ({type:"health",data:{mode:"off",groups:[]}})});
      });
      if (denied) return {ok:false,status:403,json:async () => ({type:"error",data:"Denied"})};
      if (fail) throw Error("old daemon");
    }
    const data = {status:state, list:[], startup:{apps:[],tray:false}, icons:{}, events:[], health:report}[q.op];
    return {ok:true, json:async () => ({type:q.op, data:structuredClone(data)})};
  };
  const card = name => [...d.querySelectorAll(".group-card")].find(c => c.querySelector("h3").textContent === name);
  const status = (name = "Full") => card(name).querySelector(".group-health").textContent;
  try {
    w.eval(js);
    await tick();
    const open = async () => { $("failback-open").click(); await tick(); assert($("failback-dialog").open); };
    const change = (id,v) => {
      $(id).value = v;
      $(id).dispatchEvent(new w.Event("input",{bubbles:true}));
    };
    const close = () => $("failback-cancel").click();
    const save = $("failback-save");
    await open();
    assert.equal($("failback-title").textContent,"Возврат на основной выход");
    assert.equal($("failback-delay").value,"0");
    assert(save.disabled);
    for (const v of ["", "-1", "3.5", "1e2", "3601"]) {
      change("failback-delay",v);
      assert(save.disabled);
    }
    change("failback-delay","3600");
    assert(!save.disabled);
    close();
    assert.equal(writes.length,0);
    assert.equal(calls.filter(op => op === "health").length, 1);
    assert.match(status(), /Локальный маршрут есть.*Последняя проверка: 2026-12-30 13:02:03 UTC/);
    assert.equal(card("Full").querySelector("time").dateTime, row.last_checked_utc);
    assert.match(card("Full").textContent, /основной · vpn0.*Связь с узлом не проверялась/);
    assert.match(status("New"), /Только в черновике/);
    assert.match(status("Idle"), /Нет активных назначений/);
    assert.match(status("Removed"), /Ожидание проверки/);
    assert.equal(d.querySelectorAll(".group-health time").length, 1);
    const history = card("Full").querySelector('button[aria-label^="История"]');
    history.focus();
    history.click();
    await tick();
    const count = calls.length;
    row.exit = {mode:"backup", interface:"vpn2"};
    row.failback = {delay_left:17,stable_left:9};
    row.last_checked_utc = "2026-12-30T13:02:08.000Z";
    await next();
    assert.deepEqual(calls.slice(count), ["health"]);
    assert.equal(d.activeElement, history);
    assert.match(card("Full").textContent, /резерв · vpn2.*13:02:08 UTC.*Нет записей/);
    assert.doesNotMatch(card("Full").textContent, /есть основной маршрут/);
    assert.match(card("Full").textContent, /пауза 17 с, стабильность 9 с/);
    delete row.failback;
    await next();
    assert.doesNotMatch(card("Full").textContent, /пауза 17 с/);
    assert(card("New").querySelector(".monitor-toggle").hidden);
    const journal=card("Full").querySelector('button[aria-label^="Журнал доступности:"]');
    journal.click();
    await tick();
    assert.match(card("Full").textContent, /#8.*ожидание приложения → локальный маршрут есть/);
    const toggle=card("Full").querySelector(".monitor-toggle");
    assert(!toggle.hidden);
    assert.equal(settings.length,0);
    toggle.click();
    await tick();
    assert.equal(status(),"Мониторинг приостановлен");
    assert.equal(toggle.textContent,"Возобновить мониторинг");
    await next();
    assert.equal(settings.length,1);
    toggle.click();
    await tick();
    assert.deepEqual(settings,[true,false].map(paused=>({op:"set_group_monitor",group:"Full",interface:"vpn0",paused})));
    assert.match(card("Full").textContent, /#8.*Нет записей/);
    assert.match(status(), /Локальный маршрут есть/);
    for (const [obs, label] of [["no_route","Нет маршрута"], ["waiting","Ожидание приложения"],
      ["system","Системный выход не проверяется"], ["check_error","Ошибка проверки"]]) {
      row.observation = obs;
      await next();
      assert(status().includes(label));
    }
    report.mode = "lab";
    row.observation = "both_replied";
    row.state = "responding";
    await next();
    assert.match(status(), /Отклик подтверждён/);
    row.fresh = false;
    await next();
    assert.match(status(), /Данные устарели.*13:02:08 UTC/);
    assert.doesNotMatch(status(), /Отклик подтверждён/);
    $("language").value = "en";
    $("language").dispatchEvent(new w.Event("change"));
    await tick();
    assert.match(status(), /Stale data.*Last check: 2026-12-30 13:02:08 UTC/);
    assert.match(status("Removed"), /Awaiting first check/);
    row.fresh = true;
    row.observation = "both_silent";
    row.state = "unconfirmed";
    await next();
    assert.match(status(), /Reachability unconfirmed/);
    fail = true;
    await next();
    assert.equal(status(), "Monitoring unavailable");
    assert.equal($("notice").textContent, "");
    fail = false;
    delay = true;
    await next();
    assert.deepEqual([...timers.values()], [4000]); // no second request while pending
    await visibility(true);
    assert.equal(timers.size, 0);
    delay = false;
    await visibility(false);
    release();
    await tick();
    assert.match(status(), /Reachability unconfirmed/);
    report.mode = "off";
    report.groups = [];
    await next();
    assert.equal(status(), "Monitoring off");
    assert(card("Full").querySelector(".monitor-toggle").hidden);
    assert.equal(timers.size, 0);
    await open();
    assert.equal($("failback-title").textContent,"Return to primary");
    change("failback-delay",30);
    change("primary-stable",15);
    save.click(); save.click();
    await tick();
    const chosen = {failback_delay:30,primary_stable:15};
    assert.deepEqual(writes,[{op:"set_failback",expected:initial,timers:chosen}]);
    assert.equal($("failback-message").textContent, "Timers saved.");
    close();
    policy.locked = true;
    await open();
    assert.equal($("primary-stable").value,"15");
    assert(save.disabled && $("failback-delay").disabled && $("primary-stable").disabled);
    close();
    policy.locked = false; conflict = true;
    await open();
    change("primary-stable",20);
    save.click();
    await tick();
    assert.equal($("failback-message").textContent,"Reopen settings.");
    assert(save.disabled && writes.length === 2);
    close();
    denied = true;
    $("refresh").click();
    await tick();
    assert(!$("access").hidden && d.querySelector("main").hidden);
    assert.equal(timers.size, 0);
    assert(calls.every(op => ["status","list","icons","startup","health","events","health_events","set_group_monitor","failback_settings","set_failback"].includes(op)));
    console.log("PASS: Web failback editor RU/EN, bounds, cancel, single save, lock and conflict " + edition);
    assert.equal(settings.length,2);
    console.log("PASS: independent Web health history and explicit per-group pause/resume " + edition);
    console.log("PASS: Web group health " + edition + ", RU/EN, UTC, stale, history, read-only polling, cancellation and auth");
  } finally { w.close(); }
}
(async () => { for (const edition of ["desktop","cli"]) await check(edition); })()
  .catch(error => { console.error(error); process.exitCode = 1; });
