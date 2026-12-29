// Simulate the tray deep link with a non-secret, synthetic one-time value.
const {JSDOM} = require("jsdom");
const fs = require("node:fs");
const assert = require("node:assert/strict");
const html = fs.readFileSync("web/index.html", "utf8");
const js = fs.readFileSync("web/app.js", "utf8");
async function check(server, saved, expected) {
  const page = new JSDOM(html.replace("{{LANG}}", server), {
    url: "http://127.0.0.1:9177/#once=fixture&view=about",
    runScripts: "outside-only"
  });
  const w = page.window, d = w.document;
  w.HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  w.HTMLDialogElement.prototype.close = function () { this.open = false; };
  if (saved) w.localStorage.setItem("splittun-language", saved);
  const requests = [];
  w.fetch = async (url, options) => {
    const lang = options.headers["Accept-Language"];
    requests.push([url, JSON.parse(options.body), lang]);
    return {ok: false, json: async () => ({data: lang === "en" ? "Expired fixture" : "Ссылка устарела"})};
  };
  try {
    w.eval(js);
    await new Promise(resolve => setImmediate(resolve));
    const en = expected === "en";
    assert.equal(d.documentElement.lang, expected);
    assert.equal(d.getElementById("language").value, expected);
    assert.equal(w.location.hash, "");
    assert.deepEqual(requests, [["/api/login", "fixture", expected]]);
    const dialog = d.getElementById("about");
    assert(dialog.open);
    assert(!dialog.textContent.includes("fixture"));
    assert.equal(d.getElementById("about-open").getAttribute("aria-label"), en ? "About" : "О программе");
    assert.equal(d.getElementById("about-close").textContent, en ? "Close" : "Закрыть");
    assert.match(dialog.textContent, en ? /primary interface/ : /основной выход/);
    assert.equal(d.getElementById("notice").textContent, en ? "Expired fixture" : "Ссылка устарела");
    if (en) {
      assert.doesNotMatch(d.documentElement.textContent, /[а-яё]/i);
      for (const node of d.querySelectorAll("[aria-label], [placeholder], [title]")) {
        assert.doesNotMatch([node.getAttribute("aria-label"), node.placeholder, node.title].join(" "), /[а-яё]/i);
      }
    }
    d.getElementById("about-close").click();
    assert(!dialog.open);
  } finally { w.close(); }
}
(async () => {
  await check("{{LANG}}", null, "ru");
  await check("en", null, "en");
  await check("en", "ru", "ru");
  await check("ru", "en", "en");
  const {window: w} = new JSDOM(html, {url: "http://127.0.0.1:9177/", runScripts: "outside-only"});
  try {
    w.eval(js);
    await new Promise(resolve => setImmediate(resolve));
    const language = w.document.getElementById("language");
    const access = w.document.getElementById("access");
    assert(!access.hidden);
    assert.match(access.textContent, /Ключ доступа/);
    language.value = "en";
    language.dispatchEvent(new w.Event("change"));
    assert.match(access.textContent, /Access key/);
  } finally { w.close(); }
  const page = new JSDOM(html.replace("{{EDITION}}", "cli").replace("{{LANG}}", "en"), {
    url: "https://192.0.2.10:9177/", runScripts: "outside-only"
  });
  const browser = page.window, d = browser.document;
  const calls = [];
  browser.fetch = async (_, opts) => {
    const op = JSON.parse(opts.body).op;
    calls.push(op);
    if (opts.headers.Authorization !== "Bearer " + "a".repeat(64))
      return {status:403,ok:false,json:async()=>({type:"error",data:"Denied"})};
    const data = op === "list" ? [] : {mode:"demo", draft:{rules:[]}, active:null, revision:0, warnings:[], interfaces:[], networks:[]};
    return {status:200,ok:true,json:async()=>({type:op,data})};
  };
  try {
    browser.eval(js);
    assert(d.getElementById("login-panel").hidden);
    assert(d.querySelector("main").hidden);
    assert.deepEqual(calls, []);
    for (const c of ["b","a"]) {
      d.getElementById("access-key").value = c.repeat(64);
      d.getElementById("access").dispatchEvent(new browser.Event("submit", {cancelable:true}));
      await new Promise(resolve=>setImmediate(resolve));
      assert.equal(d.getElementById("access-key").value, "");
      assert.equal(d.querySelector("main").hidden, c==="b");
      assert.equal(browser.sessionStorage.getItem("splittun-key"), c==="b" ? null : c.repeat(64));
      assert.equal(browser.location.hash, "");
    }
    assert.deepEqual(calls, ["status","status","list"]);
    assert.equal(d.getElementById("endpoint").textContent, "192.0.2.10:9177 · HTTPS");
    console.log("PASS: remote CLI Web sign-in, no key in URL, no tray or icon requests");
  } finally { browser.close(); }
  console.log("PASS: RU/EN tray About, choice persistence, localized login errors, fragment cleared");
})().catch(error => { console.error(error); process.exitCode = 1; });
