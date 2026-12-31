"use strict";
const $ = id => document.getElementById(id);
const desktopEdition = document.documentElement.dataset.edition !== "cli";
$("endpoint").textContent = location.host + (location.protocol === "https:" ? " · HTTPS" : " · HTTP");
$("login-panel").hidden = !desktopEdition;
let language = document.documentElement.lang === "en" ? "en" : "ru";
try {
  const saved = localStorage.getItem("splittun-language");
  if (saved === "en" || saved === "ru") language = saved;
} catch { /* Storage can be disabled. */ }
const t = (ru, en) => language === "en" ? en : ru;
const missingKey = () => t("Откройте полный адрес из вывода команды splittun web.", "Open the full URL printed by splittun web.");
// Capture only static text. Never translate app names, rule values or other user data.
const labels = [...document.querySelectorAll("[data-en]")].map(node => {
  const text = node.firstChild;
  return {text, ru: text.nodeValue, en: node.dataset.en};
});
function localize() {
  document.documentElement.lang = $("language").value = language;
  for (const {text, ru, en} of labels) text.nodeValue = t(ru, en);
  $("language").title = $("language").ariaLabel = t("Язык", "Language");
  $("about-open").title = $("about-open").ariaLabel = t("О программе", "About");
  $("apps-search").placeholder = t("Имя или идентификатор приложения", "App name or ID");
}
localize();
$("language").addEventListener("change", () => {
  language = $("language").value;
  try { localStorage.setItem("splittun-language", language); } catch { /* Session only. */ }
  localize();
  // Fetch localized diagnostics without resubmitting forms or replaying a tray code.
  if (!key && !once) showAccess();
  else if (state && !busy && !appsBusy && !loginBusy) {
    $("login-feedback").textContent = "";
    act({op: "status"});
  } else render();
});
const openAbout = new URLSearchParams(location.hash.slice(1)).get("view") === "about";
$("about-open").addEventListener("click", () => $("about").showModal());
$("about-close").addEventListener("click", () => $("about").close());
let key = sessionStorage.getItem("splittun-key") || "";
const fragment = new URLSearchParams(location.hash.slice(1)).get("key");
if (fragment && location.protocol === "http:" && /^[0-9a-f]{64}$/.test(fragment)) {
  key = fragment;
  sessionStorage.setItem("splittun-key", key);
  history.replaceState(null, "", "/");
}
const once = new URLSearchParams(location.hash.slice(1)).get("once");
if (once || openAbout || fragment) history.replaceState(null, "", "/");
let state = null, editing = null, editRevision = 0, pending = null, busy = false;
let apps = [], appsBusy = false, appsLoaded = false, appsError = "", listRevision = 0;
let startup = null, loginBusy = false, iconsLoaded = false;
const pictures = new Map();
const selectedApps = new Set();
function showAccess(error = "") {
  stopHealth();
  key = "";
  sessionStorage.removeItem("splittun-key");
  $("access-error").textContent = error;
  $("access").hidden = false;
  document.querySelector("main").hidden = true;
  $("logout").hidden = $("status").hidden = true;
  for (const dialog of document.querySelectorAll("dialog[open]")) dialog.close();
  $("access-key").value = "";
  $("access-key").focus();
}
$("access").addEventListener("submit", async e => {
  e.preventDefault();
  if (busy) return;
  const candidate = $("access-key").value;
  $("access-key").value = "";
  key = candidate;
  await act({op:"status"});
  if (key === candidate && state && $("access").hidden) sessionStorage.setItem("splittun-key", key);
});
$("logout").addEventListener("click", () => {
  stopHealth();
  sessionStorage.removeItem("splittun-key");
  location.replace("/");
});
function el(tag, value = "", cls = "") {
  const node = document.createElement(tag);
  node.textContent = value;
  if (cls) node.className = cls;
  return node;
}
function notify(text, error = false) {
  $("notice").textContent = text;
  $("notice").hidden = !text;
  $("notice").classList.toggle("error", error);
}
function editorError(dialog, field, error) {
  if ($(dialog).open) $(field).textContent = error.message;
  else notify(error.message, true);
}
async function rpc(request, endpoint = "/api", whole = false, signal) {
  if (!key) throw Error(missingKey());
  const response = await fetch(endpoint, {
    method: "POST", signal,
    headers: {"Content-Type": "application/json", "Authorization": "Bearer " + key, "Accept-Language": language},
    body: JSON.stringify(request)
  });
  const responseBody = await response.json();
  if (signal?.aborted) throw Error("Cancelled");
  if (response.status === 403) showAccess(responseBody.data);
  if (!response.ok || responseBody.type === "error") throw Error(responseBody.data || t("Запрос не выполнен.", "Request failed."));
  return whole ? responseBody : responseBody.data;
}
function equivalent(a, b) { return JSON.stringify(a) === JSON.stringify(b); }
function list(container, items) { container.replaceChildren(...items.map(s => el("li", s))); }
function commandButton(name, label, handler, disabled) {
  const button = el("button", name);
  button.type = "button";
  button.setAttribute("aria-label", label);
  button.title = label;
  button.disabled = !!disabled;
  button.addEventListener("click", handler);
  return button;
}
function targetLabel(name) {
  const label = state?.draft?.connections?.[name];
  if (typeof label === "string" && label) return label + " · " + name;
  if (/^(xfrm|vti)/i.test(name)) return "IPsec · " + name;
  if (/^ppp/i.test(name)) return "PPP · " + name;
  if (/^zt/i.test(name)) return "ZeroTier · " + name;
  if (/amnezia|^awg/i.test(name)) return "Amnezia · " + name;
  for (const [pattern, title] of [[/^podman/, "Podman"], [/^docker/, "Docker"], [/^virbr/, "KVM"], [/^wl/, "Wi-Fi"], [/^wg/, "WireGuard"], [/^tailscale/, "Tailscale"], [/^(en|eth)/, "LAN"], [/^tun/, "VPN"]]) {
    if (pattern.test(name)) return title + " · " + name;
  }
  return name;
}
// The target list holds groups ("group:name") and single interfaces.
const targetGroup = () => {
  const value = $("apps-target").value;
  return value.startsWith("group:") ? state?.draft.groups?.find(g => g.name === value.slice(6)) : undefined;
};
const targetDev = () => targetGroup()?.interface ?? $("apps-target").value;
// Options for the interface selected in the application panel.
let gateways = {dev: "", items: [], loading: false, error: ""}, gatewayTouched = false;
const draftGateway = dev => state?.draft.gateways?.[dev] || "";
function onLink(iface) { return iface?.ipv4.some(a => Number(a.split("/")[1]) <= 30); }
function gatewayLabel(g) {
  const origin = {zerotier: t("шлюз сети ZeroTier · ", "ZeroTier network gateway · "), route: t("шлюз системного маршрута · ", "system route gateway · "), neighbor: ""}[g.origin];
  return g.address + " · " + origin + (g.online ? t("на связи", "online") : t("сейчас не подтверждён", "not currently verified"));
}
function gatewayValue() { return $("gateway").value === "manual" ? $("gateway-manual").value.trim() : $("gateway").value; }
function renderGateway() {
  const dev = targetDev(), iface = state?.interfaces.find(i => i.name === dev), saved = draftGateway(dev);
  $("gateway-box").hidden = !iface || !onLink(iface) && !saved;
  if ($("gateway-box").hidden) return;
  if (!gatewayTouched) {
    const items = gateways.dev === dev ? gateways.items : [];
    const options = [new Option(gateways.loading ? t("Ищем узлы…", "Finding peers…") : t("Не задан: системные маршруты", "Not set: use system routes"), "")];
    if (saved && !items.some(g => g.address === saved)) options.push(new Option(saved + t(" · указан вручную", " · entered manually"), saved));
    options.push(...items.map(g => new Option(gatewayLabel(g), g.address)), new Option(t("Ввести вручную…", "Enter manually…"), "manual"));
    $("gateway").replaceChildren(...options);
    $("gateway").value = saved;
  }
  $("gateway-manual-box").hidden = $("gateway").value !== "manual";
  const locked = busy || appsBusy;
  $("gateway").disabled = $("gateway-manual").disabled = locked;
  const value = gatewayValue();
  $("gateway-save").disabled = locked || value === saved || $("gateway").value === "manual" && !value;
}
async function loadGateways() {
  const dev = targetDev();
  gatewayTouched = false;
  gateways = {dev, items: [], loading: false, error: ""};
  if (!dev || !onLink(state?.interfaces.find(i => i.name === dev))) return appButtons();
  gateways.loading = true; appButtons();
  let items = [], error = "";
  try { items = await rpc({op: "gateways", interface: dev}); } catch (e) { error = e.message; }
  if (targetDev() !== dev) return;
  gateways = {dev, items, loading: false, error};
  appButtons();
}
async function saveGateway() {
  const dev = targetDev(), value = gatewayValue();
  if (value && !/^\d{1,3}(\.\d{1,3}){3}$/.test(value)) return notify(t("Введите адрес IPv4, например 10.55.0.245.", "Enter an IPv4 address, for example 10.55.0.245."), true);
  const config = structuredClone(state.draft), next = {...config.gateways};
  if (value) next[dev] = value; else delete next[dev];
  if (Object.keys(next).length) config.gateways = next; else delete config.gateways;
  appsBusy = true; renderApps();
  try {
    state = await rpc({op: "save", revision: state.revision, config});
    gatewayTouched = false; $("gateway-manual").value = "";
    await reloadApps(value ?
      t(`Шлюз ${value} сохранён в черновике. Он заработает после применения.`, `Gateway ${value} saved to the draft. Apply the draft to use it.`) :
      t("Шлюз убран из черновика.", "Gateway removed from the draft."));
  } catch (error) { notify(error.message, true); }
  finally { appsBusy = false; render(); }
}
// Networks that stay reachable through their own interface for the ticked applications.
let direct = [], manualDirect = [];
const same = (a, b) => a.network === b.network && a.interface === b.interface;
const plus = items => items?.length ? t(" + сети: ", " + networks: ") + items.map(networkLabel).join(", ") : "";
function networkLabel(d) {
  return targetLabel(d.interface) + (d.network ? " · " + d.network : "");
}
function networkChoices(kept = []) {
  const links = state.interfaces.filter(i => i.kind !== "veth" &&
    (state.networks.some(d => d.interface === i.name) || ["bridge","ethernet"].includes(i.kind) || /^zt/.test(i.name)))
    .sort((a,b) => Number(b.up)-Number(a.up) || targetLabel(a.name).localeCompare(targetLabel(b.name)))
    .map(i => ({interface:i.name}));
  for (const d of kept) if (!links.some(k=>same(k,d))) links.push(d);
  return links;
}
function networkHint(d) {
  if (d.network) return t("Фиксированная подсеть", "Fixed subnet");
  const count = state.networks.filter(n => n.interface === d.interface).length;
  if (count) return t("Автоматически · подсетей: ", "Automatic · subnets: ") + count;
  return state.interfaces.find(i=>i.name===d.interface)?.up ? t("Ожидание подсети", "Waiting for a subnet") : t("При подключении", "When connected");
}
function networkTile(d, checked, locked) {
  const label = el("label", "", "direct-item"), box = el("input"), text = el("span");
  box.type = "checkbox"; box.value = JSON.stringify(d); box.checked = checked; box.disabled = locked;
  text.append(el("span", networkLabel(d), "rule-name"), el("span", networkHint(d), "detail"));
  label.append(box, text);
  return label;
}
function drawNetworks(list, main, selected, locked = false) {
  const tiles = networkChoices(selected).filter(d=>d.interface!==main).map(d=>
    networkTile(d, selected.some(x=>same(x,d)), locked));
  list.replaceChildren(...(tiles.length ? tiles : [el("p",t("Другие сети не обнаружены", "No other networks found"),"footnote")]));
}
function selectedNetworks(list) {
  return [...list.querySelectorAll("input:checked")].map(box => JSON.parse(box.value));
}
function chosenDirect() { return direct.filter(d => d.interface !== targetDev()); }
function renderDirect() {
  const target = targetDev(), locked = busy || appsBusy;
  $("direct-box").hidden = !state || !target || !!targetGroup();
  if (!state) return;
  const known = networkChoices([...manualDirect,...direct]);
  const visible = known.filter(d => d.interface !== target);
  $("direct-list").replaceChildren(...visible.map(d => {
    const label = networkTile(d, direct.some(x => same(x,d)), locked), box = label.querySelector("input");
    box.addEventListener("change", () => {
      direct = direct.filter(x => !same(x, d));
      if (box.checked) direct.push(d);
      appButtons();
    });
    return label;
  }));
  const menu = $("direct-interface"), current = menu.value;
  menu.replaceChildren(...state.interfaces.map(i => new Option(targetLabel(i.name), i.name)));
  menu.value = state.interfaces.some(i => i.name === current) ? current :
    state.interfaces.find(i => i.up && i.kind === "ethernet")?.name ?? state.interfaces[0]?.name ?? "";
  menu.disabled = $("direct-network").disabled = locked;
  $("direct-add").disabled = locked || !$("direct-network").value.trim();
  $("direct-global").disabled = locked || !chosenDirect().length;
}
function addDirect() {
  const network = $("direct-network").value.trim(), item = {network, interface: $("direct-interface").value};
  if (!/^[0-9a-f:.]+\/\d{1,3}$/i.test(network) || /\/0+$/.test(network)) return notify(t("Введите сеть в формате CIDR, например 192.168.50.0/24. Для одного адреса используйте /32.", "Enter a network in CIDR notation, for example 192.168.50.0/24. Use /32 for a single address."), true);
  if (item.interface === targetDev()) return notify(t("Эта сеть и так пойдёт через выбранный интерфейс.", "This network already uses the selected interface."), true);
  if (!manualDirect.some(d => same(d, item))) manualDirect.push(item);
  if (!direct.some(d => same(d, item))) direct.push(item);
  $("direct-network").value = "";
  notify("");
  appButtons();
}
function openForComputer() {
  const config = structuredClone(state.draft);
  const covered = d => config.rules.some(r => r.enabled !== false && r.kind === "network" && r.value === d.network && r.interface === d.interface);
  const current = chosenDirect().flatMap(d => d.network ? [d] : state.networks.filter(n=>n.interface===d.interface));
  if (!current.length) return notify(t("Отмеченные сети сейчас не подключены.", "The selected networks are not connected."),true);
  const fresh = current.filter((d,n) => !covered(d) && current.findIndex(x=>same(d,x))===n);
  if (!fresh.length) return notify(t("Правила для отмеченных сетей уже есть в черновике.", "The draft already contains rules for the selected networks."));
  config.rules.unshift(...fresh.map(d => ({name: t("Сеть ", "Network ") + d.network, kind: "network", value: d.network, interface: d.interface, enabled: true})));
  const networks = fresh.map(d => d.network).join(", ");
  act({op: "save", revision: state.revision, config}, t(
    `Правила для всего компьютера добавлены в начало черновика: ${networks}. Примените черновик, чтобы они заработали.`,
    `System-wide rules added at the top of the draft: ${networks}. Apply the draft to enable them.`));
}
function targetNote(iface) {
  if (!iface) return "";
  if (!iface.up) return t("Интерфейс не поднят: подходящий трафик не будет отправлен через него.", "This interface is down. Matching traffic will not be sent through it.");
  const gateway = draftGateway(iface.name);
  if (gateway) return t(
    `Интернет IPv4 пойдёт через ${gateway}. Шлюз общий для всех правил этого интерфейса.`,
    `IPv4 internet traffic will use ${gateway}. All rules for this interface share the gateway.`);
  const offered = gateways.dev === iface.name && gateways.items.find(g => g.origin === "zerotier");
  if (offered && !iface.default4) return t("Без шлюза доступны только сети ZeroTier. Для выхода в интернет ваша сеть предлагает ", "Without a gateway, only ZeroTier networks are accessible. Your network offers this gateway for internet access: ") + offered.address + ".";
  if (!iface.default4 && !iface.default6) return t("Нет маршрута по умолчанию: доступны только уже настроенные сети этого интерфейса.", "No default route. Only networks already configured on this interface are accessible.");
  if (!iface.default6) return t("Есть маршрут по умолчанию только для IPv4.", "Only IPv4 has a default route.");
  return iface.default4 ? t("Есть маршруты по умолчанию для IPv4 и IPv6.", "Both IPv4 and IPv6 have default routes.") : t("Есть маршрут по умолчанию только для IPv6.", "Only IPv6 has a default route.");
}
function appButtons() {
  const selected = apps.filter(a => selectedApps.has(a.id));
  const group = targetGroup();
  const iface = state?.interfaces.find(i => i.name === targetDev());
  $("apps-target-note").textContent = (group ? describeGroup(group) + ". " : "") + targetNote(iface) + (gateways.error ? t(" Список узлов не получен: ", " Could not load peers: ") + gateways.error : "");
  renderGateway();
  renderDirect();
  $("apps-count").textContent = selected.length + t(" выбрано", " selected");
  $("apps-assign").disabled = busy || appsBusy || !state || !$("apps-target").value || !selected.length || selected.some(a => a.unavailable);
  $("apps-remove").disabled = busy || appsBusy || !state || !selected.some(a => a.draft_interface);
  $("apps-apply").disabled = busy || appsBusy || !state?.draft.rules.some(r => r.enabled);
  $("apps-refresh").disabled = busy || appsBusy || !state;
}
function appIcon(a) {
  const url = pictures.get(a.id);
  if (!url) {
    const node = el("span", Array.from(a.name)[0] || "?", "app-icon fallback");
    node.setAttribute("aria-hidden", "true");
    return node;
  }
  const img = el("img", "", "app-icon");
  img.src = url; img.alt = "";
  return img;
}
async function loadIcons() {
  if (iconsLoaded) return;
  iconsLoaded = true;
  try {
    const icons = await rpc({op:"icons"}, "/api/desktop");
    for (const [id, bytes] of Object.entries(icons)) {
      const blob = new Blob([new Uint8Array(bytes)], {type:"image/png"});
      pictures.set(id, URL.createObjectURL(blob));
    }
    renderApps(); renderGroups(); renderStartup();
  } catch { iconsLoaded = false; }
}
async function setStartup(app, enabled) {
  if (loginBusy) return;
  loginBusy = true;
  const note = $("login-feedback");
  note.textContent = t("Сохраняем…", "Saving…");
  renderStartup();
  try {
    startup = await rpc(app ? {op:"set_startup", id:app.id, enabled} : {op:"set_tray_startup", enabled}, "/api/desktop");
    note.textContent = app ? app.name + (enabled ? t(": запуск при входе.", ": start at sign-in.") : t(": только вручную.", ": manual start only.")) :
      (enabled ? t("Автозапуск SplitTun включён.", "SplitTun will start at sign-in.") : t("Автозапуск приостановлен. Выбор сохранён.", "Automatic startup paused. Your selection was saved."));
    note.classList.remove("error");
  } catch (error) {
    note.textContent = error.message;
    note.classList.add("error");
  } finally { loginBusy = false; renderStartup(); }
}
function unavailableReason(reason) {
  // Only known diagnostics from desktop entries; never rewrite arbitrary text.
  switch (reason) {
    case "Требуется отдельный терминал": return t(reason, "Requires a separate terminal");
    case "Исполняемый файл недоступен": return t(reason, "Executable unavailable");
    case "Нет поддерживаемой команды запуска": return t(reason, "No supported launch command");
    default: return reason;
  }
}
function renderStartup() {
  if (!desktopEdition) return;
  const master = $("tray-login");
  const locked = loginBusy || !startup || state?.mode !== "live";
  master.checked = !!startup?.tray;
  master.disabled = locked;
  const chosen = new Set(startup?.apps ?? []);
  const entries = apps.filter(a => a.draft_interface || chosen.has(a.id));
  for (const id of chosen) if (!entries.some(a => a.id === id)) entries.push({id, name:id, unavailable:t("Ярлык не найден", "Shortcut not found")});
  $("login-note").textContent = !appsLoaded ? appsStatus() :
    state?.mode === "demo" ? t("В деморежиме автозапуск недоступен.", "Startup settings are unavailable in demo mode.") :
    !entries.length ? t("Сначала назначьте приложениям группу или интерфейс в списке ниже.", "First assign apps to a group or interface in the list below.") :
    (master.checked ? t(`Выбрано: ${chosen.size} из ${entries.length}. `, `Selected: ${chosen.size} of ${entries.length}. `) :
      t("Автозапуск SplitTun выключен. Выбор сохранён. ", "Automatic startup is off. Your selection was saved. ")) +
    t("Отметки сохраняются сразу. Остальные программы можно запускать вручную.", "Selections are saved immediately. Other apps can be started manually.");
  $("login-apps").replaceChildren(...entries.map(a => {
    const tile = el("label", "", "login-tile"), box = el("input"), text = el("span");
    box.type = "checkbox"; box.checked = chosen.has(a.id);
    box.disabled = locked || (!box.checked && !!a.unavailable);
    box.setAttribute("aria-label", t("Запускать при входе: ", "Start at sign-in: ") + a.name);
    box.addEventListener("change", () => setStartup(a, box.checked));
    const applied = a.active_interface && a.active_interface === a.draft_interface && equivalent(a.active_direct,a.draft_direct);
    const detail = unavailableReason(a.unavailable) || (!applied ? t("Нужно применить правило", "Apply the rule first") :
      box.checked ? (master.checked ? t("При входе", "At sign-in") : t("На паузе", "Paused")) : t("Вручную", "Manual"));
    text.append(el("span", a.name, "rule-name"), el("span", detail, "login-detail"));
    tile.append(appIcon(a), text, box);
    return tile;
  }));
}
function renderApps() {
  if (!state) return;
  $("local-target-open").disabled = busy || appsBusy;
  renderStartup();
  const menu = $("apps-target");
  const current = menu.value;
  const interfaces = state.interfaces.filter(i=>i.kind!=="veth").sort((a, b) => {
    const priority = i => /^zt|amnezia|^awg/i.test(i.name) ? (i.up ? 0 : 1) : (i.up ? 2 : 3);
    return priority(a) - priority(b) || a.name.localeCompare(b.name);
  });
  const section = (title, options) => {
    const node = el("optgroup");
    node.label = title;
    node.append(...options);
    return node;
  };
  const groups = state.draft.groups ?? [];
  const single = section(t("Отдельный интерфейс", "Individual interface"), interfaces.map(i => new Option(targetLabel(i.name) + (i.up ? "" : " · DOWN"), i.name)));
  menu.replaceChildren(new Option(t("Выберите цель", "Choose a target"), ""), ...(groups.length ? [section(t("Группы", "Groups"), groups.map(g => new Option(g.name, "group:" + g.name)))] : []), single);
  if ([...menu.options].some(o => o.value === current)) menu.value = current;
  const query = $("apps-search").value.trim().toLocaleLowerCase();
  const assigned = a => a.draft_interface || a.active_interface ? 0 : 1;
  const visible = apps.filter(a => (a.name + " " + a.id).toLocaleLowerCase().includes(query)).sort((a, b) => assigned(a) - assigned(b));
  $("apps-table").hidden = !visible.length;
  $("apps-empty").hidden = visible.length > 0;
  $("apps-empty").textContent = !appsLoaded ? appsStatus() :
    query ? t("В списке нет совпадений.", "No matching apps.") : t("Доступные приложения не найдены.", "No available apps found.");
  $("apps-rows").replaceChildren(...visible.map(a => {
    const row = el("tr"), check = el("td"), label = el("td"), launch = el("td");
    const box = el("input");
    box.type = "checkbox"; box.checked = selectedApps.has(a.id);
    box.disabled = busy || appsBusy || !!a.unavailable && !a.draft_interface;
    box.setAttribute("aria-label", t("Выбрать ", "Select ") + a.name);
    box.addEventListener("change", () => {
      if (!box.checked) selectedApps.delete(a.id);
      else {
        const first = !selectedApps.size;
        selectedApps.add(a.id);
        // Editing one assigned application starts from its current settings.
        if (first && a.draft_interface) {
          const target = a.draft_group ? "group:" + a.draft_group : a.draft_interface;
          direct = a.draft_group ? [] : structuredClone(a.draft_direct);
          if ($("apps-target").value !== target && [...$("apps-target").options].some(o => o.value === target)) {
            $("apps-target").value = target;
            loadGateways();
          }
        }
      }
      appButtons();
    });
    check.append(box);
    const title = el("span", "", "app-title");
    title.append(appIcon(a), el("span", a.name, "rule-name"));
    label.append(title, el("span", a.id, "detail"));
    if (a.unavailable) label.append(el("span", unavailableReason(a.unavailable), "detail"));
    if (a.running) label.append(el("span", t("Работает через SplitTun", "Running through SplitTun"), "detail inside"));
    if (a.outside && a.active_interface) label.append(el("span", t("Открыто без SplitTun: правило не действует. Нажмите «Запустить» и закройте приложение.", "Running outside SplitTun. The rule is not in effect. Click “Launch” and close the app."), "detail outside"));
    const canLaunch = !a.unavailable && a.active_interface && state.installed && state.mode === "live";
    const actions = el("div","","app-commands");
    actions.append(profileButton(a),commandButton(t("Запустить", "Launch"), canLaunch ? t("Запустить ", "Launch ") + a.name + t(" через ", " via ") + a.active_interface :
      unavailableReason(a.unavailable) || t("Сначала назначьте и примените правило для ", "Assign and apply a rule first for ") + a.name, () => launchApp(a), !canLaunch || busy || appsBusy));
    launch.append(actions);
    const route = (group, iface, extra) => {
      const cell = el("td", group || (iface ? targetLabel(iface) : "—"), "interface-name");
      const nets = extra.map(d => networkLabel(d).split(" · ")[0]).join(", ");
      const detail = group ? targetLabel(iface).split(" · ")[0] + (nets ? " + " + nets : "") : nets && "+ " + nets;
      if (detail) cell.append(el("span", detail, "detail"));
      return cell;
    };
    row.append(check, label, route(a.draft_group, a.draft_interface, a.draft_direct), route(a.active_group, a.active_interface, a.active_direct), launch);
    return row;
  }));
  appButtons();
}
function appsStatus() {
  return appsError ? t("Список приложений недоступен. Нажмите «Обновить список».", "App list unavailable. Click “Refresh list”.") : t("Загрузка списка приложений…", "Loading apps…");
}
// Keep the revision from the moment the user opened the editor.
(() => {
  const dialog = $("local-target"), scope = $("local-scope"), file = $("local-file");
  const picker = $("local-unit"), dev = $("local-dev"), save = $("local-save");
  const local = ["127.0.0.1","[::1]","localhost"].includes(location.hostname);
  $("local-target-actions").hidden = !local;
  let revision, seq = 0, units = [], sending = false;
  function describe() {
    $("local-group").textContent = units[picker.selectedIndex]?.group || "";
  }
  async function update() {
    const id = ++seq, isFile = scope.value === "file";
    file.disabled = $("local-file-row").hidden = !isFile;
    $("local-unit-row").hidden = isFile;
    $("local-error").textContent = "";
    units = []; picker.replaceChildren(); describe();
    picker.disabled = true;
    save.disabled = !isFile || !dev.options.length;
    $("local-tip").textContent = isFile ?
      t("Файл не запустится. После применения запустите его через splittun run-path.", "The file will not run. After applying, use splittun run-path.") :
      t("Правило охватывает всю cgroup службы. Служба не перезапускается.", "This targets the entire service cgroup without restarting the service.");
    if (!dev.options.length) $("local-error").textContent = t("Нет активного интерфейса.", "No active interface.");
    if (isFile) return;
    picker.replaceChildren(new Option(t("Загрузка…","Loading…"),""));
    try {
      const list = await rpc({op:"target_units",scope:scope.value}, "/api/desktop");
      if (id !== seq) return;
      units = list;
      picker.replaceChildren(...units.map(u => new Option(u.name,u.name)));
      if (!units.length) picker.add(new Option(t("Нет подходящих служб","No eligible services"),""));
      picker.disabled = !units.length;
      save.disabled = !units.length || !dev.options.length;
      describe();
    } catch (e) {
      if (id === seq) { picker.replaceChildren(); $("local-error").textContent = e.message; }
    }
  }
  $("local-target-open").onclick = () => {
    if (!state || !local || sending) return;
    revision = state.revision;
    scope.value = "file"; file.value = "";
    dev.replaceChildren(...state.interfaces.filter(i => i.up && i.name !== "lo").map(i => new Option(targetLabel(i.name),i.name)));
    if ([...dev.options].some(o => o.value === targetDev())) dev.value = targetDev();
    update(); dialog.showModal(); file.focus();
  };
  scope.onchange = $("local-reload").onclick = update;
  picker.onchange = describe;
  dialog.onclose = () => { ++seq; units = []; file.value = ""; };
  dialog.oncancel = e => { if (sending) e.preventDefault(); };
  $("local-close").onclick = () => dialog.close();
  $("local-target-form").onsubmit = async e => {
    e.preventDefault();
    if (busy || appsBusy || sending || save.disabled) return;
    const isFile = scope.value === "file", unit = units[picker.selectedIndex];
    if (!isFile && !unit) return;
    const input = isFile ? file.value : unit.name;
    sending = appsBusy = true;
    save.disabled = scope.disabled = $("local-reload").disabled = $("local-close").disabled = true;
    try {
      state = await rpc({op:"target_add",scope:scope.value,input,expected:unit?.group ?? null,interface:dev.value,revision}, "/api/desktop");
      dialog.close();
      const note = isFile ? t("Черновик сохранён. После применения: ","Draft saved. After applying: ") + "splittun run-path '" + input.replaceAll("'","'\\''") + "'" :
        t("Служба в черновике. Проверьте план перед применением.","Service added to draft. Check the plan before applying.");
      await reloadApps(note);
    } catch (err) { editorError("local-target","local-error",err); }
    finally {
      sending = appsBusy = false;
      save.disabled = scope.disabled = $("local-reload").disabled = $("local-close").disabled = false;
      render();
    }
  };
})();
async function reloadApps(message, {failed = false, refresh = false} = {}) {
  // A successful write is authoritative even if the independent desktop request fails.
  // Discard old rows before exposing the new revision, including group launch buttons.
  const revision = ++listRevision;
  restartHealth();
  apps = []; appsLoaded = false; appsError = "";
  if (!loginBusy) startup = null;
  render();
  try {
    const [items, prefs] = await Promise.all([
      rpc({op: "list"}, "/api/desktop"),
      !desktopEdition ? null : rpc({op: "startup"}, "/api/desktop").catch(error => {
        if (revision === listRevision) $("login-feedback").textContent = error.message;
        return null;
      })
    ]);
    if (revision !== listRevision) return;
    if (!loginBusy) startup = prefs;
    apps = items;
    appsLoaded = true;
    const ids = new Set(apps.map(a => a.id));
    for (const id of selectedApps) if (!ids.has(id)) selectedApps.delete(id);
    if (desktopEdition) loadIcons();
    notify(message, failed);
  } catch (error) {
    if (revision !== listRevision) return;
    selectedApps.clear();
    appsError = error.message || t("Ошибка запроса.", "Request failed.");
    notify([!refresh && message, appsStatus(), appsError].filter(Boolean).join(" "), true);
  } finally {
    if (revision === listRevision) render();
  }
}
async function changeAssignments(target) {
  const ids = [...selectedApps];
  if (!ids.length || (!target && target !== null)) return;
  const group = target && targetGroup();
  const assignment = group ? {interface: null, group: group.name} : {interface: target, direct: target ? chosenDirect() : []};
  appsBusy = true; renderApps();
  try {
    state = await rpc({op: "assign", revision: state.revision, ids, ...assignment}, "/api/desktop");
    selectedApps.clear();
    direct = [];
    await reloadApps(target ?
      t("Назначение сохранено в черновике. Примените его отдельной кнопкой.", "Assignment saved to the draft. Click “Apply draft” to enable it.") :
      t("Назначения убраны из черновика. Активные правила пока не изменены.", "Assignments removed from the draft. Active rules are unchanged."));
  } catch (error) { notify(error.message, true); }
  finally { appsBusy = false; render(); }
}
async function launchApp(app) {
  appsBusy = true; renderApps();
  try {
    const response = await rpc({op: "launch", id: app.id}, "/api/desktop", true);
    if (response.type === "waiting") notify(t(
      `Теперь полностью закройте ${app.name}: он сам откроется через SplitTun. Это работает, даже если SplitTun открыт в нём же. Ждём 10 минут.`,
      `Now quit ${app.name} completely. It will reopen through SplitTun even if it is displaying this page. SplitTun will wait for 10 minutes.`));
    else notify(t("Команда запуска передана: ", "Launch requested: ") + app.name + " → " + app.active_interface + ".");
  } catch (error) { notify(error.message, true); }
  finally { appsBusy = false; renderApps(); }
}
function describeGroup(g) {
  const backup = g.fallback?.backup;
  const loss = backup ? t("резерв: ","backup: ") + targetLabel(backup) :
    g.fallback==="system" ? t("при обрыве: системная сеть","on loss: system routes") : t("при обрыве: блокировка","on loss: block");
  return t("Через ", "Via ") + targetLabel(g.interface) + (g.direct?.length ? t(", напрямую: ", ", direct: ") + g.direct.map(networkLabel).join(", ") : "") + " · " + loss;
}
function exitLabel(exit, active = true) {
  if (!exit) return "";
  const kind = {primary:t("основной","primary"),backup:t("резерв","backup"),system:t("системная сеть","system routes"),blocked:t("заблокировано","blocked")};
  return (active ? t("Активный выход: ","Active exit: ") : "") + kind[exit.mode] + (exit.interface ? " · " + exit.interface : "");
}
function reasonLabel(reason) {
  const reasons = {
    primary_ready:t("есть основной маршрут","primary route available"),
    primary_restored:t("основной маршрут восстановлен","primary route restored"),
    failback_pending:t("ожидание устойчивого основного маршрута","waiting for stable primary route"),
    link_down:t("основной интерфейс выключен или отсутствует","primary link down or missing"),
    route_missing:t("нет подходящего основного маршрута","required primary route missing"),
    gateway_offlink:t("основной шлюз вне локальной сети","primary gateway off-link"),
    backup_unavailable:t("нет маршрута через основной и резервный выходы","no usable primary or backup route")
  };
  return Object.hasOwn(reasons,reason) ? reasons[reason] : t("причина неизвестна","reason unknown");
}
// Global timers have their own compare-and-set operation. Never send a draft,
// replay a timed-out write, or replace an open form during a health poll.
{
  const dialog = $("failback-dialog"), form = $("failback-form");
  const delay = $("failback-delay"), stable = $("primary-stable");
  const save = $("failback-save"), close = $("failback-cancel"), message = $("failback-message");
  let expected = null, sending = false, visit = 0;
  function feedback(text, error = false) {
    message.textContent = text;
    message.classList.toggle("error", error);
  }
  function valid(value) {
    return Number.isInteger(value) && value >= 0 && value <= 3600;
  }
  function read(field) {
    return /^[0-9]+$/.test(field.value) ? Number(field.value) : NaN;
  }
  function validate() {
    if (!expected || sending) return;
    const d = read(delay), s = read(stable);
    const ok = valid(d) && valid(s);
    delay.setAttribute("aria-invalid", String(!valid(d)));
    stable.setAttribute("aria-invalid", String(!valid(s)));
    save.disabled = !ok || (d === expected.failback_delay && s === expected.primary_stable);
    feedback(ok ? "" : t("Введите целые числа от 0 до 3600.", "Enter whole numbers from 0 to 3600."), !ok);
  }
  form.addEventListener("input", validate);
  close.addEventListener("click", () => dialog.close());
  dialog.addEventListener("cancel", event => { if (sending) event.preventDefault(); });
  $("failback-open").addEventListener("click", async () => {
    if (dialog.open || sending) return;
    const token = ++visit;
    expected = null;
    save.disabled = delay.disabled = stable.disabled = true;
    for (const field of [delay, stable]) {
      field.value = "";
      field.removeAttribute("aria-invalid");
    }
    feedback(t("Загрузка…", "Loading…"));
    dialog.showModal();
    try {
      const result = await rpc({op:"failback_settings"});
      if (!dialog.open || token !== visit) return;
      const timers = result?.timers;
      if (!valid(timers?.failback_delay) || !valid(timers?.primary_stable) || typeof result.locked !== "boolean")
        throw Error(t("Неверный ответ службы", "Unexpected service response"));
      delay.value = timers.failback_delay;
      stable.value = timers.primary_stable;
      if (result.locked) {
        feedback(t("Задано при запуске службы. Только чтение.", "Locked by daemon startup options. Read only."));
        return;
      }
      expected = timers;
      delay.disabled = stable.disabled = false;
      validate();
      delay.focus();
      delay.select();
    } catch (e) {
      if (dialog.open && token === visit) feedback(e.message, true);
    }
  });
  form.addEventListener("submit", async event => {
    event.preventDefault();
    if (!dialog.open || sending || !expected) return;
    validate();
    if (save.disabled) return;
    const timers = {failback_delay:read(delay), primary_stable:read(stable)};
    sending = save.disabled = delay.disabled = stable.disabled = close.disabled = true;
    feedback(t("Сохранение…", "Saving…"));
    try {
      const result = await rpc({op:"set_failback", expected, timers});
      if (result?.timers?.failback_delay !== timers.failback_delay ||
          result?.timers?.primary_stable !== timers.primary_stable)
        throw Error(t("Проверьте значения заново.", "Reopen settings to check the values."));
      if (dialog.open) {
        feedback(t("Таймеры сохранены.", "Timers saved."));
        restartHealth();
      }
    } catch (e) {
      if (dialog.open) feedback(e.message, true);
    } finally {
      expected = null;
      sending = close.disabled = false;
      if (dialog.open) close.focus();
    }
  });
}

// Health belongs to the applied policy, never the editable draft. Replace only
// these nodes on a tick: leave open history, focus and unsaved controls alone.
const healthNodes = new Map();
let healthReport = null, healthRequest = null, healthTimer;
function stopHealth() {
  clearTimeout(healthTimer);
  healthRequest?.abort();
  healthRequest = healthReport = null;
}
function restartHealth() {
  stopHealth();
  if (!key || !$("access").hidden || document.hidden || !state?.active?.groups?.length) return;
  updateHealth();
  pollHealth();
}
document.addEventListener("visibilitychange", restartHealth);
async function pollHealth() {
  const request = healthRequest = new AbortController();
  const deadline = setTimeout(() => request.abort(), 4000);
  request.signal.addEventListener("abort", () => clearTimeout(deadline), {once:true});
  try {
    const report = await rpc({op:"health"}, "/api", false, request.signal);
    if (request !== healthRequest) return;
    if (!["off","routes","lab"].includes(report?.mode) || !Array.isArray(report.groups)) throw Error();
    healthReport = {mode:report.mode, groups:new Map(report.groups.map(row => [row.group, row]))};
  } catch {
    if (request !== healthRequest) return;
    healthReport = {mode:"unavailable"};
  } finally {
    clearTimeout(deadline);
  }
  healthRequest = null;
  updateHealth();
  if (healthReport.mode !== "off") healthTimer = setTimeout(pollHealth, 5000);
}
function updateHealth() {
  for (const [name, node] of healthNodes) renderHealth(node, name);
}
function observationLabel(row, lab) {
  if (row.paused) return [t("Мониторинг приостановлен", "Monitoring paused")];
  if (!row.last_checked_utc) return [t("Ожидание проверки", "Awaiting first check")];
  if (!row.fresh) return [t("Данные устарели", "Stale data"), "warn"];
  switch (row.observation) {
    case "route_present": return [t("Локальный маршрут есть", "Local route present"), "route"];
    case "no_route": return [t("Нет маршрута", "No route"), "bad"];
    case "system": return [t("Системный выход не проверяется", "System exit not checked")];
    case "waiting": return [t("Ожидание приложения", "Waiting for app")];
    case "check_error": return [t("Ошибка проверки", "Check failed"), "warn"];
  }
  if (lab && row.state === "responding") return [t("Отклик подтверждён", "Responding"), "ok"];
  if (lab && row.state === "unconfirmed") return [t("Доступность не подтверждена", "Reachability unconfirmed"), "warn"];
  return [t("Состояние неизвестно", "Unknown status")];
}
function renderHealth(node, name) {
  const active = state.active?.groups?.find(g => g.name === name);
  const mode = healthReport?.mode;
  const row = active && healthReport?.groups?.get(name);
  const toggle = node.querySelector(".monitor-toggle");
  toggle.hidden = mode !== "routes" || !row;
  toggle.textContent = row?.paused ? t("Возобновить мониторинг", "Resume monitoring") :
    t("Приостановить мониторинг", "Pause monitoring");
  toggle.setAttribute("aria-label", toggle.textContent + ": " + name);
  node = node.firstElementChild;
  const snapshot = state.exits?.[name];
  const exit = row?.exit ?? (mode === "routes" || mode === "lab" ? null : snapshot);
  const wait = row ? row.failback : state.failback?.[name];
  const reason = state.exit_reasons?.[name];
  node.replaceChildren();
  if (exit?.mode) {
    const sameExit = exit.mode === snapshot?.mode && exit.interface === snapshot?.interface;
    const message = [exitLabel(exit), sameExit && !wait && reason && reason !== "failback_pending" && reasonLabel(reason)];
    if (mode !== "lab" && (!row || row.observation === "route_present"))
      message.push(t("Связь с узлом не проверялась.", "Remote reachability not tested."));
    node.append(el("p",message.filter(Boolean).join(" · "),exit.mode==="primary" ? "detail" : "detail outside"));
    if (exit.mode === "backup" && wait) {
      const delay = wait.delay_left, stable = wait.stable_left;
      const remaining = delay || stable
        ? t("Осталось: пауза " + delay + " с, стабильность " + stable + " с",
            "Remaining: hold " + delay + "s, stability " + stable + "s")
        : t("Ожидание повторной проверки маршрута", "Waiting for route recheck");
      node.append(el("p", reasonLabel("failback_pending") + " · " + remaining, "detail outside"));
    }
  }
  let label, tone;
  if (!active) label = t("Только в черновике", "Draft only");
  else if (!mode) label = t("Загрузка состояния…", "Loading status…");
  else if (mode === "off") label = t("Мониторинг выключен", "Monitoring off");
  else if (mode === "unavailable") {
    label = t("Данные мониторинга недоступны", "Monitoring unavailable");
    tone = "warn";
  } else if (!row) label = t("Нет активных назначений", "No active assignments");
  else [label, tone] = observationLabel(row, mode === "lab");
  const box = el("div", "", "group-health");
  box.append(el("strong", label, "health-label " + (tone || "neutral")));
  const checked = !row?.paused && row?.last_checked_utc;
  if (typeof checked === "string" && checked) {
    const stamp = el("time", checked.slice(0, 19).replace("T", " ") + " UTC");
    stamp.dateTime = checked;
    const line = el("p", t("Последняя проверка: ", "Last check: "), "detail");
    line.append(stamp);
    box.append(line);
  }
  node.append(box);
}
function healthCondition(value) {
  const labels = {
    route_present:t("локальный маршрут есть","local route present"),
    no_route:t("нет маршрута","no route"),
    waiting:t("ожидание приложения","waiting for app"),
    system:t("системный выход","system exit"),
    check_error:t("ошибка проверки","check failed"),
    responding:t("отклик подтверждён","responding"),
    unconfirmed:t("доступность не подтверждена","unconfirmed")
  };
  return Object.hasOwn(labels,value) ? labels[value] : t("неизвестно","unknown");
}
function healthControls(name) {
  const controls = el("div", "", "monitor-controls");
  const result = el("div", "", "detail");
  result.setAttribute("aria-live","polite");
  const toggle = commandButton("", "", async () => {
    const row = healthReport?.groups?.get(name);
    if (healthReport?.mode !== "routes" || !row) return;
    toggle.disabled = true;
    try {
      await rpc({op:"set_group_monitor", group:name, interface:row.interface, paused:!row.paused});
      restartHealth();
    } catch (error) {
      notify(error.message, true);
    } finally { toggle.disabled = false; }
  });
  toggle.className = "monitor-toggle";
  const history = commandButton(t("Журнал доступности","Health history"),
    t("Журнал доступности: ","Health history: ") + name, async () => {
      if (result.childElementCount) {
        result.replaceChildren();
        history.setAttribute("aria-expanded","false");
        return;
      }
      history.disabled = true;
      try {
        const entries = await rpc({op:"health_events",group:name,limit:20});
        result.append(el("p",t("Последние 20 изменений · UTC · с запуска службы",
          "Latest 20 changes · UTC · since daemon start")));
        if (!entries.length) result.append(el("p",t("Нет записей","No entries")));
        for (const e of entries) {
          result.append(el("p", "#" + e.sequence + " · " + e.timestamp + " · " +
            healthCondition(e.previous) + " → " + healthCondition(e.new)));
        }
      } catch {
        result.replaceChildren(el("p",t("Журнал доступности недоступен","Health history unavailable")));
      } finally {
        history.disabled = false;
        history.setAttribute("aria-expanded","true");
      }
    });
  history.setAttribute("aria-expanded","false");
  controls.append(toggle,history,result);
  return controls;
}
function groupDiagnostics(card, name) {
  const exit = state.exits?.[name], reason = state.exit_reasons?.[name];
  const info = el("div");
  info.append(el("div"),healthControls(name));
  healthNodes.set(name, info);
  renderHealth(info, name);
  card.append(info);
  for (const index of state.waiting ?? []) {
    const rule = state.active?.rules?.[index];
    if (rule?.group === name) card.append(el("p", rule.name + t(": ожидает запуска или обновления cgroup", ": waiting for launch or cgroup refresh"), "detail"));
  }
  if (!reason && exit?.mode) {
    card.append(el("p", t("Обновите службу для просмотра причин и журнала.", "Update the daemon for reasons and history."), "detail"));
    return;
  }
  const output = el("div", "", "detail");
  output.setAttribute("aria-live", "polite");
  const button = commandButton(t("История", "History"), t("История группы ", "History of group ") + name, async () => {
    if (output.childElementCount) {
      output.replaceChildren();
      return;
    }
    button.disabled = true;
    try {
      const page = await rpc({op:"events", group:name, limit:20});
      output.append(el("p",t("Последние 20 смен · UTC · журнал очищается при перезапуске службы.",
        "Latest 20 changes · UTC · history resets on daemon restart.")));
      if (!page.length) output.append(el("p", t("Нет записей", "No entries")));
      for (const e of page) {
        output.append(el("p", "#" + e.sequence + " · " + e.timestamp + " · " +
          exitLabel(e.previous,false) + " → " + exitLabel(e.new,false) + " · " + reasonLabel(e.reason)));
      }
    } catch (error) {
      output.append(el("p", t("Журнал недоступен: ", "History unavailable: ") + error.message));
    } finally { button.disabled = false; }
  });
  card.append(button, output);
}
function mainOptions(menu, value) {
  const names = state.interfaces.filter(i=>i.kind!=="veth").map(i=>i.name);
  if (value && !names.includes(value)) names.push(value);
  menu.replaceChildren(...names.map(n=>new Option(targetLabel(n) + (state.interfaces.find(i=>i.name===n)?.up ? "" : t(" · отключена", " · disconnected")),n)));
  menu.value = value || names.find(n=>state.interfaces.find(i=>i.name===n)?.up && /amnezia|^awg/i.test(n)) ||
    names.find(n=>state.interfaces.find(i=>i.name===n)?.default4) || names[0] || "";
}
let profileApp, profileRev, ownMain, ownNetworks;
function profileButton(a) {
  return commandButton(t("Сети", "Networks"), t("Сети приложения ", "Networks for ") + a.name, () => {
    profileApp = a; profileRev = state.revision;
    $("route-box").open=false;
    $("route-box").hidden=!a.active_interface;
    $("route-ip").value="";
    $("route-result").textContent="";
    ownMain = a.draft_interface || a.active_interface;
    ownNetworks = structuredClone(a.draft_interface ? a.draft_direct : a.active_direct);
    $("profile-title").replaceChildren(appIcon(a), el("span",a.name));
    $("profile-error").textContent = "";
    $("profile-group").replaceChildren(new Option(t("Свой профиль", "Custom profile"), ""), ...(state.draft.groups??[]).map(g => new Option(g.name,g.name)));
    $("profile-group").value = a.draft_group || "";
    renderProfile();
    $("profile-editor").showModal();
  }, !!a.unavailable || appsBusy || busy);
}
function renderProfile() {
  const group = (state.draft.groups??[]).find(g=>g.name===$("profile-group").value);
  const main = $("profile-main");
  mainOptions(main, group?.interface || ownMain);
  main.disabled = !!group;
  drawNetworks($("profile-networks"),main.value,group ? group.direct??[] : ownNetworks,!!group);
  const hint = group ? t(
    `Сети определяет группа «${group.name}». Для изменения только этого приложения выберите «Свой профиль».`,
    `Networks are set by group “${group.name}”. To change only this app, choose “Custom profile”.`) :
    profileApp.draft_group ? t("После сохранения приложение выйдет из группы. Другие приложения не изменятся.",
      "Saving will remove this app from its group. Other apps will not change.") :
      t("Остальной трафик пойдёт через основной выход.", "Other traffic will use the primary interface.");
  $("profile-note").textContent = hint + " " + targetNote(state.interfaces.find(i=>i.name===main.value));
}
$("profile-group").addEventListener("change", renderProfile);
$("profile-networks").addEventListener("change", () => { ownNetworks = selectedNetworks($("profile-networks")); });
$("profile-main").addEventListener("change", () => { ownMain=$("profile-main").value; renderProfile(); });
$("profile-cancel").addEventListener("click", ()=>$("profile-editor").close());
$("route-ip").addEventListener("keydown",e=>{if(e.key==="Enter"){e.preventDefault();$("route-check").click();}});
$("route-check").addEventListener("click",async()=>{
  const app=profileApp, dest=$("route-ip").value.trim(), out=$("route-result");
  if (!dest || !/^[a-fA-F0-9:.]+$/.test(dest)) {out.textContent=t("Укажите IP-адрес","Enter an IP address");return;}
  $("route-check").disabled=true;
  out.textContent=t("Проверка…","Checking…");
  try {
    const r=await rpc({op:"trace",id:app.id,address:dest},"/api/desktop");
    if (app!==profileApp) return;
    const decisions={blocked:t("заблокировано","blocked"),system:t("системная сеть","system routes"),application:t("правило приложения","app rule"),direct:t("напрямую","direct"),domain:t("домен","domain"),network:t("подсеть","subnet")};
    out.textContent=[r.destination,decisions[r.decision],r.interface,
      r.demo && t("деморежим","demo"),r.table && t("таблица ","table ")+r.table,
      r.kernel_interface && t("ядро: ","kernel: ")+r.kernel_interface,
      r.gateway && t("шлюз: ","gateway: ")+r.gateway,
      r.egress_guard==="mismatch" && t("выход не совпал, трафик блокируется","egress mismatch, traffic blocked"),
      r.kernel_interface && r.egress_guard!=="mismatch" && t("маршрут найден, связь с узлом не проверялась","route found, remote reachability not tested"),
      r.lookup==="unavailable" && t("ошибка поиска маршрута ядра","kernel route lookup failed")].filter(Boolean).join(" · ");
  } catch(error){if(app===profileApp)out.textContent=error.message;}
  finally{$("route-check").disabled=false;}
});
$("profile-form").addEventListener("submit", async e=>{
  e.preventDefault();
  const group=$("profile-group").value, name=profileApp.name, id=profileApp.id;
  const target = group ? {group,interface:null} : {interface:$("profile-main").value,direct:selectedNetworks($("profile-networks"))};
  $("profile-save").disabled=true;
  try {
    state=await rpc({op:"assign",revision:profileRev,ids:[id],...target},"/api/desktop");
    selectedApps.delete(id);
    $("profile-editor").close();
    await reloadApps(name + t(": профиль сохранён. Нажмите «Применить черновик».", ": profile saved. Click “Apply draft”."));
  } catch(error){ editorError("profile-editor", "profile-error", error); }
  finally { $("profile-save").disabled=false; }
});
function groupChanged(group) {
  const active = state.active?.groups?.find(g => g.name === group.name);
  if (!equivalent(active?.fallback ?? "block",group.fallback ?? "block")) return true;
  const backup = group.fallback?.backup;
  if (backup && state.active?.gateways?.[backup] !== state.draft.gateways?.[backup]) return true;
  if (!active || active.interface !== group.interface || !equivalent(active.direct ?? [], group.direct ?? []) ||
      state.active.gateways?.[group.interface] !== state.draft.gateways?.[group.interface]) return true;
  // Check the union: a removed member would otherwise still be launched.
  return apps.some(a => (a.active_group === group.name || a.draft_group === group.name) &&
    (a.draft_group !== a.active_group || a.draft_interface !== a.active_interface ||
     !equivalent(a.draft_direct, a.active_direct) || a.draft_interface !== group.interface ||
     !equivalent(a.draft_direct, group.direct ?? [])));
}
function renderGroups() {
  healthNodes.clear();
  const groups = state.draft.groups ?? [];
  const removed = (state.active?.groups ?? []).filter(a => !groups.some(g => g.name === a.name));
  $("groups-empty").hidden = groups.length + removed.length > 0;
  $("groups").replaceChildren(...groups.map(g => {
    const card = el("article", "", "group-card"), members = el("ul"), actions = el("div", "", "actions");
    const items = apps.filter(a => a.draft_group === g.name);
    members.append(...items.map(a => {
      const row = el("li", "", "app-title");
      row.append(appIcon(a), el("span", a.name + (a.running ? t(" · работает", " · running") : a.outside && a.active_interface ? t(" · открыто без SplitTun", " · running outside SplitTun") : "")));
      row.append(profileButton(a));
      return row;
    }));
    if (!items.length) members.append(el("li", appsLoaded ? t("Приложений нет", "No apps") : appsStatus(), "detail"));
    const changed = appsLoaded && groupChanged(g);
    if (changed) members.append(el("li", t("Состав или сети группы изменились. Примените черновик перед запуском.", "Group membership or networks have changed. Apply the draft before launching."), "detail outside"));
    const ready = !changed && state.installed && state.mode === "live" && items.some(a => !a.running && !a.unavailable);
    actions.append(commandButton(t("Запустить все", "Launch all"), t("Запустить все приложения группы ", "Launch all apps in group ") + g.name, () => launchGroup(g.name), busy || appsBusy || !ready),
      commandButton(t("Выбрать", "Select"), t("Выбрать группу ", "Select group ") + g.name + t(" для назначения", " for assignment"), () => {
        $("apps-target").value = "group:" + g.name;
        loadGateways();
        $("apps-title").scrollIntoView({behavior: "smooth"});
      }, busy || appsBusy),
      commandButton(t("Изменить", "Edit"), t("Изменить группу ", "Edit group ") + g.name, () => groupForm(g), busy || appsBusy));
    card.append(el("h3", g.name), el("span", t("Черновик: ", "Draft: ") + describeGroup(g), "detail"));
    groupDiagnostics(card, g.name);
    card.append(members, actions);
    return card;
  }));
  for (const g of removed) {
    const card = el("article", "", "group-card");
    card.append(el("h3", g.name), el("p", t("Удалена в черновике", "Removed in draft"), "detail"));
    groupDiagnostics(card, g.name);
    $("groups").append(card);
  }
}
async function launchGroup(name) {
  appsBusy = true; render();
  try {
    const done = await rpc({op: "launch_group", group: name}, "/api/desktop");
    const text = [];
    if (done.launched.length) text.push(t("Запущено: ", "Launched: ") + done.launched.join(", ") + ".");
    if (done.waiting.length) text.push(t("Закройте: ", "Close: ") + done.waiting.join(", ") + t(". Они сами откроются через SplitTun, ждём 10 минут.", ". They will reopen through SplitTun. SplitTun will wait for 10 minutes."));
    text.push(...done.failed);
    await reloadApps(text.join(" ") || t("Все приложения группы уже работают.", "All apps in this group are already running."), {failed: done.failed.length > 0});
  } catch (error) { notify(error.message, true); }
  finally { appsBusy = false; render(); }
}
let groupName = null, groupRevision = 0;
function groupForm(g = null) {
  groupName = g?.name ?? null; groupRevision = state.revision;
  $("group-title").textContent = g ? t("Изменить группу", "Edit group") : t("Новая группа", "New group");
  $("group-name").value = g?.name ?? "";
  mainOptions($("group-interface"),g?.interface);
  $("group-loss").value = g?.fallback?.backup ? "backup" : (g?.fallback ?? "block");
  mainOptions($("group-backup"),g?.fallback?.backup);
  drawNetworks($("group-networks"),"", (g?.direct??[]).filter(d=>!d.network));
  $("group-other").value = (g?.direct ?? []).filter(d=>d.network).map(d => d.network + "@" + d.interface).join(", ");
  $("group-other").closest("details").open = !!$("group-other").value;
  $("group-delete").hidden = !g;
  $("group-error").textContent = "";
  hideOwnNetworks();
  $("group-editor").showModal();
  $("group-name").focus();
}
function hideOwnNetworks() {
  const main=$("group-interface").value, mode=$("group-loss").value, backup=$("group-backup");
  for (const option of backup.options) option.disabled=option.value===main;
  if (backup.value===main) backup.value=[...backup.options].find(o=>!o.disabled)?.value ?? "";
  $("backup-box").hidden=mode!=="backup";
  backup.required=mode==="backup";
  backup.disabled=mode!=="backup";
  $("loss-note").textContent=mode==="block" ? t("Без резерва. Прямые сети сохраняются.","No backup. Direct networks remain.") :
    t("Нужен маршрут по умолчанию IPv4 или IPv6. Проверка маршрутов, не доступности интернета. Возврат автоматический.",
      "Requires an IPv4 or IPv6 default route. Checks routes, not Internet reachability. Automatic failback.") +
      (mode==="system" ? t(" Внимание: трафик может выйти без VPN."," Warning: traffic may leave without a VPN.") : "");
  $("loss-note").classList.toggle("error",mode==="system");
  for (const box of $("group-networks").querySelectorAll("input")) box.closest("label").hidden = JSON.parse(box.value).interface === $("group-interface").value;
}
async function saveGroup(remove) {
  const config = structuredClone(state.draft), name = $("group-name").value.trim(), dev = $("group-interface").value;
  config.groups ??= [];
  $("group-error").textContent = "";
  $("group-save").disabled = $("group-delete").disabled = true;
  try {
    if (remove) {
      config.groups = config.groups.filter(g => g.name !== groupName);
      for (const r of config.rules) if (r.group === groupName) delete r.group;
    } else {
      if (name !== groupName && config.groups.some(g => g.name === name)) throw Error(t("Группа с таким именем уже есть.", "A group with this name already exists."));
      const nets = [...$("group-networks").querySelectorAll("input:checked")].map(box => JSON.parse(box.value));
      for (const part of $("group-other").value.split(",").map(x => x.trim()).filter(Boolean)) {
        const [network, iface, extra] = part.split("@");
        if (!iface || extra !== undefined || !/^[0-9a-f:.]+\/\d{1,3}$/i.test(network)) throw Error(t("Неверная сеть: ", "Invalid network: ") + part + t(". Нужен вид 192.168.50.0/24@eth0.", ". Use the format 192.168.50.0/24@eth0."));
        nets.push({network, interface: iface});
      }
      const item = {name, interface: dev, direct: nets.filter(d => d.interface !== dev)};
      if ($("group-loss").value==="system") item.fallback="system";
      if ($("group-loss").value==="backup") {
        const backup=$("group-backup").value;
        if (!backup || backup===dev) throw Error(t("Выберите другой резервный выход.","Choose a different backup interface."));
        item.fallback={backup};
      }
      const at = config.groups.findIndex(g => g.name === groupName);
      if (at < 0) config.groups.push(item); else config.groups[at] = item;
      for (const r of config.rules) if (r.group === groupName && groupName !== null) r.group = name;
    }
    state = await rpc({op: "save", revision: groupRevision, config});
    $("group-editor").close();
    await reloadApps(remove ? t("Группа удалена. Её приложения сохранили интерфейс и сети.", "Group deleted. Its apps kept their interface and networks.") :
      t("Группа сохранена в черновике.", "Group saved to the draft.") + (state.draft.rules.some(r => r.group === name) ?
        t(" Примените его, чтобы изменения заработали.", " Apply the draft for the changes to take effect.") :
        t(" Теперь отметьте приложения и назначьте им эту группу.", " Now select apps and assign them to this group.")));
    if (!remove) { $("apps-target").value = "group:" + name; loadGateways(); }
  } catch (error) { editorError("group-editor", "group-error", error); }
  finally { $("group-save").disabled = $("group-delete").disabled = false; }
}
function render() {
  if (!state) return;
  const kinds = {network: t("Сеть", "Network"), domain: t("Домен", "Domain"), app: t("Приложение", "App")};
  const rules = state.draft.rules;
  $("status").textContent = state.mode === "demo" ? t("Деморежим", "Demo mode") :
    state.active ? (state.installed ? t("Политика включена", "Policy enabled") : t("Политика не восстановлена", "Policy not restored")) : t("Политика выключена", "Policy disabled");
  $("revision").textContent = "#" + state.revision;
  $("draft-status").textContent = (state.mode === "demo" ? t("Сеть в деморежиме не меняется. ", "Demo mode does not change your network. ") : "") +
    (equivalent(state.draft, state.active) ? t("Черновик совпадает с действующими правилами.", "The draft matches the active rules.") : t("Черновик не применён.", "The draft has not been applied."));
  $("rows").replaceChildren(...rules.map((r, i) => {
    const row = el("tr"), name = el("td"), actions = el("td");
    name.append(el("span", (i + 1) + ". " + r.name, "rule-name"),
      el("span", kinds[r.kind] + " · " + r.value + (r.group ? t(" · группа «", " · group “") + r.group + t("»", "”") : "") + plus(r.direct) + (r.enabled ? "" : t(" · выключено", " · disabled")), "detail"));
    const controls = el("div", "", "row-actions");
    const move = delta => {
      const next = structuredClone(state.draft);
      [next.rules[i], next.rules[i + delta]] = [next.rules[i + delta], next.rules[i]];
      act({op: "save", revision: state.revision, config: next}, t("Порядок черновика сохранён.", "Draft order saved."));
    };
    controls.append(commandButton("↑", t("Выше", "Move up"), () => move(-1), i === 0 || busy),
      commandButton("↓", t("Ниже", "Move down"), () => move(1), i === rules.length - 1 || busy),
      commandButton(t("Правка", "Edit"), t("Редактировать ", "Edit ") + r.name, () => form(i), busy),
      commandButton("×", t("Удалить ", "Delete ") + r.name, () => {
        const next = structuredClone(state.draft);
        next.rules.splice(i, 1);
        ask(t("Удалить правило?", "Delete rule?"), t("Будет изменён только черновик.", "Only the draft will change."), {op: "save", revision: state.revision, config: next}, t("Правило удалено из черновика.", "Rule removed from the draft."));
      }, busy));
    actions.append(controls); row.append(name, el("td", r.interface, "interface-name"), actions);
    return row;
  }));
  $("empty").hidden = rules.length > 0;
  $("table").hidden = rules.length === 0;
  $("if-count").textContent = state.interfaces.length;
  $("interface-list").replaceChildren(...state.interfaces.map(i => {
    const row = el("li", "", "interface"), info = el("div");
    const detail = [i.kind, i.default4 && "IPv4", i.default6 && "IPv6"].filter(Boolean).join(" · ");
    info.append(el("strong", targetLabel(i.name), "interface-name"), el("span", detail, "detail"));
    const addr = [...i.ipv4, ...i.ipv6].join(", ");
    if (addr) info.append(el("span", addr, "detail"));
    if (draftGateway(i.name)) info.append(el("span", t("шлюз в черновике: ", "draft gateway: ") + draftGateway(i.name), "detail"));
    row.append(info, el("span", i.up ? "UP" : "DOWN", "pill " + (i.up ? "" : "subtle")));
    return row;
  }));
  $("warnings").hidden = !state.warnings.length;
  list($("warning-list"), state.warnings);
  for (const button of document.querySelectorAll("[data-control]")) button.disabled = busy;
  $("apply").disabled = busy || !rules.some(r => r.enabled);
  renderApps();
  renderGroups();
}
async function act(request, message = "") {
  busy = true;
  render();
  try {
    state = await rpc(request);
    $("access").hidden = true;
    document.querySelector("main").hidden = false;
    $("logout").hidden = $("status").hidden = false;
    await reloadApps(message, {refresh: request.op === "status"});
  }
  catch (error) {
    if (!state || !$("access").hidden) showAccess(error.message);
    else notify(error.message, true);
  }
  finally { busy = false; render(); }
}
function kindHelp() {
  const type = $("kind").value;
  $("value").placeholder = {network: "192.0.2.0/24", domain: "example.org", app: "/user.slice/…/splittun-firefox.slice"}[type];
  $("value-help").textContent = {
    network: t("Укажите CIDR. Для одного адреса используйте /32 или /128.", "Enter a CIDR block. For one address, use /32 or /128."),
    domain: t("Точное DNS-имя, без протокола, пути или маски.", "Enter the exact DNS name without a protocol, path or wildcard."),
    app: t("Укажите путь, который выведет splittun prepare firefox.", "Enter the path printed by splittun prepare firefox.")
  }[type];
}
function form(index = null) {
  editing = index;
  editRevision = state.revision;
  const item = index === null ? {} : state.draft.rules[index];
  $("editor-title").textContent = index === null ? t("Новое правило", "New rule") : t("Редактировать правило", "Edit rule");
  $("name").value = item.name ?? "";
  $("kind").value = item.kind ?? "network";
  $("value").value = item.value ?? "";
  $("enabled").checked = item.enabled ?? true;
  $("target").replaceChildren();
  for (const i of state.interfaces) $("target").add(new Option(i.name + " · " + (i.up ? "UP" : "DOWN"), i.name));
  if (item.interface && !state.interfaces.some(i => i.name === item.interface)) {
    $("target").add(new Option(item.interface + t(" · отсутствует", " · missing"), item.interface));
  }
  $("target").value = item.interface ?? state.interfaces.find(i => i.up)?.name ?? state.interfaces[0]?.name ?? "";
  $("editor-error").textContent = "";
  kindHelp();
  $("editor").showModal();
  $("name").focus();
}
$("rule-form").addEventListener("submit", async e => {
  e.preventDefault();
  const item = {name: $("name").value, kind: $("kind").value, value: $("value").value,
    interface: $("target").value, enabled: $("enabled").checked};
  const config = structuredClone(state.draft);
  const kept = editing === null ? [] : config.rules[editing].direct ?? [];
  if (item.kind === "app" && kept.length) item.direct = kept;
  const old = editing === null ? null : config.rules[editing];
  // Choosing another interface takes the application out of its group.
  if (item.kind === "app" && old?.group && old.interface === item.interface) item.group = old.group;
  if (editing === null) config.rules.push(item); else config.rules[editing] = item;
  $("save").disabled = true;
  $("editor-error").textContent = "";
  try {
    state = await rpc({op: "save", revision: editRevision, config});
    $("editor").close();
    await reloadApps(t("Черновик сохранён. Маршруты не изменены.", "Draft saved. Routes are unchanged."));
  } catch (error) { editorError("editor", "editor-error", error); }
  finally { $("save").disabled = false; }
});
function ask(title, text, request, message) {
  $("confirm-title").textContent = title;
  $("confirm-text").textContent = text;
  pending = [request, message];
  $("confirm").showModal();
}
$("new").addEventListener("click", () => form());
$("cancel-edit").addEventListener("click", () => $("editor").close());
$("close-plan").addEventListener("click", () => $("plan").close());
$("cancel-confirm").addEventListener("click", () => $("confirm").close());
$("accept").addEventListener("click", () => { $("confirm").close(); if (pending) act(...pending); });
$("kind").addEventListener("change", kindHelp);
$("tray-login").addEventListener("change", e => setStartup(null, e.target.checked));
$("group-new").addEventListener("click", () => groupForm());
$("group-cancel").addEventListener("click", () => $("group-editor").close());
$("group-interface").addEventListener("change", hideOwnNetworks);
$("group-loss").addEventListener("change", hideOwnNetworks);
let namesRevision;
$("names-open").addEventListener("click",()=>{
  namesRevision=state.revision;
  const labels=state.draft.connections??{};
  const names=new Set([...Object.keys(labels),...state.interfaces.filter(i=>i.kind!=="veth").map(i=>i.name)]);
  $("connection-names").replaceChildren(...[...names].sort().map(dev=>{
    const row=el("label",dev),input=el("input");
    input.value=Object.hasOwn(labels,dev)?labels[dev]:""; input.maxLength=40; input.dataset.dev=dev;
    input.placeholder=t("Название подключения","Connection name");
    row.append(input);return row;
  }));
  $("names-error").textContent="";$("names-dialog").showModal();
});
$("names-cancel").addEventListener("click",()=>$("names-dialog").close());
$("names-form").addEventListener("submit",async e=>{
  e.preventDefault();
  const config=structuredClone(state.draft);
  config.connections=Object.fromEntries([...$("connection-names").querySelectorAll("input")].filter(i=>i.value.trim()).map(i=>[i.dataset.dev,i.value.trim()]));
  $("names-save").disabled=true;
  try {
    state=await rpc({op:"save",config,revision:namesRevision});
    $("names-dialog").close();
    await reloadApps(t("Имена сохранены в черновике.","Connection names saved in draft."));
  } catch(error){editorError("names-dialog","names-error",error);}
  finally{$("names-save").disabled=false;}
});
$("group-form").addEventListener("submit", e => { e.preventDefault(); saveGroup(false); });
$("group-delete").addEventListener("click", () => saveGroup(true));
$("apps-search").addEventListener("input", renderApps);
$("apps-target").addEventListener("change", loadGateways);
$("gateway").addEventListener("change", () => {
  gatewayTouched = true; renderGateway();
  if ($("gateway").value === "manual") $("gateway-manual").focus();
});
$("gateway-manual").addEventListener("input", renderGateway);
$("gateway-manual").addEventListener("keydown", e => { if (e.key === "Enter" && !$("gateway-save").disabled) saveGateway(); });
$("gateway-save").addEventListener("click", saveGateway);
$("direct-network").addEventListener("input", renderDirect);
$("direct-network").addEventListener("keydown", e => { if (e.key === "Enter" && !$("direct-add").disabled) addDirect(); });
$("direct-add").addEventListener("click", addDirect);
$("direct-global").addEventListener("click", openForComputer);
$("apps-assign").addEventListener("click", () => changeAssignments($("apps-target").value));
$("apps-remove").addEventListener("click", () => changeAssignments(null));
$("apps-apply").addEventListener("click", () => $("apply").click());
$("apps-refresh").addEventListener("click", async () => { await act({op:"status"}, t("Список приложений обновлён.", "App list refreshed.")); loadGateways(); });
$("apply").addEventListener("click", () => ask(
  t("Применить черновик?", "Apply draft?"),
  t("Правила изменят маршрутизацию исходящего трафика. Проверьте план и перезапустите ранее открытые соединения.",
    "These rules will change how outgoing traffic is routed. Review the plan and restart existing connections.") +
    ((state.draft.groups??[]).some(g=>g.fallback==="system") ? t(" Внимание: при потере основного маршрута одной или нескольким группам разрешён выход через системную сеть без VPN."," Warning: one or more groups may use system routes outside the VPN on route loss.") : ""),
  {op:"apply", revision:state.revision},
  t("Черновик применён. Нажмите «Запустить» у нужных приложений: на уже открытые окна правила не действуют.",
    "Draft applied. Click “Launch” next to the apps you want to use. Rules do not apply to windows that are already open.")));
$("disable").addEventListener("click", () => ask(
  t("Отключить SplitTun?", "Disable SplitTun?"),
  t("Трафик снова будет идти по системным правилам. Черновик сохранится.", "Traffic will follow system routes again. Your draft will be kept."),
  {op:"disable"}, t("Маршрутизация SplitTun отключена.", "SplitTun routing disabled.")));
$("refresh").addEventListener("click", () => act({op:"status"}, t("Состояние обновлено.", "Status refreshed.")));
$("preview").addEventListener("click", async () => {
  busy = true; render();
  try {
    const plan = await rpc({op:"preview"});
    $("plan-text").textContent = plan.text;
    list($("plan-warnings"), plan.warnings);
    $("plan").showModal();
  } catch (error) { notify(error.message, true); }
  finally { busy = false; render(); }
});
// The tray opens the page with a single-use code, which is exchanged for the key here.
async function start() {
  if (!key && !once) return showAccess();
  if (openAbout) $("about").showModal();
  if (once) {
    try {
      const response = await fetch("/api/login", {method: "POST", headers: {"Content-Type": "application/json", "Accept-Language": language}, body: JSON.stringify(once)});
      const answer = await response.json();
      if (!response.ok) throw Error(answer.data);
      key = answer.data;
      sessionStorage.setItem("splittun-key", key);
    } catch (error) { if (!key) return notify(error.message, true); }
  }
  await act({op: "status"});
}
start();
