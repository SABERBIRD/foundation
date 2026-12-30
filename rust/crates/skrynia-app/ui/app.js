// The Скриня window. All data comes from the Rust core through commands; nothing here writes by itself.
const { invoke: coreInvoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);

// ---------------------------------------------------------------- what the core already answered

// The window keeps what the core answered to a read (a page, the people, a folder, a search) together
// with the archive's generation at that moment. The same read at the same generation is answered from
// here at once, so a tab opens with no wait; any change in the archive (the user's or the background
// work's) moves the generation on, and the next read asks the core again. Changes always go to the core.
const READS = new Set(["page", "people_groups", "story_batches", "story_batch_files", "story_proposals", "folder_list", "filter_run",
  "slices_list", "labels_all", "label_twins", "label_info", "overview"]);
const kept = new Map(); // read key -> {gen, value}
const asking = new Map(); // read key -> the promise of the read under way
let knownGen = null; // the archive's generation as last heard
let userChanges = 0; // how many changes the user made through the window (the background work's are not counted)
// commands that only look or only tell the core where things are: no change of the user's
const QUIET = new Set(["generation", "settings", "power_state", "device_status", "features", "file", "describe_options",
  "slices_warnings", "label_suggest", "open_outside", "dictate_language", "slice_open", "new_files_folder", "search", "search_page"]);
let genAsked = null;

// Ask the core for its generation (it costs nothing). Answers true when it moved on since last time.
function refreshGen({ fresh = false } = {}) {
  // after a change, a question already under way may have left before the change: ask once more after it
  if (genAsked && fresh) return genAsked.then(() => refreshGen());
  if (genAsked) return genAsked;
  genAsked = coreInvoke("generation").then((g) => {
    const moved = g !== knownGen;
    knownGen = g;
    if (moved) window.dispatchEvent(new CustomEvent("archive-changed"));
    return moved;
  }, () => false).finally(() => { genAsked = null; });
  return genAsked;
}

// ---------------------------------------------------------------- several spaces (spaces.js draws them)
// Every call goes to a space: the one he is in, or in «Усі сховища» («*») the space an id came from. Ids
// shown in «Усі сховища» carry their space («§3§<id>», tagged by the core or here), so a file opened there
// opens in its own space. Calls that have an answer over all spaces go there as «*».
const SPACE_FREE = new Set(["settings", "generation", "open_spaces", "spaces", "space_go", "space_remove", "space_emoji",
  "space_hide", "all_view_set", "open_archive", "upgrade_archive", "old_folders", "dictate_language"]);
const OVER_ALL = new Set(["filter_run", "labels_all", "label_suggest", "overview", "slices_list"]);
let spaces = { now: "", last: "", all_view: true, list: [] };
const TAG = /^§(\d+)§([\s\S]*)$/;
const ID_LIKE = /^(?:[0-9a-f]{64}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/i;
const inAll = () => spaces.now === "*";
const spaceByNum = (n) => spaces.list.find((x) => x.num === Number(n));
const spaceByKey = (k) => spaces.list.find((x) => x.key === k);
// the tags taken off an argument (a file's tag wins over a label's)
function untagArgs(v, found) {
  if (typeof v === "string") {
    const m = TAG.exec(v);
    if (!m) return v;
    found.push({ num: Number(m[1]), file: /^[0-9a-f]{64}$/i.test(m[2]) });
    return m[2];
  }
  if (Array.isArray(v)) return v.map((x) => untagArgs(x, found));
  if (v && typeof v === "object") {
    const o = {};
    for (const [k, x] of Object.entries(v)) o[untagArgs(k, found)] = untagArgs(x, found);
    return o;
  }
  return v;
}
// an answer read from one space while he is in «Усі сховища»: its ids carry that space
function tagAnswer(v, num) {
  if (typeof v === "string") return ID_LIKE.test(v) ? `§${num}§${v}` : v;
  if (Array.isArray(v)) return v.map((x) => tagAnswer(x, num));
  if (v && typeof v === "object") {
    const o = {};
    for (const [k, x] of Object.entries(v)) o[ID_LIKE.test(k) ? `§${num}§${k}` : k] = tagAnswer(x, num);
    return o;
  }
  return v;
}
function routeCall(cmd, args) {
  if (SPACE_FREE.has(cmd) || (args && "space" in args)) return { args, num: null };
  const found = [];
  const clean = untagArgs(args || {}, found);
  const tag = found.find((f) => f.file) || found[0];
  if (tag && spaceByNum(tag.num)) return { args: { ...clean, space: spaceByNum(tag.num).key }, num: inAll() ? tag.num : null };
  if (!inAll()) return { args: { ...clean, space: spaces.now || null }, num: null };
  if (OVER_ALL.has(cmd)) return { args: { ...clean, space: "*" }, num: null };
  const last = spaceByKey(spaces.last) || spaces.list.find((x) => x.open);
  return { args: { ...clean, space: last ? last.key : null }, num: last ? last.num : null };
}

// files selected in «Усі сховища» from several spaces: the change is made in each space with its own files
function splitBySpace(args) {
  const found = [];
  untagArgs(args || {}, found);
  const nums = [...new Set(found.filter((f) => f.file).map((f) => f.num))];
  if (nums.length < 2) return null;
  const keep = (v, n) => {
    if (Array.isArray(v)) return v.filter((x) => { const m = typeof x === "string" && TAG.exec(x); return !m || Number(m[1]) === n; }).map((x) => keep(x, n));
    if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, keep(x, n)]));
    return v;
  };
  return nums.map((n) => keep(args, n));
}

// a call that skips what the window keeps (a file read ahead), still sent to its own space
async function coreRouted(cmd, args) {
  const routed = routeCall(cmd, args);
  const v = await coreInvoke(cmd, routed.args);
  return routed.num == null ? v : tagAnswer(v, routed.num);
}

async function invoke(cmd, args = {}) {
  const parts = SPACE_FREE.has(cmd) || READS.has(cmd) ? null : splitBySpace(args);
  if (parts) {
    let last;
    for (const a of parts) last = await invoke(cmd, a);
    return last;
  }
  const routed = routeCall(cmd, args);
  if (routed.num == null) return invokeIn(cmd, routed.args);
  return tagAnswer(await invokeIn(cmd, routed.args), routed.num);
}

async function invokeIn(cmd, args = {}) {
  if (!READS.has(cmd)) {
    if (cmd === "open_archive") { kept.clear(); asking.clear(); knownGen = null; }
    if (!QUIET.has(cmd)) userChanges++;
    // slices are files beside the archive, not in it: a change to one never moves the generation on
    if (cmd.startsWith("slice_")) for (const k of [...kept.keys()]) if (k.startsWith("slices_list ")) kept.delete(k);
    try {
      return await coreInvoke(cmd, args);
    } finally {
      // whatever this changed is seen by the next read
      if (cmd !== "generation") await refreshGen({ fresh: !QUIET.has(cmd) });
    }
  }
  const key = `${cmd} ${JSON.stringify(args)}`;
  const hit = kept.get(key);
  if (hit && knownGen != null && hit.gen === knownGen) return structuredClone(hit.value);
  if (asking.has(key)) return structuredClone(await asking.get(key));
  const gen = knownGen;
  const p = coreInvoke(cmd, args).then((value) => {
    if (gen != null && gen === knownGen) {
      kept.set(key, { gen, value });
      if (kept.size > 400) kept.delete(kept.keys().next().value);
    }
    return value;
  }).finally(() => asking.delete(key));
  asking.set(key, p);
  return structuredClone(await p);
}

// Build elements from data with textContent only (file names and texts are never read as HTML).
function el(tag, props = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k === "class") e.className = v;
    else if (k === "text") e.textContent = v;
    else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else if (v !== undefined && v !== null) e.setAttribute(k, v);
  }
  for (const c of children.flat(Infinity)) if (c != null) e.append(c);
  return e;
}

// A Lucide icon from icons/ (it takes the colour of the text around it).
function icon(name) {
  return el("i", { class: `ic i-${name}`, "aria-hidden": "true" });
}

// Replace an element's children, skipping the empty ones and flattening lists.
function fill(target, ...kids) {
  target.replaceChildren(...kids.flat(Infinity).filter((x) => x != null && x !== false));
}

function facts(target, pairs) {
  target.replaceChildren(...pairs.flatMap(([k, v]) => [el("span", { text: k }), el("span", { text: String(v) })]));
}

const KINDS = { image: "Фото", video: "Відео", audio: "Звук", document: "Документи", archive: "Архіви", other: "Інше" };
const KIND_ICON = { image: "image", video: "film", audio: "audio-lines", document: "file-text" };

function clock(s) {
  s = Math.floor(s || 0);
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), x = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${x}` : `${m}:${x}`;
}

// What the user reads when something fails. A message from the core that names a file path, a command,
// a library or a model file is for the log, not for the person: they get the plain sentence instead.
function plain(e, fallback = "Не вдалося. Спробуй ще раз.") {
  const s = String(e && e.message ? e.message : e || "");
  console.error(s);
  if (!s || /[\\/]|\.(onnx|dll|so|dylib|sqlite|exe|json)\b|ffmpeg|onnxruntime|skrynia-rs|setup|--|cargo|\bpip\b/i.test(s)) return fallback;
  return s.charAt(0).toUpperCase() + s.slice(1);
}

// The last part of a folder's path: the name the user gave the folder. The path itself is never shown.
const folderName = (p) => String(p || "").replace(/[\\/]+$/, "").split(/[\\/]/).pop() || "Архів";
// Where a file lies inside the archive, said as folders («2025 › 03»), never as a path.
const placeText = (rel) => {
  const parts = String(rel || "").split(/[\\/]/).filter(Boolean);
  parts.pop();
  return parts.length ? `у папці ${parts.join(" › ")}` : "у головній папці";
};

const MONTHS = ["січня", "лютого", "березня", "квітня", "травня", "червня", "липня", "серпня", "вересня", "жовтня", "листопада", "грудня"];
// «13 грудня 2026, 02:18» (the time only when there is one); the year is left out for this year in short form
function humanDate(v, { time = true, short = false } = {}) {
  if (v == null || v === "") return "";
  const d = typeof v === "number" ? new Date(v * 1000) : new Date(String(v).length <= 10 ? `${v}T00:00:00` : v);
  if (isNaN(d)) return String(v);
  const year = short && d.getFullYear() === new Date().getFullYear() ? "" : ` ${d.getFullYear()}`;
  const hasTime = time && (typeof v === "number" || String(v).length > 10);
  const hm = hasTime ? `, ${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}` : "";
  return `${d.getDate()} ${MONTHS[d.getMonth()]}${year}${hm}`;
}
// «1–8 березня 2025», «28 лютого – 3 березня 2025», «20 грудня 2023 – 3 січня 2024»: each part said once;
// the year is left out for this year, as in humanDate's short form
function dayRange(a, b) {
  if (!a) return "";
  if (!b || a.slice(0, 10) === b.slice(0, 10)) return humanDate(a, { time: false, short: true });
  const day = (v) => { const d = new Date(String(v).length <= 10 ? `${v}T00:00:00` : v); return isNaN(d) ? null : d; };
  const x = day(a), y = day(b);
  if (!x || !y) return `${humanDate(a, { time: false, short: true })} – ${humanDate(b, { time: false, short: true })}`;
  const year = (d) => (d.getFullYear() === new Date().getFullYear() ? "" : ` ${d.getFullYear()}`);
  if (x.getFullYear() !== y.getFullYear()) return `${x.getDate()} ${MONTHS[x.getMonth()]} ${x.getFullYear()} – ${y.getDate()} ${MONTHS[y.getMonth()]} ${y.getFullYear()}`;
  if (x.getMonth() !== y.getMonth()) return `${x.getDate()} ${MONTHS[x.getMonth()]} – ${y.getDate()} ${MONTHS[y.getMonth()]}${year(y)}`;
  return `${x.getDate()}–${y.getDate()} ${MONTHS[y.getMonth()]}${year(y)}`;
}
function bytesText(n) {
  if (n == null) return "";
  if (n < 1024) return `${n} Б`;
  if (n < 1048576) return `${Math.round(n / 1024)} КБ`;
  if (n < 1073741824) return `${(n / 1048576).toLocaleString("uk-UA", { maximumFractionDigits: 1 })} МБ`;
  return `${(n / 1073741824).toLocaleString("uk-UA", { maximumFractionDigits: 1 })} ГБ`;
}

// ---------------------------------------------------------------- pages

function currentTab() {
  return document.querySelector(".tab.on")?.id || "search";
}

// Show a page (also «view», which has no button of its own).
function showTab(name) {
  // nav.js: the step goes into the history (with where the page was scrolled) before the page changes
  if (name !== "view" && typeof navTab === "function") navTab(name);
  // leaving a note writes it (and a note left empty goes at once)
  if (name !== "dictate" && $("dictate").classList.contains("on") && typeof leaveNote === "function") leaveNote();
  // «view» (a label, a folder, a finding) keeps the rail's mark on the page it was opened from
  if (name !== "view") markRail(name);
  document.querySelectorAll(".tab").forEach((t) => t.classList.toggle("on", t.id === name));
  if (name !== "view") document.querySelectorAll(".tree-item.on").forEach((x) => x.classList.remove("on"));
  closeQuickLook();
}

function markRail(name) {
  document.body.dataset.rail = name;
  panel2(name);
  if (typeof drawSpaceNote === "function") drawSpaceNote(name);
  document.querySelectorAll("nav.pages button").forEach((x) => {
    x.classList.toggle("on", x.dataset.tab === name);
    if (x.dataset.tab === name) x.setAttribute("aria-current", "page"); else x.removeAttribute("aria-current");
  });
}

// Open a page and load what it shows.
// A page already prepared shows at once as it is; it is read again only when the archive changed since
// (nav.js: freshen), keeping where it was scrolled.
function goTo(name) {
  if (name === "folders-root") return openFolder("");
  showTab(name);
  freshen(name);
  if (name === "dictate") readyToType();
}

for (const b of document.querySelectorAll("nav.pages button")) b.addEventListener("click", () => goTo(b.dataset.tab));

// chips and other spans that act as buttons answer Enter and Space from the keyboard, like buttons
document.addEventListener("keydown", (e) => {
  const t = e.target;
  if ((e.key === "Enter" || e.key === " ") && t instanceof HTMLElement && t.getAttribute("role") === "button" && t.tagName !== "BUTTON") {
    e.preventDefault();
    t.click();
  }
});

function openSettings() {
  goTo("setup");
}

// ---------------------------------------------------------------- the archive

let archive = null; // the overview of the archive open now

async function pickFolder(title) {
  try {
    const p = await window.__TAURI__.dialog.open({ directory: true, title });
    return Array.isArray(p) ? p[0] : p;
  } catch (e) {
    console.error(e);
    return null;
  }
}

// Open (or make) the archive in a folder. A folder the user picked, or one from the list of recent ones,
// is their go for the background work too.
async function openArchive(data, { create = false, trust, emoji = null } = {}) {
  welcomeNote();
  try {
    const o = await invoke("open_archive", { data, create, trust: trust ?? null, emoji });
    if (o.spaces) setSpaces(o.spaces);
    archiveOpened(o);
    askMissingEmoji();
    return true;
  } catch (e) {
    const s = String(e);
    if (s.includes("«Оновити архів»")) {
      // one press: a copy of the base, the upgrade, and the old year/month folders moved, if there are any
      let old = 0;
      try { old = await invoke("old_folders", { data }); } catch (err) { /* only the upgrade then */ }
      if (old) {
        welcomeNote(`Цей архів створила попередня версія Скрині. ${filesText(old)} у старих папках «рік/місяць» можна перекласти в головну папку під їхніми іменами.`,
          el("button", { text: "Перекласти", onclick: (ev) => upgradeArchive(ev, data, true) }));
      } else {
        welcomeNote("Цей архів створила попередня версія Скрині.", el("button", { text: "Оновити", onclick: (ev) => upgradeArchive(ev, data) }));
      }
    } else if (s.includes("немає архіву")) {
      welcomeNote("У цій папці ще немає архіву.", el("button", { text: "Створити тут", onclick: () => openArchive(data, { create: true }) }));
    } else {
      welcomeNote(plain(e, "Не вдалося відкрити цей архів."));
    }
    showWelcome(true);
    return false;
  }
}

// An archive of the previous version: a copy of its base is made first, then it is brought up to date.
async function upgradeArchive(ev, data, move = false) {
  ev.target.disabled = true;
  ev.target.textContent = move ? "Перекладаю…" : "Оновлюю…";
  try {
    await invoke("upgrade_archive", { data });
    if (move) toRootRunning = true; // the bar shows the move, not the offer
    if (await openArchive(data, { trust: true }) && move) startToRoot();
    else toRootRunning = false;
  } catch (e) {
    toRootRunning = false;
    welcomeNote(plain(e, "Не вдалося оновити архів."));
  }
}

function welcomeNote(text, ...extra) {
  const n = $("w-note");
  if (!text) { n.hidden = true; return fill(n); }
  fill(n, el("span", { text }), ...extra);
  n.hidden = false;
}

function showWelcome(on) {
  document.body.classList.toggle("no-archive", on);
  $("welcome").hidden = !on;
}

async function drawRecent() {
  let s = {};
  try { s = await invoke("settings"); } catch (e) { console.error(e); }
  const list = (s.recent || []).slice(0, 5);
  fill($("w-recent"),
    list.length ? el("p", { class: "welcome-sub", text: "Нещодавні" }) : null,
    list.map((r) => el("button", { class: "recent", title: "", onclick: () => openArchive(r, { trust: true }) },
      icon("archive"), el("span", { text: folderName(r) }))));
  return s;
}

// making a space asks for its emoji first (docs/decisions.md, 2026-12-16)
async function createSpace() {
  const emoji = await pickEmoji("Вибери емодзі для нового сховища", null);
  if (!emoji) return;
  const p = await pickFolder("Де створити сховище");
  if (p) openArchive(p, { create: true, emoji });
}
$("w-create").addEventListener("click", createSpace);
$("w-open").addEventListener("click", async () => {
  const p = await pickFolder("Відкрити архів");
  if (p) openArchive(p, { trust: true });
});

// «Що нового»: changes to how the basic things work (clicks, keys, layout) are told once, before he meets them
// (his rule, 2026-12-13 14:00). Each entry is said once; «Зрозуміло» puts it away for good.
const NEWS = [
  ["2026-12-20-one-click", "Тепер файл відкривається одним кліком, усюди: у сітці, у «Знахідках», «Дублікатах», «Розповідях» і «Нотатках». Щоб вибрати кілька файлів, клацай з Ctrl чи Shift, обведи їх рамкою або натисни й потримай на сенсорному екрані."],
  ["2026-12-20-story-cards", "«Розповіді» тепер картки за роками й місяцями; мікрофон на картці одразу починає розповідь."],
  ["2026-12-20-panel2", "У «Папках» і «Мітках» зліва з'явилась друга панель: дерево папок або список міток з пошуком. Її можна сховати кнопкою вгорі."],
  ["2026-12-20-merge-undo", "Після об'єднання двох міток унизу є «Повернути»: обидві мітки повертаються такими, як були."],
  ["2026-12-24-spaces", "Кілька сховищ в одному вікні. «Відкрити наявне…» і «Створити нове…» в «Параметрах» тепер додають сховище поруч, а не замінюють відкрите. Між сховищами — кнопки з емодзі внизу бічної панелі або свайп двома пальцями вліво-вправо по ній; «Усі сховища» шукає в усіх одразу."],
  ["2026-12-24-place", "Тека сховища лишається на своєму місці, і в ній тепер тільки твоє: файли, нотатки й мітки. Базу, прев'ю та моделі розпізнавання Скриня тримає окремо на цьому пристрої й перенесе їх туди сама. Моделі, встановлені один раз, працюють у кожному сховищі."],
  ["2026-12-24-journal", "Скриня тепер помічає, що ти робиш із файлами просто в теці сховища. Перейменований чи перенесений файл зберігає мітки, покладений у теку з'являється в Скрині сам, а видалений зникає зі списків. Усе це видно в «Параметрах», у «Журналі змін»."],
  ["2026-12-25-emptying", "Кошик тепер чиститься сам: файл зникає з нього назавжди через 30 діб. Файли, які вже там лежать, рахують свої 30 діб від сьогодні. Інший час, «Ніколи» або найбільший розмір кошика вибирай у «Параметрах»."],
];
function showNews() {
  const bar = $("news");
  let seen = [];
  try { seen = JSON.parse(localStorage.getItem("news-seen") || "[]"); } catch { seen = []; }
  const fresh = NEWS.filter(([k]) => !seen.includes(k));
  if (!fresh.length) return (bar.hidden = true);
  fill(bar,
    el("div", { class: "move-text" }, el("b", { text: "Що нового. " }),
      fresh.length === 1 ? fresh[0][1] : el("ul", { class: "news-list" }, fresh.map(([, t]) => el("li", { text: t })))),
    el("button", { class: "quiet", text: "Зрозуміло", onclick: () => {
      localStorage.setItem("news-seen", JSON.stringify([...seen, ...fresh.map(([k]) => k)]));
      bar.hidden = true;
    } }));
  bar.hidden = false;
}

function archiveOpened(o, { keepTab = false } = {}) {
  archive = o;
  showNews();
  showWelcome(false);
  // device.js: a new or changed device gets its speed test (a proposal only), once the archive may be written to
  if (typeof deviceOpened === "function") deviceOpened(o);
  $("hits").replaceChildren();
  $("hits")._query = undefined;
  // nav.js: another archive starts its own history, and its pages are prepared anew
  navReset();
  refreshGen();
  treeOpen.clear();
  loadTree();
  loadSideCounts();
  loadFeatures();
  checkToRoot(o);
  if (currentTab() === "setup") loadSettings();
  else if (keepTab && currentTab() === "view" && railNowTab() === "folders-root") openFolder("");
  else goTo(currentTab() === "view" ? "search" : currentTab());
}
// the page of the sidebar he is on (a folder, a label or a file open over it keeps it marked)
function railNowTab() { return document.body.dataset.rail; }

// ---------------------------------------------------------------- old year/month folders
// Files of the old layout (folders by year and month) go to the archive's main folder under their own
// names with one press, once. A move cut off before, or files another program held, go on by
// themselves the next time the archive opens. The bar is there only while there is something to do.

const nf = (n) => Number(n || 0).toLocaleString("uk-UA");

async function checkToRoot(o) {
  const bar = $("to-root");
  if (toRootRunning) return;
  bar.hidden = true;
  let s;
  try { s = await invoke("to_root_state"); } catch (e) { return; }
  if (toRootRunning) return;
  if (s.copy || !(s.files || s.resume)) return;
  if (s.resume && o && o.work_ok) return startToRoot();
  // a one-time job: offered only on «Усі файли» and «Папки», and «Не зараз» puts it away until the next start
  if (toRootLater) return;
  fill(bar,
    el("span", { class: "move-text", text: `Старі папки «рік/місяць»: ${filesText(s.files)} можна перекласти в головну папку під їхніми іменами.` }),
    el("button", { class: "quiet", text: "Не зараз", onclick: () => { toRootLater = true; bar.hidden = true; bar.classList.remove("offer"); } }),
    el("button", { text: "Перекласти", onclick: () => { bar.classList.remove("offer"); startToRoot(); } }));
  bar.classList.add("offer");
  bar.hidden = false;
}
let toRootLater = false;

let toRootRunning = false;

async function startToRoot() {
  toRootRunning = true;
  showToRoot(0, 0);
  try {
    await invoke("to_root_run");
  } catch (e) {
    toRootRunning = false;
    toRootDone(null, e);
  }
}

function showToRoot(done, total) {
  const bar = $("to-root");
  const meter = el("progress", { class: "move-meter" });
  if (total) { meter.max = total; meter.value = done; }
  fill(bar,
    el("span", { class: "move-text", text: total ? `Перекладаю: ${nf(done)} з ${nf(total)}` : "Перекладаю…" }),
    meter);
  bar.hidden = false;
}

function toRootDone(r, error) {
  const bar = $("to-root");
  const close = () => { bar.hidden = true; };
  if (error) {
    fill(bar,
      el("span", { class: "move-text", text: plain(error, "Не вдалося перекласти файли. Вони лишились, де були.") }),
      el("button", { class: "quiet", text: "Спробувати ще", onclick: startToRoot }));
    bar.hidden = false;
    return;
  }
  const words = [r.moved ? `Готово: перекладено ${filesText(r.moved)}.` : "Готово."];
  if (r.left) words.push(r.left === 1 ? "1 файл був зайнятий іншою програмою, докладу його при наступному відкритті Скрині."
    : `${filesText(r.left)} були зайняті іншою програмою, докладу їх при наступному відкритті Скрині.`);
  for (const f of r.folders_kept || []) words.push(`У папці ${f} лишились твої файли.`);
  fill(bar, el("span", { class: "move-text", text: words.join(" ") }), el("button", { class: "quiet", text: "Гаразд", onclick: close }));
  bar.hidden = false;
  // a clean finish goes by itself; one with something to say waits for «Гаразд»
  if (!r.left && !(r.folders_kept || []).length) setTimeout(close, 6000);
  invoke("overview").then((o) => (archive = o)).catch(() => {});
  loadTree();
  if (currentTab() === "search") runFilter({ keep: true });
  else if (currentTab() === "folders" && typeof loadFolders === "function") loadFolders();
}

listen("to_root", ({ payload: p }) => {
  if (p.finished || p.error) {
    toRootRunning = false;
    toRootDone(p.finished, p.error);
  } else {
    showToRoot(p.done, p.total);
  }
});

// The pages that are only there when they have something: «Невпевнено», «Не розібрано»; and the count by «Знахідки».
async function loadSideCounts() {
  const side = (tab, n) => {
    const b = document.querySelector(`nav.pages button[data-tab="${tab}"]`);
    const badge = $(`n-${tab}`);
    if (badge) badge.textContent = n ? String(n) : "";
    if (tab !== "findings" && b) b.hidden = !n;
  };
  try { side("findings", (await invoke("page", { name: "findings", args: { limit: 1, checks: true } })).total || 0); } catch (e) { console.error(e); }
  try { side("unsure", (await invoke("page", { name: "unsure", args: {} })).total || 0); } catch (e) { side("unsure", 0); }
  try { side("unread", (await invoke("page", { name: "service", args: { name: "Вміст не розібрано" } })).total || 0); } catch (e) { side("unread", 0); }
  // «Дублікати» shows in the menu only while there are copies (as in Photos); no count, no badge
  try {
    const d = await invoke("page", { name: "dups", args: {} });
    const t = d.totals || {};
    const b = document.querySelector('nav.pages button[data-tab="dups"]');
    if (b) b.hidden = !((t.proposed || 0) + (t.agreed || 0) + (t.deleted || 0) + (d.places || []).length);
  } catch (e) { /* the menu stays as it is */ }
}

// ---------------------------------------------------------------- «Налаштування»

async function loadSettings() {
  drawSpaceRows();
  loadPlace();
  loadFeatures();
  loadEmptying();
  showPower();
  showWork();
}

// both add a space beside the ones open (before 2026-12-24 they replaced the archive that was open)
$("arch-open").addEventListener("click", async () => {
  const p = await pickFolder("Відкрити сховище");
  if (p) openArchive(p, { trust: true });
});
$("arch-create").addEventListener("click", createSpace);

async function showPower() {
  try {
    const p = await invoke("power_state");
    $("on-battery").checked = p.on_battery;
    $("hide-adult").checked = (await page("hide_adult")).on;
  } catch (e) {
    console.error(e);
  }
}
$("hide-adult").addEventListener("change", async (e) => {
  try {
    await act("hide_adult", { on: e.target.checked });
  } catch (err) {
    toast(plain(err));
  }
  showPower();
});
// «Розтягувати малі картинки на весь екран»: this window's own choice (sharp.js); the viewer follows at once
$("fill-small").checked = fillSmall;
$("fill-small").addEventListener("change", (e) => setFillSmall(e.target.checked));
$("on-battery").addEventListener("change", async (e) => {
  try {
    await invoke("power_set", { onBattery: e.target.checked });
  } catch (err) {
    toast(plain(err));
  }
  showPower();
});

let paused = false;
let lastWork = {};

// One line for the background work: in the header and beside its switch.
function workText(w) {
  const left = Object.values(w.left || {}).reduce((a, b) => a + b, 0);
  if (w.paused) return left ? `На паузі. Чекають ${left}` : "На паузі";
  if (w.notes && w.notes.battery && left) return `Чекаю на живлення від мережі: лишилось ${left}`;
  if (w.idle) return "Усе розібрано";
  return `Розбираю файли: лишилось ${left}`;
}

function showWork() {
  $("work-on").checked = !paused;
  $("work-state").textContent = lastWork.left ? workText(lastWork) : "";
}

listen("work", ({ payload: w }) => {
  paused = w.paused;
  lastWork = w;
  // the people page follows the faces as they are found and grouped
  if ((w.step === "faces" || w.step === "groups" || w.idle) && $("people").classList.contains("on")) loadPeoplePaced();
  const whose = several() && w.space ? spaceByKey(w.space) : null;
  const line = (whose && !w.idle ? `${whose.emoji || whose.name} · ` : "") + workText(w);
  // the background work shows as a dot on «Параметри» (its name and tip say what is going on)
  const busy = line !== "Усе розібрано";
  $("work-line").textContent = busy ? line : "";
  $("work-dot").hidden = !busy || !!w.paused;
  document.querySelector('nav.pages button[data-tab="setup"]').dataset.tip = busy ? `Параметри · ${line}` : "Параметри";
  showWork();
  if (w.idle) countsTimer = later(loadSideCounts, 500, countsTimer);
  // a story's text is ready: show it and its cards. The note is a file beside the archive, so what the window kept of the
  // stories is old. Not over a story he is editing: what he typed is not saved yet
  if (w.step === "story") {
    for (const k of [...kept.keys()]) if (k.startsWith("story_")) kept.delete(k);
    if (story.name && !$("story-note").querySelector("textarea")) openStory(story.name);
  }
});
let countsTimer = null;

$("work-on").addEventListener("change", async (e) => {
  try {
    paused = await invoke("work_pause", { pause: !e.target.checked });
  } catch (err) {
    toast(plain(err));
  }
  showWork();
});

listen("import", async ({ payload: p }) => {
  // the pages the window kept are from before the files came: without this the grid would show no new file
  if (p.error || p.finished) await refreshGen({ fresh: true });
  if (p.error) {
    toast(plain(p.error, "Не вдалося додати файли."));
  } else if (p.finished) {
    const r = p.finished;
    const added = r.new || 0;
    const copies = r.copies || 0;
    const text = added && copies ? `Додано ${filesText(added + copies)}. ${copies} з них ${copies === 1 ? "такий самий, як інший файл" : "такі самі, як інші файли"} архіву, їх видно в «Дублікатах»`
      : added ? `Додано: ${filesText(added)}`
      : copies ? "Ці файли вже є в архіві, їх видно в «Дублікатах»" : "Нових файлів немає";
    const tell = r.batch && added ? el("button", { class: "quiet", onclick: () => { $("toast").hidden = true; tellAbout(r.batch); } }, icon("mic"), "Розказати, що це") : null;
    const asked = (r.questions || []).length;
    if (asked && !added && !copies) toast(asked === 1 ? "Один файл уже є в архіві: спитаю, що з ним зробити" : `${filesText(asked)} уже є в архіві: спитаю, що з ними зробити`);
    else toast(text, tell);
    invoke("overview").then((o) => (archive = o)).catch(() => {});
    loadTree();
    if (currentTab() === "search") runFilter({ keep: true });
    if (asked) askClashes(r.questions);
  } else {
    toast(`Додаю: ${p.done} з ${p.total}`);
  }
});

// ---------------------------------------------------------------- files: tiles, Quick Look, one file

// Results are shown a page at a time (more as the list is scrolled), each picture by its small preview,
// so a search never makes the window lay out and decode hundreds of photos at once.
const HITS_PAGE = 60;

// A tile's picture: the preview, or the file type's icon (never a word).
function picture(h) {
  if (h.thumb) return el("img", { src: convertFileSrc(h.thumb), loading: "lazy", decoding: "async", alt: "" });
  return el("span", { class: "tile-icon" }, icon(KIND_ICON[h.kind] || "file"), h.ext ? el("small", { text: h.ext.toUpperCase() }) : null);
}

// A tile in a grid: one click (or Space, or Enter) opens it in Quick Look, where ← and → go through the same
// grid; Ctrl/⌘-click, Shift-click, the frame or a long press selects. `list` is the grid's files, in order.
// «2:14»: how long a recording is
function clockText(s) {
  s = Math.round(s);
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), x = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${x}` : `${m}:${x}`;
}

// a voice note as a violet tile with its sound wave; a document as its first page
const WAVE_BARS = Array.from({ length: 22 }, (_, i) => 8 + Math.abs(Math.sin(i * 1.7) * 28) + (i % 4) * 3);
function tileFace(h) {
  if (!h.thumb && h.kind === "audio") {
    const svg = `<svg viewBox="0 0 120 120" preserveAspectRatio="xMidYMid meet" aria-hidden="true">${WAVE_BARS.map((b, i) =>
      `<rect x="${16 + i * 4}" y="${60 - b / 2}" width="2.4" height="${b}" rx="1.2" fill="#fff"/>`).join("")}</svg>`;
    const face = el("span", { class: "voice-face" });
    face.innerHTML = svg;
    return face;
  }
  if (!h.thumb && h.kind === "document" && h.lines) return el("span", { class: "page-face" }, el("span", { text: h.lines }));
  return picture(h);
}

// ---------------------------------------------------------------- the same file twice
// docs/decisions.md, «The same file twice»: what was added with no clash is in already; for every other
// file one window asks, one file at a time, with both files side by side in the duplicates card format.
// Nothing is chosen for him (no button stands out as the default, as in Windows' own question): closing the
// window skips the rest, and the files he added stay where they were.
const CLASH = {
  name: { title: (q) => `У папці вже є файл «${q.name}»`, buttons: [["skip", "Пропустити"], ["replace", "Замінити"], ["both", "Зберегти обидва"]] },
  same: { title: () => "Цей файл уже лежить тут", buttons: [["skip", "Пропустити"], ["both", "Зберегти обидва"]] },
  elsewhere: { title: () => "Такий самий файл уже є в архіві", buttons: [["skip", "Не додавати"], ["copy", "Зберегти копію"], ["link", "Додати посиланням"]] },
  bin: { title: () => "Такий самий файл лежить у Кошику", buttons: [["skip", "Пропустити"], ["restore", "Дістати з Кошика сюди"]] },
};
function clashWhy(q, c) {
  const there = c.existing.folder === "Архів" ? "у головній папці архіву" : `у папці «${c.existing.folder}»`;
  if (q.kind === "same") return "Вміст збігається байт у байт. «Пропустити» нічого не змінює; «Зберегти обидва» покладе тут другу копію з (2) у назві.";
  if (q.kind === "elsewhere") return `Вміст збігається байт у байт, файл лежить ${there}. Копія займе ще ${bytesText(q.size)}; посилання місця не займає: Скриня покаже тут той самий файл зі стрілочкою.`;
  if (q.kind === "bin") return "Вміст збігається байт у байт. Його можна дістати з Кошика й покласти сюди.";
  const look = { same_picture: "Картинка та сама, але це не той самий файл: різняться дані всередині файлу.", similar: "Файли схожі на вигляд, але це не той самий файл.", different: "Це різні файли з однаковою назвою." }[c.look] || "Вміст різний, назва однакова.";
  return `${look} «Замінити» покладе старий файл у Кошик; «Зберегти обидва» залишить його як є, а новий назве з (2).`;
}
function clashFacts(h, isNew) {
  return {
    name: h.name,
    where: isNew ? `Звідки: папка «${h.from}»` : h.folder === "Кошик" ? "У Кошику" : `Папка: ${h.folder === "Архів" ? "головна папка архіву" : h.folder}`,
    date: h.taken_at ? `Дата: ${humanDate(h.taken_at)}` : "Дата невідома",
    size: bytesText(h.size),
    pixels: h.width && h.height ? `${h.width} × ${h.height}` : "",
  };
}
async function askClashes(questions) {
  const todo = [...questions];
  const done = { added: 0, skipped: 0 };
  let same = null; // «Так само для решти»: [kind, choice]
  const total = todo.length;
  const finish = () => {
    afterTrash();
    if (done.added) toast(`Готово: ${done.added === 1 ? "один файл додано" : `додано ${filesText(done.added)}`}`);
  };
  const next = async () => {
    const q = todo.shift();
    if (!q) return finish();
    if (same && same[0] === q.kind) return answer(q, same[1]).then(next);
    let c;
    try {
      c = await invoke("import_question", { question: q });
    } catch (e) {
      toast(plain(e));
      return next();
    }
    const left = todo.filter((x) => x.kind === q.kind).length;
    const facts = [clashFacts(c.existing, false), clashFacts(c.new, true)];
    const keys = ["name", "where", "date", "size", "pixels"].filter((k) => facts.some((f) => f[k]));
    const differs = new Set(keys.filter((k) => k !== "where" && facts[0][k] !== facts[1][k]));
    const fileBox = (h, f, label) => el("div", { class: "dup-file" },
      el("p", { class: "muted clash-label", text: label }),
      el("div", { class: "thumb" }, h.thumb ? picture(h) : el("span", { class: "noimg-face", text: (h.name || "").split(".").pop().toUpperCase() })),
      el("ul", { class: "dup-facts" }, keys.map((k) => f[k] ? el("li", { class: (k === "name" ? "nm " : "") + (differs.has(k) ? "diff" : ""), text: f[k] }) : null)));
    const all = left ? el("label", { class: "clash-all" }, el("input", { type: "checkbox" }), ` Так само для решти таких файлів (${left})`) : null;
    const body = el("div", { class: "clash" },
      el("p", { class: "clash-why", text: clashWhy(q, c) }),
      el("div", { class: "dup-files clash-files" }, fileBox(c.existing, facts[0], "Уже в архіві"), fileBox(c.new, facts[1], "Новий")),
      total > 1 ? el("p", { class: "muted", text: `Файл ${total - todo.length} з ${total}` }) : null,
      all);
    let chose = false;
    const buttons = CLASH[q.kind].buttons.map(([id, text]) => el("button", { class: "quiet", text, onclick: async () => {
      chose = true;
      if (all?.querySelector("input").checked) same = [q.kind, id];
      d.close();
      await answer(q, id);
      next();
    } }));
    const d = sheet(CLASH[q.kind].title(q), body, buttons.slice(1), { cancel: buttons[0].textContent });
    d.classList.add("clash-sheet");
    // the first button of the sheet («Пропустити» / «Не додавати») answers this file only
    d.querySelector(".sheet-actions > button.quiet").replaceWith(el("button", { class: "quiet", text: buttons[0].textContent,
      onclick: () => { chose = true; if (all?.querySelector("input").checked) same = [q.kind, "skip"]; d.close(); answer(q, "skip").then(next); } }));
    // Esc or a click outside: nothing more is added
    d.addEventListener("close", () => { if (!chose) { done.skipped += todo.length + 1; todo.length = 0; finish(); } });
  };
  const answer = async (q, choice) => {
    if (choice === "skip") { done.skipped++; if (q.kind === "name" || q.kind === "bin") return; }
    try {
      await invoke("import_answer", { question: q, choice });
      if (choice !== "skip") done.added++;
    } catch (e) {
      toast(plain(e, `Не вдалося з «${q.name}»`));
    }
  };
  next();
}

// The kind of file by its name, for saying what differs: «GIF», «PNG».
const formatOf = (name) => { const m = /\.([^./\\]+)$/.exec(String(name || "")); return m ? m[1].toUpperCase() : ""; };

// Before files go to the bin: a file that has links is asked about, one by one (docs/decisions.md, «Links
// when the file itself goes to the bin»); files without links go without a question. Gives the ids to put
// in the bin. Esc or a press outside the sheet keeps every file with links where it is.
async function askLinks(ids) {
  let r;
  try { r = await invoke("page", { name: "links_of", args: { files: ids } }); } catch (e) { return ids; }
  const asked = r.files || [];
  if (!asked.length) return ids;
  const keep = new Set();
  let same = null;
  for (const [i, f] of asked.entries()) {
    if (same) { if (same === "skip") keep.add(f.id); continue; }
    const left = asked.length - i - 1;
    const choice = await new Promise((done) => {
      let chose = false;
      const all = left ? el("label", { class: "clash-all" }, el("input", { type: "checkbox" }), ` Так само для решти таких файлів (${left})`) : null;
      const n = f.links.length;
      const body = el("div", { class: "clash" },
        el("p", { class: "clash-why", text: `Файл лежить ${f.where === "Архів" ? "у головній папці архіву" : `у папці «${f.where}»`}, а ${n === 1 ? "посилання на нього є" : `${n} посилання на нього є`} ${f.links.length === 1 ? `у папці «${f.links[0]}»` : `у папках ${f.links.map((x) => `«${x}»`).join(", ")}`}. Якщо покласти його в Кошик, посилання зникнуть разом з ним; коли повернеш файл з Кошика, повернуться і вони.` }),
        asked.length > 1 ? el("p", { class: "muted", text: `Файл ${i + 1} з ${asked.length}` }) : null,
        all);
      const pick = (c) => { chose = true; if (all?.querySelector("input").checked) same = c; d.close(); done(c); };
      const d = sheet(`У файлу «${f.name}» є посилання`, body,
        [el("button", { class: "quiet", text: "У кошик разом з посиланнями", onclick: () => pick("trash") })],
        { cancel: "Пропустити цей файл" });
      d.classList.add("clash-sheet");
      d.querySelector(".sheet-actions > button.quiet").replaceWith(el("button", { class: "quiet", text: "Пропустити цей файл", onclick: () => pick("skip") }));
      // Esc or a click outside: this file and the rest with links stay
      d.addEventListener("close", () => { if (!chose) { same = "skip"; done("skip"); } });
    });
    if (choice === "skip") keep.add(f.id);
  }
  return ids.filter((id) => !keep.has(id));
}

function linkMark(h) {
  const m = el("span", { class: "link-mark", title: h.place_kind === "link" ? `Посилання: сам файл лежить у папці «${h.kept}»` : "Цей файл є ще в іншій папці через посилання" });
  m.innerHTML = '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M5 11 11 5M6.5 5H11v4.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>';
  return m;
}


function hitCard(h, list) {
  const card = el("div", { class: "hit", tabindex: "-1", "aria-label": h.name },
    el("div", { class: "thumb" }, tileFace(h)),
    h.duration ? el("span", { class: "dur" }, icon(h.kind === "audio" ? "mic" : "play"), clockText(h.duration)) : null,
    el("div", { class: "name", text: h.name }),
    // the same bytes the archive keeps in another folder: shown where the user put it, with where it is kept
    h.copy_of != null ? el("div", { class: "sub", text: h.copy_here ? `та сама, що «${h.copy_name}»` : `та сама, що в «${h.copy_of ? h.copy_of.split("/").pop() : "Архів"}»` }) : null,
    // a file he keeps in more than one folder by a link: every place carries the same arrow, the real one too
    h.linked ? linkMark(h) : null,
    spaceMark(h));
  if (h.copy_of != null) card.classList.add("copy");
  if (!h.thumb) card.classList.add(h.kind === "audio" ? "voice" : h.kind === "document" && h.lines ? "doc" : "noimg");
  card._hit = h;
  card._list = list;
  // One click opens the file on every device (docs/decisions.md, «One click opens a file on every device»,
  // 2026-12-15). Selecting: Ctrl/⌘-click or Shift-click, the frame, or a long press on a touch screen.
  card.addEventListener("click", (e) => {
    e.stopPropagation();
    if (card._held) { card._held = false; return; }
    if (e.ctrlKey || e.metaKey || e.shiftKey) return selectCard(card, e);
    openCard(card);
  });
  card.addEventListener("pointerdown", (e) => {
    if (e.pointerType !== "touch") return;
    const x = e.clientX, y = e.clientY;
    const t = setTimeout(() => { card._held = true; selectCard(card, { ctrlKey: true }); }, 500);
    const stop = (m) => { if (m.type !== "pointermove" || Math.hypot(m.clientX - x, m.clientY - y) > 10) { clearTimeout(t); off(); } };
    const off = () => ["pointermove", "pointerup", "pointercancel"].forEach((k) => card.removeEventListener(k, stop));
    ["pointermove", "pointerup", "pointercancel"].forEach((k) => card.addEventListener(k, stop));
  });
  card.addEventListener("contextmenu", (e) => { if (card._held) e.preventDefault(); });
  return card;
}

// Selection as in Photos and Finder: Ctrl/⌘-click adds a file or takes it away, Shift-click selects
// everything up to it (a plain click opens the file). A page that can do something with the selected files shows
// its bar only while something is selected (selectionBar).
function selectCard(card, e) {
  const grid = card.parentElement;
  if (!grid) return;
  const scope = card.closest("[data-selscope]") || grid;
  const cards = [...grid.querySelectorAll(":scope > .hit")];
  if (e && (e.ctrlKey || e.metaKey)) {
    card.classList.toggle("on");
    grid._anchor = card;
  } else if (e && e.shiftKey && grid._anchor && cards.includes(grid._anchor)) {
    const a = cards.indexOf(grid._anchor), b = cards.indexOf(card);
    cards.forEach((c, i) => c.classList.toggle("on", i >= Math.min(a, b) && i <= Math.max(a, b)));
  } else {
    scope.querySelectorAll(".hit.on").forEach((x) => x.classList.remove("on"));
    card.classList.add("on");
    grid._anchor = card;
  }
  card.focus({ preventScroll: true });
  scope.dispatchEvent(new CustomEvent("selchange", { bubbles: true }));
}

function clearSelection(scope) {
  if (!scope) return;
  const on = scope.querySelectorAll(".hit.on");
  if (!on.length) return;
  on.forEach((x) => x.classList.remove("on"));
  scope.dispatchEvent(new CustomEvent("selchange", { bubbles: true }));
}

const selectedIn = (scope) => [...new Set([...scope.querySelectorAll(".hit.on")].map((c) => c._hit?.id).filter(Boolean))];

// The box that scrolls around `node` (a page, or the grid of «Усі файли»).
function scrollerOf(node) {
  for (let n = node; n && n !== document.body; n = n.parentElement) {
    if (/(auto|scroll)/.test(getComputedStyle(n).overflowY)) return n;
  }
  return document.scrollingElement;
}

// After a change the page is drawn again in place, never from the top (the user, 2026-12-14: «я десь
// всередині архіву… я щось роблю і воно мене кидає на самий верх»): what was at the top of the window stays
// there (the first file still on the page, or the first card), and the selected files stay selected.
// `redraw` may wait for the core; the old page stays on screen until the new one replaces it at once.
async function keepPlace(node, redraw) {
  if (!node) return redraw();
  const sc = scrollerOf(node);
  const top = () => (sc === document.scrollingElement ? 0 : sc.getBoundingClientRect().top);
  const keyOf = (c) => c._hit?.id ? "f:" + c._hit.id : c.dataset?.key ? "k:" + c.dataset.key : null;
  const marks = () => [...node.querySelectorAll(".hit, [data-key]")].filter((c) => keyOf(c) && c.getClientRects().length);
  const t0 = top();
  // the cards from the top of the window down: the first one that is still there after the change anchors it
  const seen = marks().filter((c) => c.getBoundingClientRect().bottom > t0 + 1).slice(0, 40)
    .map((c) => ({ key: keyOf(c), dy: c.getBoundingClientRect().top - t0 }));
  const was = sc.scrollTop;
  const picked = new Set(selectedIn(node));
  const out = await redraw();
  // a grid laid out by its width gets its sizes now, before the place is found
  node.querySelectorAll(".jgrid").forEach((g) => justify(g));
  sc.scrollTop = was;
  const now = new Map(marks().map((c) => [keyOf(c), c]));
  const anchor = seen.find((a) => now.has(a.key));
  if (anchor) sc.scrollTop += now.get(anchor.key).getBoundingClientRect().top - top() - anchor.dy;
  if (picked.size) {
    const scopes = new Set();
    for (const c of node.querySelectorAll(".hit")) {
      if (c._hit && picked.has(c._hit.id)) { c.classList.add("on"); scopes.add(c.closest("[data-selscope]") || c.parentElement); }
    }
    scopes.forEach((s) => s?.dispatchEvent(new CustomEvent("selchange", { bubbles: true })));
  }
  return out;
}

// The bar for the selected files of `scope`: hidden while nothing is selected, then «Вибрано 3» and the
// page's own actions (`build(ids)` returns the buttons). Esc or a click on an empty place clears it.
// Unless `opts.labels` is false, the bar also lists the labels the selected files carry, as in the keyword
// panel of Lightroom or Photos: «#Neon ×» takes a label off them; «#Шрайк 2 з 5 + ×» also puts it on the
// rest. The files stay selected, so several labels can be changed in a row; once the selection is let go,
// `opts.changed()` runs (the page shows its files anew), so nothing jumps while the user works.
function selectionBar(scope, build, opts = {}) {
  const bar = el("div", { class: "selbar", hidden: true });
  const chips = el("span", { class: "selbar-labels" });
  let seq = 0, timer = null, dirty = false;
  // the same on every page: «Вибрано N», the labels of the selected files, «Додати мітку…», «У кошик», then
  // the page's own buttons. A page that shows files out of the archive (the bin) has only its own.
  const own = opts.labels !== false;
  const mark = opts.mark || ((ids, name) => act("mark", { files: ids, name, sign: 1 }));
  const trash = opts.trash || (() => trashSelected(scope, "button"));
  function draw() {
    const ids = selectedIn(scope);
    if (bar.hidden && ids.length) bar._shown = Date.now();
    bar.hidden = !ids.length;
    if (!ids.length) {
      seq++;
      bar._labels = [];
      if (dirty) { dirty = false; if (opts.changed) opts.changed(); }
      return bar.replaceChildren();
    }
    const picker = own ? labelPicker(ids, (name) => Promise.resolve(mark(ids, name))
      .then(() => { toast(`Мітку «${name}» поставлено на ${filesText(ids.length)}`); changed(); opts.marked?.(); })
      .catch((e) => toast(plain(e))), { skip: (bar._labels || []).filter((l) => l.count === ids.length).map((l) => l.name) }) : null;
    bar._picker = picker;
    bar.replaceChildren(
      el("span", { class: "selbar-n", text: `Вибрано ${ids.length}` }),
      own ? chips : null,
      picker,
      own ? el("button", { class: "quiet selbar-trash", text: "У кошик", onclick: () => trash(ids) }) : null,
      ...build(ids, () => clearSelection(scope), changed).filter(Boolean).map((b) => (b.classList?.add("selbar-own"), b)),
      el("button", { class: "selbar-x", title: "Зняти вибір", "aria-label": "Зняти вибір", onclick: () => clearSelection(scope) }, icon("x")));
    if (!own) return;
    // the labels come from the core a moment later; the bar never waits for them
    const n = ++seq;
    clearTimeout(timer);
    timer = setTimeout(() => invoke("page", { name: "selection_labels", args: { files: ids } })
      .then((r) => { if (n === seq) drawLabels(r, ids); })
      .catch(() => { if (n === seq) chips.replaceChildren(); }), scope._marquee ? 120 : 0);
  }
  function changed() { dirty = true; draw(); }
  // take a label off the selected files; the toast puts it back
  const unmark = (l) => {
    const from = l.files.slice();
    act("mark", { files: from, label: l.id, sign: -1 })
      .then(() => {
        const undo = el("button", { class: "quiet", onclick: () => {
          $("toast").hidden = true;
          act("unmark", { files: from, label: l.id }).then(changed).catch((err) => toast(plain(err)));
        } }, icon("undo-2"), "Повернути");
        toast(`Мітку «${l.name}» прибрано з ${filesText(from.length)}`, undo);
        changed();
      })
      .catch((err) => toast(plain(err)));
  };
  bar._unmark = unmark;
  const drawLabels = (r, ids) => {
    bar._labels = r.labels;
    if (bar._picker) bar._picker.skip = r.labels.filter((l) => l.count === ids.length).map((l) => l.name);
    if (!r.labels.length) return fill(chips, el("span", { class: "selbar-none", text: "Міток немає" }));
    fill(chips, r.labels.map((l) => {
      const some = l.count < ids.length;
      return el("span", { class: "selchip" + (some ? " some" : ""), title: some ? `Мітка «${l.name}» є на ${l.count} з ${ids.length} вибраних` : `Мітка «${l.name}» є на всіх вибраних` },
        el("span", { class: "selchip-name", text: "#" + l.name }),
        some ? el("small", { text: `${l.count} з ${ids.length}` }) : null,
        some ? el("button", { class: "selchip-btn", title: "Поставити на решту вибраних", "aria-label": `Поставити «${l.name}» на решту`, onclick: (e) => {
          e.stopPropagation();
          const rest = ids.filter((i) => !l.files.includes(i));
          act("mark", { files: rest, label: l.id, sign: 1 })
            .then(() => { toast(`Мітку «${l.name}» поставлено на ${filesText(rest.length)}`); changed(); })
            .catch((err) => toast(plain(err)));
        } }, icon("plus")) : null,
        el("button", { class: "selchip-btn", title: "Прибрати з вибраних", "aria-label": `Прибрати «${l.name}»`, onclick: (e) => { e.stopPropagation(); unmark(l); } }, icon("x")));
    }));
  };
  scope.addEventListener("selchange", draw);
  scope.addEventListener("click", (e) => { if (!e.target.closest(".hit, .selbar, button, input, a, select")) clearSelection(scope); });
  scope._bar = bar;
  return bar;
}

// A click on any empty place of the page (not only between the tiles) lets the selection go, as in Finder.
document.addEventListener("click", (e) => {
  const t = e.target;
  if (!(t instanceof Element) || t.closest(".hit, .selbar, .toast-bar, #ql, button, input, textarea, select, a, label, summary, dialog, [contenteditable=true]")) return;
  document.querySelectorAll(".tab.on [data-selscope]").forEach((scope) => clearSelection(scope));
});
// The right-click menu is the same for every file, a photo, a note or a video, on every page: «Відкрити»,
// «Відкрити в іншій програмі», then what the page's own bar offers for the selected files («У кошик»,
// «Відновити», …). It replaces the browser's own menu, which differs for pictures and text and adds
// things that are not Скриня's. In a text field the usual menu stays (copy, paste).
let ctxMenu = null;
function closeCtx() {
  if (ctxMenu) ctxMenu.remove();
  ctxMenu = null;
}
document.addEventListener("contextmenu", (e) => {
  const t = e.target;
  if (t.closest?.("input, textarea, [contenteditable=true]")) return;
  e.preventDefault();
  closeCtx();
  const card = t.closest?.(".hit");
  if (!card || !card._hit) return;
  if (!card.classList.contains("on")) selectCard(card);
  const scope = card.closest("[data-selscope]") || card.parentElement;
  const ids = selectedIn(scope);
  const items = [];
  if (ids.length <= 1) {
    items.push(["Відкрити", () => openCard(card)]);
    items.push(["Відкрити в іншій програмі", () => invoke("open_outside", { id: card._hit.id }).catch((x) => toast(plain(x, "Не вдалося відкрити файл.")))]);
  }
  // then the same as the bar: «Прибрати мітку ›» (the labels the selected files carry), «Додати мітку…»,
  // «У кошик», and the page's own buttons (one place decides what a page can do)
  const bar = scope._bar;
  if (bar && !bar.hidden) {
    const labels = bar._labels || [];
    const own = [...bar.querySelectorAll(":scope > .selbar-own")];
    const trash = bar.querySelector(":scope > .selbar-trash");
    if (items.length && (bar._picker || trash || own.length)) items.push("-");
    if (bar._picker) {
      items.push(["Прибрати мітку", null, { sub: labels.map((l) => ["#" + l.name + (l.count < ids.length ? ` (${l.count} з ${ids.length})` : ""), () => bar._unmark(l)]), empty: "Міток немає" }]);
      items.push(["Додати мітку…", () => bar._picker.open()]);
    }
    if (trash) items.push(["У кошик", () => trash.click(), { danger: true }]);
    for (const b of own) items.push([b.textContent.trim(), () => b.click()]);
  }
  if (!items.length) return;
  const list = el("div", { class: "omenu-list ctx", role: "menu" });
  for (const it of items) {
    if (it === "-") { list.append(el("hr")); continue; }
    const [text, run, opt] = it;
    if (opt?.sub) {
      // a submenu, as in Finder: it opens to the side on hover or → and closes with ←
      const sub = el("div", { class: "omenu-list ctx sub", role: "menu", hidden: true });
      if (!opt.sub.length) sub.append(el("p", { class: "muted small ctx-none", text: opt.empty }));
      for (const [t, r] of opt.sub) sub.append(el("button", { role: "menuitem", text: t, onclick: () => { closeCtx(); r(); } }));
      const row = el("div", { class: "ctx-subrow" });
      const btn = el("button", { role: "menuitem", class: "has-sub", "aria-haspopup": "menu",
        onclick: (e) => { e.stopPropagation(); show(); sub.querySelector("button")?.focus(); } }, text, icon("chevron-right"));
      const show = () => {
        list.querySelectorAll(".sub").forEach((x) => (x.hidden = x !== sub));
        sub.hidden = false;
        const r = btn.getBoundingClientRect();
        const w = sub.offsetWidth || 200;
        sub.style.left = `${r.right + w + 8 > innerWidth ? r.left - w - 4 : r.right + 4}px`;
        sub.style.top = `${Math.min(r.top - 6, innerHeight - sub.offsetHeight - 8)}px`;
      };
      btn.addEventListener("mouseenter", show);
      btn.addEventListener("keydown", (e) => { if (e.key === "ArrowRight") { e.preventDefault(); show(); sub.querySelector("button")?.focus(); } });
      sub.addEventListener("keydown", (e) => { if (e.key === "ArrowLeft") { e.preventDefault(); sub.hidden = true; btn.focus(); } });
      row.append(btn, sub);
      list.append(row);
      continue;
    }
    list.append(el("button", { role: "menuitem", class: opt?.danger ? "danger" : "", text, onmouseenter: () => list.querySelectorAll(".sub").forEach((x) => (x.hidden = true)),
      onclick: () => { closeCtx(); run(); } }));
  }
  document.body.append(list);
  const r = list.getBoundingClientRect();
  list.style.left = `${Math.min(e.clientX, innerWidth - r.width - 8)}px`;
  list.style.top = `${Math.min(e.clientY, innerHeight - r.height - 8)}px`;
  ctxMenu = list;
  list.querySelector("button")?.focus({ preventScroll: true });
});
document.addEventListener("mousedown", (e) => { if (ctxMenu && !ctxMenu.contains(e.target)) closeCtx(); }, true);
// while the menu is open the keys are its own: Esc closes it, Enter or Space runs the item in focus,
// the arrows move between the items; nothing reaches the page under it
document.addEventListener("keydown", (e) => {
  if (!ctxMenu) return;
  // the list the focus is in (the menu or its open submenu); → and ← are the submenu's own
  const box = document.activeElement?.closest?.(".omenu-list") || ctxMenu;
  const items = [...box.querySelectorAll(":scope > button, :scope > .ctx-subrow > button")];
  const i = items.indexOf(document.activeElement);
  if (e.key === "ArrowRight" || e.key === "ArrowLeft") return;
  if (e.key === "Escape") closeCtx();
  else if (e.key === "Enter" || e.key === " ") { if (i >= 0) items[i].click(); else closeCtx(); }
  else if (e.key === "ArrowDown") items[(i + 1) % items.length]?.focus();
  else if (e.key === "ArrowUp") items[(i - 1 + items.length) % items.length]?.focus();
  else if (e.key !== "Tab") return closeCtx();
  else return;
  e.preventDefault();
  e.stopImmediatePropagation();
}, true);
addEventListener("blur", closeCtx);
addEventListener("scroll", closeCtx, true);

// How a typed text finds a name in the lists the window filters itself (the merge field, «Ще…»), by the
// same tiers as the core's label search (docs/decisions.md, «Labels are found by any word, a part or a
// slip»): 0 the whole name, 1 its start, 2 the start of every typed word, 3 a part, 4 the letters in order
// (three letters and more, close together as fzf scores them), 5 a slip of a letter; -1 when it misses.
// Case and Latin accents are folded; Cyrillic letters keep theirs (й is not и).
const plainText = (s) => String(s || "").trim().toLocaleLowerCase("uk").normalize("NFD")
  .replace(/([a-z])[\u0300-\u036f]+/g, "$1").normalize("NFC");
const wordsOf = (s) => s.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
function slipDistance(a, b) {
  const d = Array.from({ length: a.length + 1 }, (_, i) => [i, ...Array(b.length).fill(0)]);
  for (let j = 1; j <= b.length; j++) d[0][j] = j;
  for (let i = 1; i <= a.length; i++) for (let j = 1; j <= b.length; j++) {
    d[i][j] = Math.min(d[i - 1][j] + 1, d[i][j - 1] + 1, d[i - 1][j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
    if (i > 1 && j > 1 && a[i - 1] === b[j - 2] && a[i - 2] === b[j - 1]) d[i][j] = Math.min(d[i][j], d[i - 2][j - 2] + 1);
  }
  return d[a.length][b.length];
}
function findTier(text, name) {
  const q = plainText(text), n = plainText(name);
  if (!q) return 0;
  if (n === q || wordsOf(n).join(" ") === wordsOf(q).join(" ")) return 0;
  if (n.startsWith(q)) return 1;
  const qw = wordsOf(q), nw = wordsOf(n);
  const used = new Set();
  if (qw.length && qw.length <= nw.length && [...qw].sort((a, b) => b.length - a.length)
    .every((t) => { const i = nw.findIndex((w, k) => !used.has(k) && w.startsWith(t)); return i >= 0 && used.add(i); })) return 2;
  const letters = [...qw.join("")];
  if (letters.length >= 2 && n.includes(q)) return 3;
  if (letters.length < 3) return -1;
  // fzf's way, simplified: 16 a letter, more at a word's start and in a run, less for every gap
  const hay = [...nw.join(" ")];
  let at = -1, score = 0;
  for (const c of letters) {
    let i = hay.indexOf(c, at + 1);
    // prefer the same letter at a word's start, if one is ahead
    for (let k = i; k >= 0 && k < hay.length; k = hay.indexOf(c, k + 1)) if (k === 0 || hay[k - 1] === " ") { i = k; break; }
    if (i < 0) { score = -1; break; }
    score += 16 + (i === 0 || hay[i - 1] === " " ? 8 : 0) + (i === at + 1 ? 4 : 0) - (at >= 0 && i > at + 1 ? 3 + Math.min(i - at - 2, 5) : 0);
    at = i;
  }
  if (score >= letters.length * 15) return 4;
  const slip = qw.every((t) => {
    const allowed = t.length >= 8 ? 2 : 1;
    if (t.length < 3) return nw.some((w) => w.startsWith(t));
    return nw.some((w) => [w.length, t.length - 1, t.length, t.length + 1]
      .some((l) => l > 0 && l <= w.length && slipDistance([...t], [...w.slice(0, l)]) <= allowed));
  });
  return slip ? 5 : -1;
}

// «Додати мітку…» in a selection bar: the button turns into a field; Enter puts the label on the files.
// «Додати мітку…» wherever labels are put on files (the selection bar, the viewer): a field with the labels
// that fit under it, «Додати» and «Скасувати». ↑↓ move in the list, Enter or Tab puts the highlighted label
// (or the typed name, as a new label), Esc or «Скасувати» leaves it without a change. `done(name)` puts it on;
// `opts.skip` names labels all the files already carry (not offered), `opts.text` the button's words.
function labelPicker(ids, done, opts = {}) {
  const box = el("span", { class: "selbar-pick" + (opts.cls ? " " + opts.cls : "") });
  const btn = el("button", { class: opts.btnClass || "quiet", onclick: (e) => { e.stopPropagation(); open(); } },
    opts.icon ? icon(opts.icon) : null, opts.text || "Додати мітку…");
  box.append(btn);
  let seq = 0, hl = -1, found = [];
  function open() {
    const input = el("input", { placeholder: "Назва мітки", spellcheck: "false", "aria-label": "Назва мітки", autocomplete: "off" });
    const list = el("div", { class: "pick-list", role: "listbox", hidden: true });
    const add = el("button", { class: "pick-add", text: "Додати", disabled: true, onclick: (e) => { e.stopPropagation(); go(); } });
    const cancel = el("button", { class: "quiet", text: "Скасувати", onclick: (e) => { e.stopPropagation(); close(); } });
    const away = (e) => { if (!box.contains(e.target)) close(); };
    const close = () => {
      document.removeEventListener("pointerdown", away, true);
      box.classList.remove("picking");
      box.replaceChildren(btn);
      opts.onClose?.();
    };
    const draw = () => {
      list.hidden = !found.length;
      list.replaceChildren(...found.map((l, i) => el("div", {
        class: "pick-row" + (i === hl ? " hl" : ""), role: "option",
        onpointerdown: (e) => { e.preventDefault(); hl = i; go(); } },
        el("span", { class: "pick-name", text: "#" + l.name }), el("span", { class: "muted small", text: filesText(l.files || 0) }))));
    };
    const load = async () => {
      const my = ++seq;
      const text = input.value.trim().replace(/^#/, "");
      add.disabled = !text;
      if (!text) { found = []; hl = -1; return draw(); }
      let r = [];
      try { r = await invoke("label_suggest", { text, limit: 8 }); } catch { r = []; }
      if (my !== seq) return;
      const skip = new Set(box.skip || opts.skip || []);
      const seen = new Set();
      found = r.filter((l) => l.name && !skip.has(l.name) && !seen.has(l.name) && seen.add(l.name)).slice(0, 6);
      // the first label typed whole or from its start (its name, an alias, the other alphabet) is
      // highlighted; a label found by another word, a part or a slip waits for ↓, and Enter makes a new one
      hl = found.findIndex((l) => l.start === true || l.name.toLowerCase().startsWith(text.toLowerCase()));
      draw();
    };
    const go = () => {
      const name = hl >= 0 && found[hl] ? found[hl].name : input.value.trim().replace(/^#/, "");
      if (!name) return;
      close();
      done(name);
    };
    input.addEventListener("input", load);
    input.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Escape") { e.preventDefault(); close(); }
      else if (e.key === "Enter" || (e.key === "Tab" && hl >= 0)) { e.preventDefault(); go(); }
      else if (e.key === "ArrowDown" && found.length) { e.preventDefault(); hl = (hl + 1) % found.length; draw(); }
      else if (e.key === "ArrowUp" && found.length) { e.preventDefault(); hl = hl <= 0 ? found.length - 1 : hl - 1; draw(); }
    });
    box.classList.add("picking");
    box._close = close;
    box.replaceChildren(el("span", { class: "pick-field" }, input, list), add, cancel);
    document.addEventListener("pointerdown", away, true);
    input.focus();
    opts.onOpen?.();
  }
  box.open = open;
  return box;
}

// The name of a merged label, wherever Скриня proposes to merge labels (the user, 2026-12-14): the field
// starts empty and «Злити» waits until it has a name; a click on the field at once opens the list of the
// labels being merged, typing narrows it, and a typed name that is none of them shows first as a new name
// (as the search field's first line). The list keeps the keys of every list: ↑↓, Enter or Tab take a
// line, Esc closes it; with the list closed Enter belongs to the form around it.
function mergeName(names, onChange) {
  const input = el("input", { class: "ask-name merge-name", maxlength: "60", value: "", placeholder: "Назва спільної мітки",
    spellcheck: "false", autocomplete: "off", role: "combobox", "aria-expanded": "false", "aria-autocomplete": "list",
    "aria-label": "Назва спільної мітки" });
  const list = el("div", { class: "pick-list down merge-drop", role: "listbox", hidden: true });
  const box = el("span", { class: "pick-field merge-field" }, input, list);
  const uniq = [...new Set(names.filter(Boolean))];
  let items = [], hl = 0;
  const close = () => { list.hidden = true; input.setAttribute("aria-expanded", "false"); };
  const draw = () => {
    const t = input.value.trim().replace(/^#/, "");
    const low = t.toLocaleLowerCase("uk");
    items = uniq.map((n) => ({ name: n, tier: low ? findTier(t, n) : 0 })).filter((o) => o.tier >= 0)
      .sort((a, b) => a.tier - b.tier).map((o) => ({ name: o.name }));
    if (t && !uniq.some((n) => n.toLocaleLowerCase("uk") === low)) items.unshift({ name: t, fresh: true });
    hl = Math.min(hl, Math.max(0, items.length - 1));
    list.replaceChildren(...items.map((o, i) => el("div", { class: "pick-row" + (i === hl ? " hl" : ""), role: "option",
      "aria-selected": String(i === hl), onmousedown: (e) => { e.preventDefault(); e.stopPropagation(); take(i); } },
      el("span", { class: "pick-name", text: "#" + o.name }),
      el("span", { class: "muted small", text: o.fresh ? "нова назва" : "мітка, що зливається" }))));
    list.hidden = !items.length;
    input.setAttribute("aria-expanded", String(!list.hidden));
  };
  const take = (i) => {
    const o = items[i];
    if (!o) return;
    input.value = o.name;
    close();
    onChange();
  };
  for (const ev of ["click", "dblclick", "pointerdown"]) input.addEventListener(ev, (e) => e.stopPropagation());
  input.addEventListener("focus", () => { hl = 0; draw(); });
  input.addEventListener("click", () => { if (list.hidden) { hl = 0; draw(); } });
  input.addEventListener("input", () => { hl = 0; draw(); onChange(); });
  input.addEventListener("blur", () => close());
  input.addEventListener("keydown", (e) => {
    if (list.hidden) return;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault(); e.stopImmediatePropagation();
      hl = (hl + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length;
      draw();
    } else if (e.key === "Enter" || e.key === "Tab") {
      e.preventDefault(); e.stopImmediatePropagation();
      take(hl);
    } else if (e.key === "Escape") {
      e.preventDefault(); e.stopImmediatePropagation();
      close();
    }
  });
  return { box, input };
}

// A «…» menu like the one on an album in Photos: `items` are [text, action, {danger}]; null skips.
function moreMenu(items) {
  const wrap = el("span", { class: "omenu" });
  const list = el("div", { class: "omenu-list", role: "menu", hidden: true });
  const close = () => { list.hidden = true; document.removeEventListener("mousedown", away, true); };
  const away = (e) => { if (!wrap.contains(e.target)) close(); };
  for (const it of items.filter(Boolean)) {
    if (it === "-") { list.append(el("hr")); continue; }
    const [text, run, opt] = it;
    list.append(el("button", { role: "menuitem", class: opt?.danger ? "danger" : "", text, onclick: () => { close(); run(); } }));
  }
  const btn = el("button", { class: "omenu-btn quiet", "aria-label": "Ще дії", "aria-haspopup": "menu", onclick: () => {
    if (!list.hidden) return close();
    list.hidden = false;
    document.addEventListener("mousedown", away, true);
  } }, icon("ellipsis"));
  wrap.append(btn, list);
  wrap.addEventListener("keydown", (e) => e.key === "Escape" && close());
  return wrap;
}

// A small sheet over the page (like a macOS sheet): `body` and the buttons under it.
// A small sheet over the window. `cancel` names the button that closes it without doing anything
// («Скасувати» where the sheet asks for a choice). Esc and a click outside it close it too.
function sheet(title, body, buttons, { cancel = "Готово" } = {}) {
  const d = el("dialog", { class: "sheet" },
    el("h3", { text: title }), body,
    el("div", { class: "sheet-actions" }, el("button", { class: "quiet", text: cancel, onclick: () => d.close() }), ...(buttons || [])));
  d.addEventListener("close", () => d.remove());
  // a press on the dimmed page around the sheet closes it (mouse, touch and pen)
  const away = (e) => {
    if (e.target !== d || !d.open) return;
    const r = d.getBoundingClientRect();
    if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) d.close();
  };
  d.addEventListener("pointerdown", away);
  d.addEventListener("mousedown", away);
  document.body.append(d);
  d.showModal();
  return d;
}

// Opening never changes what is selected (one click opens, 2026-12-15): the file only gets the keyboard, so
// Enter, Space and the arrows go on from it.
function focusCard(card) {
  if (card.parentElement) card.parentElement._anchor = card;
  card.focus({ preventScroll: true });
}
function openCard(card) {
  // a «Назва мітки» field left open in the page is let go, as a click anywhere else does
  document.querySelectorAll(".selbar-pick.picking").forEach((b) => b._close?.());
  focusCard(card);
  const list = card._list || [...card.parentElement.querySelectorAll(":scope > .hit")].map((c) => c._hit).filter(Boolean);
  quickLook(list, Math.max(0, list.indexOf(card._hit)), card.parentElement);
}

// Keys in a grid: arrows move the selection, Space or Enter opens the file.
document.addEventListener("keydown", (e) => {
  if (!$("ql").hidden || e.target.closest?.("input, textarea, select, [contenteditable=true], dialog")) return;
  // Alt+← / Alt+→ and ⌘[ / ⌘] are back and forward (nav.js), not a move in the grid
  if (e.altKey || e.metaKey) return;
  if (e.key === "Escape") {
    const scope = document.querySelector(".tab.on [data-selscope]") || document.querySelector(".tab.on");
    if (scope?.querySelector(".hit.on")) { e.preventDefault(); clearSelection(scope); return; }
  }
  const card = e.target.closest?.(".hit") || document.querySelector(".tab.on .hit.on");
  if (!card || !card._list) return;
  if (e.key === " " || e.key === "Enter") { e.preventDefault(); e.stopImmediatePropagation(); openCard(card); return; }
  const grid = card.parentElement;
  const cards = [...grid.querySelectorAll(":scope > .hit")];
  const i = cards.indexOf(card);
  let next = null;
  if (e.key === "ArrowRight") next = cards[i + 1];
  else if (e.key === "ArrowLeft") next = cards[i - 1];
  else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    // rows differ in length: the tile straight below (or above), nearest by the middle
    const r = card.getBoundingClientRect(), mid = r.left + r.width / 2, down = e.key === "ArrowDown";
    const line = cards.filter((c) => { const q = c.getBoundingClientRect(); return down ? q.top >= r.bottom - 1 : q.bottom <= r.top + 1; });
    if (line.length) {
      const edge = down ? Math.min(...line.map((c) => c.getBoundingClientRect().top)) : Math.max(...line.map((c) => c.getBoundingClientRect().top));
      const row = line.filter((c) => Math.abs(c.getBoundingClientRect().top - edge) < 2);
      next = row.reduce((b, c) => { const q = c.getBoundingClientRect(), d = Math.abs(q.left + q.width / 2 - mid); return !b || d < b.d ? { c, d } : b; }, null)?.c;
    }
  } else return;
  if (next) { e.preventDefault(); selectCard(next, e.shiftKey ? { shiftKey: true } : null); next.scrollIntoView({ block: "nearest" }); }
});

// Selecting with a frame, as in Explorer, Finder or Google Photos: press the left button on an empty place
// of a grid (or on a tile) and drag; every tile the frame touches is selected. Ctrl/⌘ while dragging adds
// or takes away the tiles under the frame, Shift adds them to what was already selected. Near the top or
// bottom edge the list scrolls by itself. A plain click still selects one file (or, on an empty place,
// clears the selection); fields, buttons and links are left alone, so text in a field selects as before.
const MQ_START = 5, MQ_EDGE = 44;
let mq = null, mqClickOff = false;

function mqScroller(node) {
  for (let n = node; n && n !== document.body; n = n.parentElement) {
    const o = getComputedStyle(n).overflowY;
    if ((o === "auto" || o === "scroll") && n.scrollHeight > n.clientHeight) return n;
  }
  return document.scrollingElement || document.documentElement;
}

function mqView(sc) {
  if (sc === document.scrollingElement || sc === document.documentElement) return { left: 0, top: 0, right: innerWidth, bottom: innerHeight };
  return sc.getBoundingClientRect();
}

document.addEventListener("mousedown", (e) => {
  if (e.button !== 0 || e.altKey || !$("ql").hidden) return;
  const t = e.target;
  if (!(t instanceof Element)) return;
  if (t.closest("input, textarea, select, button, a, label, summary, [contenteditable=true], dialog, .selbar, .omenu, .tick")) return;
  // on the files, or anywhere else on a page that has one list of files (its margins, under its title)
  let scope = t.closest("[data-selscope]") || t.closest(".hits");
  if (!scope) {
    const lists = t.closest(".tab.on")?.querySelectorAll("[data-selscope]") || [];
    if (lists.length === 1 && !t.closest("nav, header, .search-top, #search-top, .rail")) scope = lists[0];
  }
  if (!scope || ![...scope.querySelectorAll(".hit")].some((c) => c._list)) return;
  // a press on a scroll bar scrolls, it does not select
  if (t.clientWidth && e.offsetX > t.clientWidth) return;
  const sc = mqScroller(scope);
  const mode = e.ctrlKey || e.metaKey ? "toggle" : e.shiftKey ? "add" : "new";
  mq = { scope, sc, x0: e.clientX, y0: e.clientY, sx: sc.scrollLeft, sy: sc.scrollTop, x: e.clientX, y: e.clientY,
    mode, base: new Set(scope.querySelectorAll(".hit.on")), started: false, box: null, raf: 0 };
});

function mqUpdate() {
  if (!mq?.started) return;
  const { sc } = mq;
  // where the press was, as it is on the screen now that the list may have scrolled
  const x0 = mq.x0 - (sc.scrollLeft - mq.sx), y0 = mq.y0 - (sc.scrollTop - mq.sy);
  const r = { left: Math.min(x0, mq.x), right: Math.max(x0, mq.x), top: Math.min(y0, mq.y), bottom: Math.max(y0, mq.y) };
  const v = mqView(sc);
  const l = Math.max(r.left, v.left), tp = Math.max(r.top, v.top), rt = Math.min(r.right, v.right), bt = Math.min(r.bottom, v.bottom);
  Object.assign(mq.box.style, { left: `${l}px`, top: `${tp}px`, width: `${Math.max(0, rt - l)}px`, height: `${Math.max(0, bt - tp)}px` });
  let changed = false;
  for (const c of mq.scope.querySelectorAll(".hit")) {
    if (!c._list) continue;
    const q = c.getBoundingClientRect();
    const inside = q.right >= r.left && q.left <= r.right && q.bottom >= r.top && q.top <= r.bottom && q.width > 0;
    const was = mq.base.has(c);
    const on = mq.mode === "toggle" ? was !== inside : mq.mode === "add" ? was || inside : inside;
    if (c.classList.contains("on") !== on) { c.classList.toggle("on", on); changed = true; }
    if (inside && !mq.first) mq.first = c;
  }
  if (changed) mq.scope.dispatchEvent(new CustomEvent("selchange", { bubbles: true }));
}

// near an edge of the list, it scrolls by itself while the button is held, faster the closer it gets
function mqScroll() {
  if (!mq?.started) return;
  const v = mqView(mq.sc);
  let dy = 0;
  if (mq.y < v.top + MQ_EDGE) dy = -Math.ceil(Math.min(MQ_EDGE, v.top + MQ_EDGE - mq.y) / 3);
  else if (mq.y > v.bottom - MQ_EDGE) dy = Math.ceil(Math.min(MQ_EDGE, mq.y - (v.bottom - MQ_EDGE)) / 3);
  if (dy) {
    const before = mq.sc.scrollTop;
    mq.sc.scrollTop += dy;
    if (mq.sc.scrollTop !== before) mqUpdate();
  }
  mq.raf = requestAnimationFrame(mqScroll);
}

function mqEnd(cancel) {
  const m = mq;
  mq = null;
  if (!m?.started) return;
  cancelAnimationFrame(m.raf);
  m.box.remove();
  document.body.classList.remove("marqueeing");
  m.scope._marquee = false;
  if (cancel) for (const c of m.scope.querySelectorAll(".hit")) c.classList.toggle("on", m.base.has(c));
  // Shift-click after a frame goes on from the first tile the frame touched
  const first = m.first && m.first.classList.contains("on") ? m.first : m.scope.querySelector(".hit.on");
  if (first?.parentElement) { first.parentElement._anchor = first; first.focus({ preventScroll: true }); }
  m.scope.dispatchEvent(new CustomEvent("selchange", { bubbles: true }));
  // the click that ends the drag neither selects the tile under it nor clears the selection
  mqClickOff = true;
  setTimeout(() => (mqClickOff = false), 0);
}

document.addEventListener("mousemove", (e) => {
  if (!mq) return;
  if (!(e.buttons & 1)) return mqEnd(false); // the button was let go outside the window
  mq.x = e.clientX;
  mq.y = e.clientY;
  if (!mq.started) {
    if (Math.hypot(mq.x - mq.x0, mq.y - mq.y0) < MQ_START) return;
    mq.started = true;
    mq.box = el("div", { class: "marquee" });
    document.body.append(mq.box);
    document.body.classList.add("marqueeing");
    mq.scope._marquee = true;
    getSelection()?.removeAllRanges();
    mq.raf = requestAnimationFrame(mqScroll);
  }
  e.preventDefault();
  mqUpdate();
});
document.addEventListener("mouseup", (e) => { if (mq && e.button === 0) mqEnd(false); });
document.addEventListener("keydown", (e) => { if (mq?.started && e.key === "Escape") { e.preventDefault(); e.stopImmediatePropagation(); mqEnd(true); } }, true);
// pictures are not dragged out of the window while a frame is drawn
document.addEventListener("dragstart", (e) => { if (mq) e.preventDefault(); });
window.addEventListener("click", (e) => { if (mqClickOff) { e.stopPropagation(); e.preventDefault(); mqClickOff = false; } }, true);
window.addEventListener("blur", () => mq && mqEnd(false));

// ---- Quick Look

const ql = { list: [], i: 0, grid: null, info: localStorage.getItem("ql-info") !== "off", seq: 0 };

function quickLook(list, i, grid) {
  ql.list = list;
  ql.grid = grid;
  $("ql").hidden = false;
  document.body.classList.add("ql-open");
  showQl(i);
}

function closeQuickLook() {
  if ($("ql").hidden) return;
  $("ql").hidden = true;
  document.body.classList.remove("ql-open");
  // stop what plays, and let go of the pictures read ahead
  $("ql-stage").replaceChildren();
  $("ql-film").replaceChildren();
  qlPics.clear();
  // the file just seen gets the keyboard in the page it was opened from, which stays where it was scrolled
  const h = ql.list[ql.i];
  let grid = ql.grid;
  if (grid && !grid.isConnected) grid = [...document.querySelectorAll(".tab.on .hit")].find((c) => c._hit?.id === h?.id)?.parentElement || null;
  const card = grid && h && [...grid.querySelectorAll(":scope > .hit")].find((c) => c._hit === h || c._hit?.id === h.id);
  if (card) { focusCard(card); card.scrollIntoView({ block: "nearest" }); }
}

// Going from the viewer to another page (a label, a folder, similar files): Back from there opens the viewer
// again on the same file, over the page it was opened from.
function leaveViewer() {
  if ($("ql").hidden) return;
  const step = typeof here === "function" ? here() : null;
  if (step) step.viewer = { list: ql.list, i: ql.i, grid: ql.grid };
  closeQuickLook();
}

// One file by its id, in the viewer (from a list, a group or the map): ← → go through `list` when given.
window.openFileView = (id, list) => {
  const l = list && list.length ? list : [{ id, name: "" }];
  quickLook(l, Math.max(0, l.findIndex((h) => h.id === id)), null);
};

// Paging through pictures (docs/decisions.md, «Paging in the viewer: one draw per file»). Done as the known
// viewers do it: PhotoSwipe keeps the next two and the previous picture loaded ahead (its `preload: [1, 2]`), and
// a picture goes on the stage only once it is decoded (img.decode(), as MDN advises), so the window never shows
// an empty or half-drawn picture and then draws it again. A picture not ready yet is stood in for by its small
// preview at the very size the picture will have (as Photos and PhotoSwipe's placeholder do), and the sharp
// picture takes its place in the same spot.
const QL_KEEP = 5; // the picture shown, the next two, the one before, and the one just left
const qlPics = new Map(); // path -> { img, done, failed, ready }, the most recently used last
function qlPicture(path) {
  let p = qlPics.get(path);
  if (p) { qlPics.delete(path); qlPics.set(path, p); return p; }
  const img = new Image();
  img.className = "ql-img";
  img.alt = "";
  img.decoding = "async";
  img.src = convertFileSrc(path);
  p = { img, done: false, failed: false };
  p.ready = img.decode().then(() => true, () => img.complete && img.naturalWidth > 0)
    .then((ok) => { p.done = ok; p.failed = !ok; return ok; });
  qlPics.set(path, p);
  for (const [k, old] of qlPics) {
    if (qlPics.size <= QL_KEEP) break;
    if (old.img.isConnected) continue;
    qlPics.delete(k);
    if (!old.done) old.img.src = ""; // a picture paged past before it loaded is not loaded on
  }
  return p;
}

// What the core says of a file, read once per change of the archive: the files around the one shown are read
// ahead, so the name, the facts and «Відомості» of the next file are there when it comes.
const qlInfos = new Map(); // id -> { gen, p }
// A file read ahead asks the core only (no check of the archive's generation after it, so reading ahead never
// makes a page behind the viewer draw itself again); the file shown asks as every read does.
function qlInfo(id, ahead) {
  const k = qlInfos.get(id);
  if (k && k.gen === knownGen && knownGen != null) return k.p;
  const p = ahead ? coreRouted("file", { id }) : invoke("file", { id });
  qlInfos.set(id, { gen: knownGen, p });
  p.catch(() => qlInfos.delete(id));
  if (qlInfos.size > 40) qlInfos.delete(qlInfos.keys().next().value);
  return p;
}

// the small preview standing in for a picture that is not decoded yet, at the size the picture will have
function standIn(h) {
  if (!h.thumb) return null;
  const img = el("img", { class: "ql-standin", src: convertFileSrc(h.thumb), alt: "" });
  const size = () => {
    const stage = $("ql-stage");
    const tw = img.naturalWidth, th = img.naturalHeight;
    if (!tw || !th) return;
    // the picture's own size (turned as the preview is), never larger than the stage
    let w = h.width || tw, ht = h.height || th;
    if ((w > ht) !== (tw > th)) [w, ht] = [ht, w];
    const k = fitScale(w, ht, stage.clientWidth, stage.clientHeight);
    img.style.width = `${Math.round(w * k)}px`;
    img.style.height = `${Math.round(ht * k)}px`;
  };
  if (img.complete) size(); else img.addEventListener("load", size, { once: true });
  return img;
}

// Put a decoded picture on the stage, in one step.
function putPicture(p) {
  p.img.style.transform = "";
  // decoded already: drawn in the same frame it is put in (WebKit would otherwise decode a large picture again
  // on the side and paint it empty first)
  p.img.decoding = "sync";
  if ($("ql-stage").firstChild !== p.img) fill($("ql-stage"), p.img);
}

// a picture on the stage: at once when it is decoded, else its stand-in now and the picture when decoded
function showPicture(p, h, seq) {
  if (p.done) return putPicture(p);
  if (p.failed) return fill($("ql-stage"), cannotShow(h));
  const s = standIn(h);
  const stand = () => { if (seq === ql.seq && !p.done && !p.failed) fill($("ql-stage"), s); };
  // the stand-in only after its own small decode, so it too is drawn once; a picture that decodes in that
  // time goes straight on the stage
  if (s) s.decode().then(stand, () => {}); else fill($("ql-stage"));
  p.ready.then((ok) => {
    if (seq !== ql.seq) return;
    if (ok) putPicture(p); else fill($("ql-stage"), cannotShow(h));
  });
}

// the files around the one shown: pictures loaded and decoded ahead, their facts read ahead
function readAhead(i, seq) {
  const way = ql.way || 1;
  for (const d of [way, 2 * way, -way]) {
    const n = ql.list[i + d];
    if (!n || seq !== ql.seq) continue;
    if (n.kind === "image" && n.path) qlPicture(n.path);
    if (n.id) qlInfo(n.id, true).catch(() => {});
  }
}

async function showQl(i) {
  if (i < 0 || i >= ql.list.length) return;
  ql.way = i < ql.i ? -1 : 1;
  ql.i = i;
  const h = ql.list[i];
  const seq = ++ql.seq;
  $("ql-name").textContent = h.name;
  $("ql-date").textContent = h.taken_at ? humanDate(h.taken_at, { time: false }) : "";
  drawFilm();
  $("ql-prev").disabled = i === 0;
  $("ql-next").disabled = i === ql.list.length - 1;
  // a picture whose place on disk the list already knows goes on the stage without waiting for the core
  let pic = h.kind === "image" && h.path ? qlPicture(h.path) : null;
  if (pic) {
    showPicture(pic, h, seq);
    pic.ready.then(() => readAhead(i, seq));
  } else fill($("ql-stage"), el("div", { class: "ql-wait" }, picture(h)));
  let f;
  try {
    f = await qlInfo(h.id);
  } catch (e) {
    if (seq === ql.seq && !pic) fill($("ql-stage"), cannotShow(h));
    return;
  }
  if (seq !== ql.seq) return;
  if (!pic && f.kind === "image" && f.path) {
    pic = qlPicture(f.path);
    showPicture(pic, { ...h, thumb: h.thumb, width: f.width, height: f.height }, seq);
    pic.ready.then(() => readAhead(i, seq));
  } else if (!pic) {
    fill($("ql-stage"), stageOf(f));
    readAhead(i, seq);
  }
  ql.file = f;
  if (!$("ql-name").textContent) $("ql-name").textContent = f.name || "";
  if (!$("ql-date").textContent && (f.taken_at || f.modified)) $("ql-date").textContent = humanDate(f.taken_at || f.modified, { time: false });
  showInfo();
  // a video whose playable copy is being made: look again every two seconds while it is still shown
  if (f.play && f.play.waiting) {
    const again = async () => {
      if (seq !== ql.seq || $("ql").hidden) return;
      let g;
      try { g = await invoke("file", { id: h.id }); } catch (e) { return; }
      if (seq !== ql.seq || $("ql").hidden) return;
      if (g.play && g.play.waiting) return setTimeout(again, 2000);
      ql.file = g;
      fill($("ql-stage"), stageOf(g));
    };
    setTimeout(again, 2000);
  }
}

// «Відомості» at the right of a file: shown or hidden with I (remembered)
function showInfo(fresh) {
  $("ql").classList.toggle("info", ql.info);
  $("ql-side").hidden = !ql.info;
  $("ql-info").classList.toggle("on", ql.info);
  if (!ql.info || !ql.file) return;
  if (!fresh) return fill($("ql-side"), fileSide(ql.file));
  // after a change in the side (a label, the date): the file read again, the side drawn where it was scrolled
  const id = ql.file.id, top = $("ql-side").scrollTop;
  invoke("file", { id }).then((f) => {
    if (!ql.file || ql.file.id !== id) return;
    ql.file = f;
    fill($("ql-side"), fileSide(f));
    $("ql-side").scrollTop = top;
  }).catch(() => {});
}

// the strip under the picture: the neighbours in the grid, as squares; a click goes there. The squares already
// there are kept (moved, not made again), so a step only moves the outline and the strip does not blink.
function drawFilm() {
  const from = Math.max(0, Math.min(ql.i - 6, ql.list.length - 13)), to = Math.min(ql.list.length, from + 13);
  const film = $("ql-film");
  if (ql.list.length < 2) return film.replaceChildren();
  const had = new Map([...film.children].map((b) => [b._h, b]));
  fill(film, ql.list.slice(from, to).map((h, k) => {
    let b = had.get(h);
    if (!b) {
      b = el("button", { class: "ql-frame", "aria-label": h.name, title: h.name }, picture(h));
      b._h = h;
      b.addEventListener("click", () => showQl(ql.list.indexOf(h)));
    }
    if (from + k === ql.i) b.setAttribute("aria-current", "true"); else b.removeAttribute("aria-current");
    return b;
  }));
}

// What a file looks like on its own: the picture, the player, or the text.
function stageOf(f) {
  const fail = () => cannotShow(f);
  if (f.kind === "image" && f.path) {
    const img = el("img", { class: "ql-img", src: convertFileSrc(f.path), alt: "" });
    img.addEventListener("error", () => img.replaceWith(fail()));
    return img;
  }
  if (f.play && f.play.path) {
    const v = el("video", { controls: "", autoplay: "", src: convertFileSrc(f.play.path) });
    v.addEventListener("error", () => v.replaceWith(fail()));
    return v;
  }
  if (f.play && f.play.waiting) return el("div", { class: "ql-msg" }, icon("film"), el("p", { text: "Готую відео до перегляду…" }));
  if (f.play && f.play.failed) return fail();
  if (f.kind === "audio" && f.path) {
    const a = el("audio", { controls: "", autoplay: "", src: convertFileSrc(f.path) });
    const box = el("div", { class: "ql-msg" }, icon("audio-lines"), a);
    a.addEventListener("error", () => box.replaceWith(fail()));
    return box;
  }
  if (f.text) return el("pre", { class: "ql-text", text: f.text.slice(0, 40000) });
  return fail(true);
}

// A file the window cannot show: its icon, and a way to open it where it can be.
function cannotShow(f, quiet) {
  const outside = (cls) => el("button", { class: cls, text: "Відкрити в іншій програмі", onclick: () => invoke("open_outside", { id: f.id }).catch((e) => toast(plain(e, "Не вдалося відкрити файл."))) });
  const text = el("p", { text: quiet ? f.name || "" : "Не вдається відтворити" });
  const actions = el("div", { class: "ql-actions" }, outside("quiet"));
  const box = el("div", { class: "ql-msg" }, icon(KIND_ICON[f.kind] || "file"), text, actions);
  // a video the window cannot play gets a copy it can once «Відео й звук» is installed: one calm line,
  // «Встановити» as the main button and the other program as a link under it; the install runs right here
  if (!quiet && f.kind === "video" && typeof featureOf === "function") {
    const offer = () => {
      const v = featureOf("video");
      if (!v || (v.state !== "available" && !installing.has("video"))) return;
      const progress = () => {
        text.textContent = `Встановлюю «${v.name}»…`;
        actions.replaceChildren(progressBar(installing.get("video")));
        actions.firstChild.dataset.install = "video";
        (featureWaiters.get("video") || featureWaiters.set("video", []).get("video")).push((ok) => {
          if (ok && !$("ql").hidden && ql.file && ql.file.id === f.id) return showQl(ql.i);
          if (!ok) draw(featureOf("video")?.error);
        });
      };
      const draw = (error) => {
        text.textContent = error || `Щоб дивитися відео тут, потрібне «${v.name}»\u00a0(~${mbText(v.mb)})`;
        actions.replaceChildren(
          el("button", { text: error ? "Спробувати ще раз" : "Встановити", onclick: () => { installFeature("video"); progress(); } }),
          outside("link"));
      };
      if (installing.has("video")) progress(); else draw();
    };
    if (features.length) offer(); else loadFeatures().then(offer);
  }
  return box;
}

// «Що на фото»: the model's words with the labels it named as chips. The words come as Markdown or wiki links
// ([Шрайк](/label/…), [[Шрайк|Shrike]]); no bracket or address is ever shown.
function describedText(text) {
  const out = [];
  const re = /\[\[([^\]|]+)(?:\|([^\]]+))?\]\]|\[([^\]]*)\]\(([^)]*)\)/g;
  let at = 0, m;
  const plainText = (t) => t.replace(/[[\]]/g, "");
  while ((m = re.exec(text))) {
    if (m.index > at) out.push(plainText(text.slice(at, m.index)));
    const name = (m[3] ?? m[2] ?? m[1] ?? "").trim();
    const id = m[4] && /^\/?label\//.test(m[4]) ? m[4].replace(/^\/?label\//, "") : null;
    if (name) out.push(el(id ? "a" : "span", { class: "label inline", text: "#" + name, onclick: id ? () => { leaveViewer(); window.openLabel(id, { tab: currentTab() }); } : null }));
    at = re.lastIndex;
  }
  if (at < text.length) out.push(plainText(text.slice(at)));
  return out;
}

// The viewer's side: everything known of the file and what can be done with it, for every kind of file.
// (It is also what the old page «Усе про файл» showed: there is one place to look at a file now.)
function fileSide(f) {
  const id = f.id;
  const rows = [];
  const day = (ql.file === f && ql.list[ql.i] && ql.list[ql.i].taken_at) || f.taken_at || f.modified;
  const dateDd = el("dd", { text: day ? humanDate(day, { time: false }) : "невідома" });
  rows.push([el("dt", { text: "Дата" }), dateDd]);
  if (f.width) rows.push([el("dt", { text: "Пікселів" }), el("dd", { text: `${f.width} × ${f.height}` })]);
  rows.push([el("dt", { text: "Розмір" }), el("dd", { text: bytesText(f.size) })]);
  const extra = el("div", { class: "side-extra" });
  const where = f.place != null ? (f.place ? f.place.split(/[\\/]/).filter(Boolean).join(" › ") : "Архів") : null;
  if (where && /^\.trash(\/|$)/.test(f.place || "")) rows.push([el("dt", { text: "Папка" }), el("dd", {}, el("a", { text: "Кошик", onclick: () => { leaveViewer(); goTo("trash"); } }))]);
  else if (where) rows.push([el("dt", { text: "Папка" }), el("dd", {}, el("a", { text: where, title: "Відкрити папку", onclick: () => { leaveViewer(); openFolder(f.place || ""); } }))]);

  // the labels: name chips, × takes one off, a doubtful one asks «так / ні»; «+ Мітка» is the same picker as
  // in the selection bar
  const labs = el("div", { class: "chips labs" }, f.labels.map((l) => el("span", { class: "label", text: "#" + l.name })));
  const line = el("p", { class: "muted small side-line" });
  const again = () => { if (ql.file && ql.file.id === id) showInfo(true); loadSlices(); };
  const picker = labelPicker([id], (name) => act("mark", { files: [id], name, sign: 1 })
    .then(() => { toast(`Мітку «${name}» поставлено`); again(); })
    .catch((e) => toast(plain(e))), { text: "Мітка", icon: "plus", btnClass: "label add", cls: "side-pick", skip: f.labels.map((l) => l.name) });

  const body = [
    el("div", { class: "about-ttl" }, el("span", { text: "Відомості" }),
      el("button", { class: "ql-btn", "aria-label": "Сховати відомості", onclick: () => $("ql-info").click() }, icon("x"))),
    el("dl", { class: "about" }, rows),
    extra,
    el("p", { class: "about-head", text: "Мітки" }),
    el("div", { class: "side-labels" }, labs, picker),
    line,
    f.description ? [el("p", { class: "about-head", text: "Що на фото" }), el("p", { class: "about-text" }, describedText(String(f.description)))] : null,
    f.ocr ? [el("p", { class: "about-head", text: "Текст на фото" }), el("p", { class: "about-text", text: String(f.ocr).slice(0, 4000) })] : null,
    speechBlock(f.speech, $("ql-stage").querySelector("video, audio")),
  ];
  const near = el("div", { class: "side-near" });
  const actions = el("div", { class: "side-actions" });
  body.push(near, actions);

  // what the page «Усе про файл» added: the date's doubt and «Змінити дату…», label doubts, what is near,
  // «Знайти схожі», the bin. It comes a moment later; the side never waits for it.
  page("file_card", { id }).then((c) => {
    if (!ql.file || ql.file.id !== id) return;
    const facts = [c.duration ? ["Тривалість", clock(c.duration)] : null, c.pages ? ["Сторінок", String(c.pages)] : null].filter(Boolean);
    if (facts.length) body[1].append(...facts.map(([k, v]) => [el("dt", { text: k }), el("dd", { text: v })]).flat());
    // the date: the user's own above what the file says
    const dt = el("input", { type: "datetime-local", value: (c.taken_at || "").slice(0, 16) });
    const setDate = (use, date = "") => act("set_date", { id, use, date })
      .then(() => { toast("Дату змінено"); again(); }).catch((e) => toast(plain(e)));
    const dateBox = el("div", { class: "date-edit", hidden: "" },
      c.date_options.map((o) => el("button", { class: "quiet", text: `${o.label}: ${humanDate(o.date)}`, onclick: () => setDate(o.use) })),
      el("div", { class: "row" }, dt, el("button", { text: "Зберегти", onclick: () => dt.value && setDate("custom", dt.value) }),
        el("button", { class: "quiet", text: "Скасувати", onclick: () => { dateBox.hidden = true; } })),
      c.date_user ? el("button", { class: "quiet", text: "Як було", onclick: () => setDate("clear") }) : null);
    dateDd.append(" ", el("a", { class: "more-link", text: "Змінити", onclick: () => { dateBox.hidden = !dateBox.hidden; } }));
    fill(extra, c.date_doubt ? el("p", { class: "warn small", text: c.date_doubt }) : null, dateBox);

    // the file's labels with their doubts: «так» keeps a label, × takes it off (the toast puts it back)
    const seen = new Set();
    const mine = c.branches.flatMap((b) => b.labels)
      .filter((l) => l.kind !== "facet" && l.kind !== "date" && !seen.has(l.id) && seen.add(l.id))
      .sort((a, b) => a.shown.localeCompare(b.shown, "uk"));
    picker.skip = mine.map((l) => l.shown);
    fill(labs, mine.map((l) => {
      const ask = l.ctl === "ask" || l.ctl === "old";
      const chip = el("span", { class: "label" + (ask ? " unsure" : ""), title: ask ? (l.ctl === "old" ? "Звідки ця мітка, невідомо" : l.doubts.join("; ")) : "" },
        el("a", { text: "#" + l.shown, title: "Сторінка мітки", onclick: () => { leaveViewer(); window.openLabel(l.id, { tab: currentTab() }); } }),
        ask ? el("button", { class: "x yes", title: "Так, мітка правильна", "aria-label": `Так, «${l.shown}» правильна`, onclick: () => act("mark", { files: [id], label: l.id, sign: 1, review: l.ctl === "old" })
          .then(again).catch((e) => toast(plain(e))) }, icon("check")) : null,
        l.ctl === "drop" || ask ? el("button", { class: "x", title: "Прибрати з цього файлу", "aria-label": `Прибрати «${l.shown}»`, onclick: () => act("drop", { files: [id], label: l.id })
          .then((r) => {
            const undo = el("button", { class: "quiet", onclick: () => { $("toast").hidden = true; act("undrop", { file: id, label: r.label, was: r.was }).then(again).catch((e) => toast(plain(e))); } }, icon("undo-2"), "Повернути");
            toast(`Мітку «${l.shown}» прибрано`, undo);
            again();
          }).catch((e) => toast(plain(e))) }, icon("x")) : null);
      return chip;
    }));
    // what is near: the same event, the same letter, the same labels; a press opens the file here
    fill(near, c.near.map((n) => {
      // «Поруч у часі», then how many files in words, not a bare number
      const d = el("details", { class: "near" }, el("summary", {}, n.title, " ", el("span", { class: "muted small", text: filesText(n.files.length) })),
        el("div", { class: "near-strip" }, n.files.slice(0, 30).map((h, k) => el("button", { class: "ql-frame", title: h.name, "aria-label": h.name,
          onclick: () => quickLook(n.files, k, null) }, picture(h)))));
      d.open = n.open && n.files.length <= 12;
      return d;
    }));
    const outside = el("button", { class: "quiet", onclick: () => invoke("open_outside", { id }).catch((e) => toast(plain(e, "Не вдалося відкрити файл."))) }, icon("external-link"), "Відкрити в іншій програмі");
    const similar = c.similar ? el("button", { class: "quiet", onclick: () => { leaveViewer(); openView((v) => showSimilar(v, id), { tab: currentTab() }); } }, icon("images"), "Знайти схожі") : null;
    const bin = c.gone ? el("span", { class: "muted small", text: "Цього файлу вже немає: його стерто з кошика або з теки." })
      : c.trashed_at ? el("button", { class: "quiet", onclick: () => act("restore", { files: [id] }).then(() => { toast("Файл повернуто на місце"); again(); afterTrash(); }).catch((e) => toast(plain(e))) }, icon("undo-2"), "Відновити")
      : el("button", { class: "quiet danger", onclick: () => trashFromViewer(id) }, icon("trash-2"), "У кошик");
    const again2 = f.apart ? el("button", { class: "quiet", onclick: () => act("dups_again", { file: id })
      .then(() => { loadSideCounts(); toast("Готово. Якщо в цього файлу є дублі, вони вже в «Дублікатах»."); again(); })
      .catch((e) => toast(plain(e))) }, icon("copy"), "Знову шукати дублі") : null;
    fill(actions, similar, outside, again2, bin);
  }).catch(() => {});
  return body;
}

// «У кошик» in the viewer: the file goes, the viewer shows the next one, the toast brings it back.
async function trashFromViewer(id) {
  try { await act("trash", { files: [id], how: "button" }); } catch (e) { return toast(plain(e)); }
  const i = ql.list.findIndex((h) => h.id === id);
  const gone = ql.list[i];
  ql.list = ql.list.filter((h) => h.id !== id);
  ql.grid?.querySelectorAll(":scope > .hit").forEach((c) => { if (c._hit === gone) c.remove(); });
  const undo = el("button", { class: "quiet", onclick: async () => {
    $("toast").hidden = true;
    try { await act("restore", { files: [id] }); } catch (e) { return toast(plain(e)); }
    afterTrash();
  } }, icon("undo-2"), "Повернути");
  toast("Файл у кошику", undo);
  afterTrash();
  if (!ql.list.length) return closeQuickLook();
  showQl(Math.min(i, ql.list.length - 1));
}

$("ql-close").addEventListener("click", closeQuickLook);
$("ql-prev").addEventListener("click", () => showQl(ql.i - 1));
$("ql-next").addEventListener("click", () => showQl(ql.i + 1));
$("ql-info").addEventListener("click", () => {
  ql.info = !ql.info;
  try { localStorage.setItem("ql-info", ql.info ? "on" : "off"); } catch (e) { /* this run only */ }
  showInfo();
});
document.addEventListener("keydown", (e) => {
  if ($("ql").hidden || e.target.closest?.("input, textarea")) return;
  // Alt+← / Alt+→: back (closes the file) and forward, as everywhere (nav.js)
  if (e.altKey || e.metaKey) return;
  if (e.key === "Escape" || e.key === " ") { e.preventDefault(); closeQuickLook(); }
  else if (e.key === "ArrowLeft") { e.preventDefault(); showQl(ql.i - 1); }
  else if (e.key === "ArrowRight") { e.preventDefault(); showQl(ql.i + 1); }
  else if (e.key === "i" || e.key === "ш") $("ql-info").click();
});

function speechBlock(s, media) {
  if (!s || !s.segments || !s.segments.length) return null;
  const speakers = s.speakers || [];
  const seek = (t) => {
    if (media) {
      media.currentTime = t;
      media.play();
    }
  };
  const paras = (s.paragraphs && s.paragraphs.length ? s.paragraphs : [s.segments.map((_, i) => i)]).map((idx) => {
    const first = s.segments[idx[0]];
    const who = speakers.length > 1 && first.speaker != null ? speakers[first.speaker]?.label : null;
    return el("div", { class: "para" },
      who ? el("span", { class: "who", text: who }) : null,
      idx.map((i) => {
        const seg = s.segments[i];
        return [el("a", { class: "time", onclick: () => seek(seg.start), text: clock(seg.start) }), seg.text, " "];
      }));
  });
  return el("div", {}, el("p", { class: "about-head", text: "Сказане" }), paras);
}

// ---------------------------------------------------------------- slices: the label filter

// The filter is one formula field: labels as chips, «і», «або», «не» and brackets as their own chips.
// A token is {t: "label", id, name, hint} | {t: "op", v: "і"|"або"|"не"} | {t: "paren", v: "("|")"}
// | {t: "text", v} (words inside files) | {t: "unknown", v} (no label has this name; kept as typed).
// Order: «не» binds first, then «і», then «або»; two labels side by side mean «і».
// Labels have no types, so none is shown; `hint` tells same-name labels apart.
let toks = [];
let openSlice = null; // {file, name} of the slice shown, when one is open
let complex = null; // a saved filter the field cannot show (a type, date or place inside brackets): run as it is
let runSeq = 0;
let runTimer = null;
let hintTimer = null;
let ffItems = []; // the list under the field: {sec} headings and {tok, note} choices
let ffHl = -1; // the highlighted choice
let ffAsk = null; // the label search running for the text typed, if any

function later(fn, ms, timer) {
  clearTimeout(timer);
  return setTimeout(fn, ms);
}

function sliceError(e) {
  $("slice-error").textContent = e ? plain(e) : "";
  $("slice-error").hidden = !e;
}

const OPS = [["і", "обидві умови"], ["або", "хоча б одна"], ["не", "виключити"], ["(", "відкрити дужку"], [")", "закрити дужку"]];
const isTerm = (tk) => tk.t === "label" || tk.t === "text" || tk.t === "unknown";
const tokText = (tk) => (tk.t === "label" ? (tk.hint ? `${tk.name} (${tk.hint})` : tk.name) : tk.v);

// Read the tokens into a tree, or say what is wrong in a few words.
function parseToks() {
  const sq = [];
  for (const tk of toks) {
    const prev = sq[sq.length - 1];
    const starts = isTerm(tk) || tk.v === "(" || tk.v === "не";
    if (prev && starts && (isTerm(prev) || prev.v === ")")) sq.push({ t: "op", v: "і" });
    sq.push(tk);
  }
  let p = 0, err = "";
  const orE = () => {
    let n = andE();
    while (sq[p] && sq[p].t === "op" && sq[p].v === "або") { p++; n = { o: "або", a: n, b: andE() }; }
    return n;
  };
  const andE = () => {
    let n = notE();
    while (sq[p] && sq[p].t === "op" && sq[p].v === "і") { p++; n = { o: "і", a: n, b: notE() }; }
    return n;
  };
  const notE = () => {
    if (sq[p] && sq[p].t === "op" && sq[p].v === "не") { p++; return { o: "не", a: notE() }; }
    return atom();
  };
  const atom = () => {
    const tk = sq[p];
    if (!tk) { err = err || "Формула обірвалась: наприкінці бракує мітки."; return null; }
    if (tk.v === "(") {
      p++;
      const n = orE();
      if (sq[p] && sq[p].v === ")") p++;
      else err = err || "Бракує закривної дужки.";
      return n;
    }
    if (isTerm(tk)) { p++; return { leaf: tk }; }
    err = err || `Тут очікується мітка, а стоїть «${tk.v}».`;
    p++;
    return null;
  };
  const tree = sq.length ? orE() : null;
  if (!err && p < sq.length) err = `Зайва «${sq[p].v}».`;
  return { tree, err };
}

// The tree as the core's condition: «і» → all, «або» → any, «не» → not.
function condOf(n) {
  if (n.leaf) {
    const tk = n.leaf;
    if (tk.t === "label") return { label: tk.name, id: tk.id };
    return tk.t === "text" ? { text: tk.v } : { unknown: tk.v };
  }
  if (n.o === "не") return { not: condOf(n.a) };
  const key = n.o === "і" ? "all" : "any";
  const parts = [];
  const flat = (m) => (m.o === n.o ? (flat(m.a), flat(m.b)) : parts.push(condOf(m)));
  flat(n);
  return { [key]: parts };
}

// A saved condition back into tokens, with brackets only where the order needs them.
function toksOf(c, need) {
  const prec = c.any ? 1 : c.all ? 2 : 3;
  let out;
  if (c.all || c.any) {
    const list = c.all || c.any;
    const op = c.all ? "і" : "або";
    out = [];
    list.forEach((x, i) => {
      if (i) out.push({ t: "op", v: op });
      out.push(...toksOf(x, prec + (x.all || x.any ? 1 : 0)));
    });
  } else if (c.not) {
    out = [{ t: "op", v: "не" }, ...toksOf(c.not, 3)];
  } else if (c.text) out = [{ t: "text", v: c.text }];
  else if (c.unknown) out = [{ t: "unknown", v: c.unknown }];
  else if (c.label || c.person || c.place) out = [{ t: "label", id: c.id, name: c.label || c.person || c.place }];
  else throw new Error("extra");
  return prec < need && out.length > 1 ? [{ t: "paren", v: "(" }, ...out, { t: "paren", v: ")" }] : out;
}

// The query the core runs and a slice keeps: the formula and, beside it, the type and the dates. A slice
// saved by an older window may also hold a point on the map or «with proposals»: those are kept as they
// were (not shown), so saving the slice again does not lose them.
let keptNear = null;
let keptProposals = false;
const KIND_CHIPS = [["Фото", ["image"]], ["Відео", ["video"]], ["Звук", ["audio"]], ["Документи", ["document"]], ["Інше", ["archive", "other"]]];

const iso = (d) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;

// «Цей місяць», «Цей рік», «Минулий рік» → the two ends in the form the core reads.
function datesOf(when) {
  const now = new Date();
  const y = now.getFullYear();
  if (when === "month") return { from: `${y}-${String(now.getMonth() + 1).padStart(2, "0")}`, to: null };
  if (when === "year") return { from: String(y), to: null };
  if (when === "lastyear") return { from: String(y - 1), to: String(y - 1) };
  if (when === "pick") {
    const from = $("date-from").value, to = $("date-to").value;
    return from || to ? { from: from || null, to: to || null } : null;
  }
  return null;
}

function buildQuery() {
  const proposals = keptProposals;
  const sort = $("sort").value;
  if (complex) return { filter: complex, proposals, sort };
  const all = [];
  const { tree, err } = parseToks();
  if (tree && !err) all.push(condOf(tree));
  const kinds = [...document.querySelectorAll("#kinds .kind-chip.on")].flatMap((b) => b.dataset.kinds.split(","));
  if (kinds.length) all.push({ kind: kinds });
  const date = datesOf($("date-when").value);
  if (date) all.push({ date });
  if (keptNear) all.push({ near: keptNear });
  return { filter: all.length === 1 ? all[0] : { all }, proposals, sort };
}

function resetFilter() {
  toks = [];
  complex = null;
  keptNear = null;
  keptProposals = false;
  document.querySelectorAll("#kinds .kind-chip").forEach((b) => b.classList.remove("on"));
  $("date-when").value = "";
  $("date-pick").hidden = true;
  for (const id of ["date-from", "date-to", "ff-input"]) $(id).value = "";
  $("sort").value = "newest";
  closeList();
  markFilters();
}

// A saved date back in the menu: the words when it is one of them, the two days otherwise.
function showDate(d) {
  const now = new Date(), y = now.getFullYear();
  const month = `${y}-${String(now.getMonth() + 1).padStart(2, "0")}`;
  let when = "pick";
  if (d.from === month && !d.to) when = "month";
  else if (d.from === String(y) && !d.to) when = "year";
  else if (d.from === String(y - 1) && d.to === String(y - 1)) when = "lastyear";
  $("date-when").value = when;
  $("date-pick").hidden = when !== "pick";
  if (when === "pick") {
    const day = (v, end) => {
      if (!v) return "";
      const s = String(v);
      if (/^\d{4}$/.test(s)) return end ? `${s}-12-31` : `${s}-01-01`;
      if (/^\d{4}-\d{2}$/.test(s)) return end ? iso(new Date(+s.slice(0, 4), +s.slice(5, 7), 0)) : `${s}-01`;
      return s.slice(0, 10);
    };
    $("date-from").value = day(d.from, false);
    $("date-to").value = day(d.to, true);
  }
}

// Put a saved query back into the field and the fields beside it.
function fromQuery(q) {
  resetFilter();
  keptProposals = !!q.proposals;
  $("sort").value = q.sort === "oldest" ? "oldest" : "newest";
  const f = q.filter || { all: [] };
  const top = f.all ? f.all : [f];
  const rest = [];
  for (const c of top) {
    if (c && c.kind) document.querySelectorAll("#kinds .kind-chip").forEach((b) => b.classList.toggle("on", b.dataset.kinds.split(",").some((k) => c.kind.includes(k))));
    else if (c && c.date) showDate(c.date);
    else if (c && c.near) keptNear = c.near;
    else if (c) rest.push(c);
  }
  try {
    toks = rest.length ? toksOf(rest.length === 1 ? rest[0] : { all: rest }, 0) : [];
  } catch (e) {
    resetFilter();
    complex = q.filter;
    keptProposals = !!q.proposals;
    $("sort").value = q.sort === "oldest" ? "oldest" : "newest";
  }
  markFilters();
  render();
}

// ---- the field

function render() {
  const ff = $("ff");
  ff.querySelectorAll(".tok, .ff-mark").forEach((c) => c.remove());
  toks.forEach((tk, i) => ff.insertBefore(tokEl(tk, i), $("ff-input")));
  markChips();
  drawSaveButton();
  syncPop();
  const warn = $("ff-warn");
  if (complex) {
    warn.textContent = "Цей зріз складніший, ніж показує поле, тому він працює як є.";
    return;
  }
  const { err } = parseToks();
  const unknown = toks.filter((t) => t.t === "unknown").map((t) => `«${t.v}»`);
  warn.textContent = err || (unknown.length
    ? `${unknown.length > 1 ? "Міток" : "Мітки"} ${unknown.join(", ")} немає.`
    : "");
}

function tokEl(tk, i) {
  // a label reads as «#Море» everywhere (the chip row, the field, the selection bar, the viewer)
  const s = el("span", { class: `tok ${tk.t}`, text: (tk.t === "label" ? "#" : "") + tokText(tk) });
  s.dataset.i = i;
  if (tk.t === "op" && tk.v !== "не") s.title = "Клацни, щоб змінити на «" + (tk.v === "і" ? "або" : "і") + "»";
  if (tk.t === "unknown") s.title = "Такої мітки немає";
  if (tk.t === "text") s.title = "Слово всередині файлів";
  s.append(el("span", { class: "x", "aria-label": "Прибрати", title: "Прибрати" }, icon("x")));
  if (tk.t === "label" && tk.id) s.addEventListener("contextmenu", (e) => labelMenu(e, tk.id));
  return s;
}

// Take a chip out of the formula with the «і», «або» or «не» that joined it, so what is left still reads.
function removeTok(i) {
  if (i < 0 || i >= toks.length) return;
  let from = i, to = i + 1;
  while (from > 0 && toks[from - 1].t === "op" && toks[from - 1].v === "не") from--;
  if (from > 0 && toks[from - 1].t === "op") from--;
  else if (toks[to] && toks[to].t === "op" && toks[to].v !== "не") to++;
  toks.splice(from, to - from);
}

// Right click on a label chip: its page (aliases, settings) is one step away; the chip itself only filters.
function labelMenu(e, id) {
  e.preventDefault();
  popMenu(e.clientX, e.clientY, [["Відкрити сторінку мітки", () => window.openLabel?.(id, { tab: "search" })]]);
}

// A small menu at the pointer, like a right-click menu: `items` are [text, action, {danger}].
function popMenu(x, y, items) {
  document.querySelector(".omenu-list.pop")?.remove();
  const list = el("div", { class: "omenu-list pop", role: "menu" });
  const close = () => { list.remove(); document.removeEventListener("pointerdown", away, true); document.removeEventListener("keydown", esc, true); };
  const away = (ev) => { if (!list.contains(ev.target)) close(); };
  const esc = (ev) => { if (ev.key === "Escape") { ev.stopPropagation(); close(); } };
  for (const [text, run, opt] of items.filter(Boolean)) {
    list.append(el("button", { role: "menuitem", class: opt?.danger ? "danger" : "", text, onclick: () => { close(); run(); } }));
  }
  document.body.append(list);
  const r = list.getBoundingClientRect();
  list.style.left = `${Math.min(x, innerWidth - r.width - 8)}px`;
  list.style.top = `${Math.min(y, innerHeight - r.height - 8)}px`;
  setTimeout(() => { document.addEventListener("pointerdown", away, true); document.addEventListener("keydown", esc, true); });
  list.querySelector("button")?.focus();
}

function changed() {
  render();
  runTimer = later(runFilter, 200, runTimer);
}

function tokClick(i, target) {
  const tk = toks[i];
  if (target.closest(".x")) { removeTok(i); return changed(); }
  if (tk.t === "op" && tk.v !== "не") { tk.v = tk.v === "і" ? "або" : "і"; return changed(); }
}

// ---- the list under the field

function closeList() {
  ffItems = [];
  ffHl = -1;
  $("ff-list").replaceChildren();
  syncPop();
}

// The drop-down under the focused field: the choices for what is typed, and «Умови» beside them.
// It shows while the field has focus and there is something to offer; the grid behind it dims.
function syncPop() {
  const focused = document.activeElement === $("ff-input");
  const show = focused && (ffItems.length > 0 || toks.some(isTerm));
  $("ff-pop").hidden = !show;
  $("ff-pop").classList.toggle("nolist", !ffItems.length);
  $("search-dim").hidden = !show;
  $("ff").classList.toggle("open", show);
}
$("ff-pop").addEventListener("mousedown", (e) => e.preventDefault());
$("search-dim").addEventListener("mousedown", (e) => { e.preventDefault(); $("ff-input").blur(); });

// The choices for the text typed. The first row searches for the text itself (what Enter does); labels
// with files come next. Nothing is chosen until the user
// moves to it with the arrows or clicks it.
function listFor(text, labels) {
  const q = text.trim().replace(/^#/, "");
  const ql = q.toLowerCase();
  const items = [{ tok: { t: "text", v: q }, search: true }];
  const found = (labels || []).filter((h) => !h.folder);
  // only labels the user has: an unanswered proposal is a finding, not a label to search by
  const real = found.filter((h) => h.files > 0);
  const lab = (h) => ({ tok: { t: "label", id: h.id, name: h.name, hint: h.hint }, note: filesText(h.files) });
  if (real.length) items.push({ sec: "Мітки" }, ...real.map(lab));
  // «і», «або», «не» once there is something to join them to
  const ops = toks.some(isTerm) ? OPS.filter(([v]) => v === ql) : [];
  if (ops.length) items.push({ sec: "Умова" }, ...ops.map(([v, note]) => ({ tok: { t: v === "(" || v === ")" ? "paren" : "op", v }, note })));
  return items;
}

function drawList() {
  const box = $("ff-list");
  if (!ffItems.length) return closeList();
  box.replaceChildren(...ffItems.map((x, i) => {
    if (x.sec) return el("div", { class: "sec", text: x.sec });
    const row = x.search
      ? el("div", { class: "it search" + (i === ffHl ? " hl" : "") }, icon("search"), el("span", { text: `Шукати «${x.tok.v}» у назвах і тексті` }))
      : x.tok.t === "label"
        // a label in the list is a plain row: its dot, «#Name», how many files; chips live in the field only
        ? el("div", { class: "it lab-row" + (i === ffHl ? " hl" : "") },
          el("span", { class: "dot" }), el("span", { class: "lname", text: `#${tokText(x.tok)}` }), el("span", { class: "n", text: x.note || "" }))
        : el("div", { class: "it" + (i === ffHl ? " hl" : "") },
          el("span", { class: `tok ${x.tok.t}`, text: tokText(x.tok) }),
          el("span", { class: "n", text: x.note || "" }));
    row.addEventListener("mousedown", (e) => { e.preventDefault(); accept(i); });
    row.addEventListener("mousemove", () => { if (ffHl !== i) { ffHl = i; drawList(); } });
    return row;
  }));
  syncPop();
  const hl = box.querySelector(".hl");
  if (hl) hl.scrollIntoView({ block: "nearest" });
}

const firstChoice = () => ffItems.findIndex((x) => !x.sec);

async function suggest() {
  const text = $("ff-input").value;
  if (!text.trim()) return closeList();
  // the search row shows at once; labels join when the core answers
  const kept = ffHl >= 0 && ffItems[ffHl] ? ffItems[ffHl].tok : null;
  ffItems = listFor(text, ffLabels.text === text ? ffLabels.list : null);
  ffHl = firstChoice();
  drawList();
  const ask = invoke("label_suggest", { text: text.trim().replace(/^#/, ""), limit: 8 }).catch(() => []);
  ffAsk = ask;
  const labels = await ask;
  if (ffAsk !== ask || $("ff-input").value !== text) return;
  ffAsk = null;
  ffLabels = { text, list: labels };
  ffItems = listFor(text, labels);
  ffHl = kept ? ffItems.findIndex((x) => x.tok && x.tok.t === kept.t && (x.tok.id || x.tok.v) === (kept.id || kept.v)) : -1;
  if (ffHl < 0) ffHl = firstChoice();
  drawList();
}
let ffLabels = { text: "", list: [] };

async function accept(i) {
  const x = ffItems[i];
  if (!x || x.sec) return;
  toks.push({ ...x.tok });
  if (x.tok.t === "label") bump(`l:${x.tok.id}`);
  $("ff-input").value = "";
  $("ff-input").placeholder = "Шукати";
  closeList();
  complex = null;
  changed();
  $("ff-input").focus();
}

function moveHl(d) {
  if (!ffItems.length) return;
  let i = ffHl < 0 && d < 0 ? 0 : ffHl;
  do { i = (i + d + ffItems.length) % ffItems.length; } while (ffItems[i].sec);
  ffHl = i;
  drawList();
}

$("ff-input").addEventListener("input", () => (hintTimer = later(suggest, 120, hintTimer)));
$("ff-input").addEventListener("focus", () => { $("ff").classList.add("focus"); syncPop(); });
$("ff-input").addEventListener("blur", () => { $("ff").classList.remove("focus"); closeList(); });
$("ff-input").addEventListener("keydown", async (e) => {
  const input = $("ff-input");
  const open = ffItems.length > 0;
  if (e.key === "ArrowDown" && open) { e.preventDefault(); moveHl(1); }
  else if (e.key === "ArrowUp" && open) { e.preventDefault(); moveHl(-1); }
  else if ((e.key === "Enter" || e.key === "Tab") && input.value.trim()) {
    // Enter searches for what is typed; a label is taken only when the user moved to it
    e.preventDefault();
    clearTimeout(hintTimer);
    if (open && ffHl >= 0) accept(ffHl);
    else {
      ffItems = listFor(input.value, null);
      accept(0);
    }
  }
  else if (e.key === "Escape") closeList();
  else if (e.key === "Backspace" && !input.value && toks.length) { toks.pop(); changed(); }
});

// ---- dragging chips: within the field to reorder, from the palette to insert; a press without a move is a click

let drag = null; // {from: index in toks | null, tok, el, ghost, x, y, moved}

function dropIndex(x, y) {
  for (const c of $("ff").querySelectorAll(".tok:not(.dragging)")) {
    const r = c.getBoundingClientRect();
    if (y < r.top) return +c.dataset.i;
    if (y <= r.bottom && x < r.left + r.width / 2) return +c.dataset.i;
  }
  return toks.length;
}

function overField(x, y) {
  const r = $("ff").getBoundingClientRect();
  return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
}

function startPress(e, from, tok, elem) {
  if (e.button !== 0) return;
  drag = { from, tok, el: elem, x: e.clientX, y: e.clientY, moved: false, ghost: null };
}

document.addEventListener("pointermove", (e) => {
  if (!drag) return;
  if (!drag.moved && Math.hypot(e.clientX - drag.x, e.clientY - drag.y) < 5) return;
  if (!drag.moved) {
    drag.moved = true;
    drag.ghost = el("span", { class: `tok ${drag.tok.t} ghost`, text: tokText(drag.tok) });
    document.body.append(drag.ghost);
    if (drag.from !== null) drag.el.classList.add("dragging");
  }
  drag.ghost.style.left = `${e.clientX + 8}px`;
  drag.ghost.style.top = `${e.clientY + 8}px`;
  const ff = $("ff");
  ff.querySelectorAll(".ff-mark").forEach((m) => m.remove());
  const over = overField(e.clientX, e.clientY);
  ff.classList.toggle("drop", over);
  if (over) {
    const i = dropIndex(e.clientX, e.clientY);
    ff.insertBefore(el("span", { class: "ff-mark" }), ff.querySelector(`.tok[data-i="${i}"]:not(.dragging)`) || $("ff-input"));
  }
});

document.addEventListener("pointerup", (e) => {
  if (!drag) return;
  const d = drag;
  drag = null;
  $("ff").classList.remove("drop");
  if (d.ghost) d.ghost.remove();
  if (!d.moved) {
    if (d.from === null) { toks.push({ ...d.tok }); complex = null; changed(); $("ff-input").focus(); }
    else tokClick(d.from, e.target);
    return;
  }
  if (!overField(e.clientX, e.clientY)) return render();
  let i = dropIndex(e.clientX, e.clientY);
  if (d.from === null) toks.splice(i, 0, { ...d.tok });
  else {
    const [t] = toks.splice(d.from, 1);
    if (d.from < i) i--;
    toks.splice(i, 0, t);
  }
  complex = null;
  changed();
});

$("ff").addEventListener("pointerdown", (e) => {
  const c = e.target.closest(".tok");
  if (!c || !c.dataset.i) return;
  e.preventDefault();
  startPress(e, +c.dataset.i, toks[+c.dataset.i], c);
});
$("ff").addEventListener("click", (e) => { if (!e.target.closest(".tok, details, select")) $("ff-input").focus(); });
document.querySelectorAll("#ff-pal .tok[data-t]").forEach((p) =>
  p.addEventListener("pointerdown", (e) => { e.preventDefault(); startPress(e, null, { t: p.dataset.t, v: p.dataset.v }, p); }));

const plural = (n, one, few, many) => {
  const m10 = n % 10, m100 = n % 100;
  return m10 === 1 && m100 !== 11 ? one : m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14) ? few : many;
};
const filesText = (n) => `${n} ${plural(n, "файл", "файли", "файлів")}`;
const countText = (h) => filesText(h.files) + (h.proposed ? `, ще ${h.proposed} лише в пропозиціях` : "");

let shownHits = []; // the files in the grid, in order: Quick Look goes through them

function emptyArchive(on) {
  $("drop-empty").hidden = !on;
  $("search-top").hidden = on;
  $("hits").hidden = on;
}

// `keep`: the same files shown again after a change (or on coming back): the grid stays where it was scrolled.
async function runFilter({ keep = false } = {}) {
  const seq = ++runSeq;
  if (!complex && parseToks().err) {
    // the hint under the field says what is wrong; the files wait for a whole formula
    $("slice-count").textContent = "";
    $("hits").replaceChildren();
    return;
  }
  const query = buildQuery();
  // nav.js: a new search is a step back and forth can go to
  if (typeof navSearch === "function") navSearch(query);
  const box = $("hits");
  // the same files again after a change (or on coming back): as many as were shown, in one answer, so the
  // grid is drawn again in place and keeps its place (the user, 2026-12-14)
  const same = keep && JSON.stringify(box._query) === JSON.stringify(query);
  const limit = same ? Math.min(3000, Math.max(HITS_PAGE, shownHits.length)) : HITS_PAGE;
  try {
    const r = await invoke("filter_run", { query, limit, offset: 0 });
    if (seq !== runSeq) return;
    const draw = () => {
      sliceError(null);
      const everything = !toks.length && !complex && query.filter.all && !query.filter.all.length;
      emptyArchive(everything && !r.total);
      // the count shows once something is chosen; «Усі файли» count by month in the headings
      $("slice-count").textContent = !r.total ? "Нічого не знайдено" : everything ? "" : `Знайдено ${r.total}`;
      // one label chosen: its page (other names, switches) is one visible step away
      const only = !complex && toks.length === 1 && toks[0].t === "label" && toks[0].id ? toks[0] : null;
      if (only) $("slice-count").append(el("a", { class: "label-page-link", text: `Сторінка мітки #${only.name}`,
        onclick: () => window.openLabel?.(only.id, { tab: "search" }) }));
      box.replaceChildren();
      box._lastMonth = null;
      box._months = r.months || [];
      box._query = query;
      box._total = r.total;
      shownHits = [];
      showPage(r, 0, query, seq);
      box.prepend(aura(r.files));
      drawScrub();
      box._gen = knownGen;
      box._changes = userChanges;
    };
    if (same) {
      await keepPlace(box, draw);
      markScrub();
    } else {
      draw();
      box.scrollTop = 0;
    }
  } catch (e) {
    if (seq !== runSeq) return;
    sliceError(e);
    $("slice-count").textContent = "";
    $("hits").replaceChildren();
  }
}

// One page of found files, then a button (and a scroll watcher) that asks the core for the next.
function showPage(r, offset, query, seq) {
  if (seq !== runSeq) return;
  const box = $("hits");
  box.querySelector(".more")?.remove();
  shownHits.push(...r.files);
  // a heading where the month changes, as in Photos: «Грудень» and «2026 · 7 файлів»
  const counts = new Map((box._months || []).map((x) => [x.m, x.n]));
  for (const h of r.files) {
    const m = (h.when || "").slice(0, 7);
    if (m !== box._lastMonth) {
      box.append(monthHead(m, counts.get(m)));
      box._lastMonth = m;
    }
    box.append(hitCard(h, shownHits));
  }
  box._cards = [...box.querySelectorAll(":scope > .hit")];
  justify(box);
  const next = offset + r.files.length;
  box._more = next < r.total && r.files.length ? next : null;
  if (box._more == null) return;
  let asked = false;
  const load = async () => {
    if (asked) return;
    asked = true;
    more.disabled = true;
    try {
      showPage(await invoke("filter_run", { query, limit: HITS_PAGE, offset: next }), next, query, seq);
    } catch (e) {
      more.replaceWith(el("p", { class: "error", text: plain(e) }));
    }
  };
  const more = el("button", { class: "quiet more", text: "Показати ще", onclick: load });
  more._load = load;
  box.append(more);
  new IntersectionObserver((seen, obs) => {
    if (seen.some((x) => x.isIntersecting)) { obs.disconnect(); load(); }
  }, { root: box, rootMargin: "400px" }).observe(more);
}

// Scroll the grid back to `top`, asking for the next pages while the grid is still shorter than that.
async function scrollHitsTo(top, seq = runSeq) {
  const box = $("hits");
  for (let i = 0; i < 40 && box.scrollHeight - box.clientHeight < top && box._more != null && seq === runSeq; i++) {
    const more = box.querySelector(":scope > .more");
    if (!more || !more._load) break;
    await more._load();
  }
  if (seq === runSeq) box.scrollTop = top;
}

const MONTH_NAMES = ["Січень", "Лютий", "Березень", "Квітень", "Травень", "Червень", "Липень", "Серпень", "Вересень", "Жовтень", "Листопад", "Грудень"];

function monthHead(m, n) {
  const h = el("h2", { class: "mh" });
  h.dataset.month = m;
  if (!m) return fill(h, "Без дати", n ? el("span", { text: filesText(n) }) : null), h;
  const [y, mo] = m.split("-");
  fill(h, MONTH_NAMES[+mo - 1] || m, el("span", { text: n ? `${y} · ${filesText(n)}` : y }));
  return h;
}

// The «live background» under the search: the first pictures of the grid, blurred into colour.
function aura(files) {
  const pics = files.filter((h) => h.thumb).slice(0, 6);
  return el("div", { class: "aura", "aria-hidden": "true" },
    pics.map((h) => el("img", { src: convertFileSrc(h.thumb), alt: "", decoding: "async" })));
}

// ---- grids in justified rows, as in Google Photos: each picture keeps its shape, every row fills the width,
// 3px apart; the rows of a month are chosen together so that each is near the aim height and none is left short.

const JGAP = 3;
function tileAspect(h) {
  if (h && h.width > 0 && h.height > 0) return Math.min(2.6, Math.max(0.5, h.width / h.height));
  return 1;
}

function justify(grid) {
  if (!grid || !grid.isConnected) return;
  const cs = getComputedStyle(grid);
  const W = Math.floor(grid.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight)) - 1;
  if (W <= 0) return;
  grid._w = grid.clientWidth;
  const H = Math.max(140, Math.min(260, W / 6.2));
  const place = (row, h) => {
    const ws = row.map((c) => Math.floor(c._a * h));
    if (h !== H || row._full) {
      const used = ws.slice(0, -1).reduce((a, b) => a + b, 0) + JGAP * (row.length - 1);
      ws[ws.length - 1] = W - used;
    }
    row.forEach((c, i) => { c.style.width = `${ws[i]}px`; c.style.height = `${Math.round(h)}px`; });
  };
  // the rows of one run of tiles (one month) are chosen together, as Google Photos does: every row but the
  // last fills the width at a height close to the aim; the last row may stay short, at the aim height from
  // the left, so neighbouring rows never differ much in height
  const band = Math.log(1.2);
  const flush = (tiles) => {
    const n = tiles.length;
    if (!n) return;
    const a = tiles.map((c) => (c._a = tileAspect(c._hit)));
    const best = new Array(n + 1).fill(Infinity), from = new Array(n + 1).fill(0), open = new Array(n + 1).fill(false);
    best[0] = 0;
    for (let i = 1; i <= n; i++) {
      let s = 0;
      for (let j = i - 1; j >= 0 && i - j <= 14; j--) {
        s += a[j];
        const gaps = JGAP * (i - j - 1);
        if (i === n && s * H + gaps <= W && best[j] < best[i]) { best[i] = best[j]; from[i] = j; open[i] = true; }
        const h = (W - gaps) / s;
        if (h < H * 0.5 && i - j > 1) break;
        const d = Math.abs(Math.log(h / H));
        const c = best[j] + d * d * (d > band ? 20 : 1);
        if (c < best[i]) { best[i] = c; from[i] = j; open[i] = false; }
      }
    }
    const rows = [];
    for (let i = n; i > 0; i = from[i]) { const r = tiles.slice(from[i], i); r._open = open[i]; rows.unshift(r); }
    for (const r of rows) {
      const s = r.reduce((x, c) => x + c._a, 0);
      const h = (W - JGAP * (r.length - 1)) / s;
      if (r._open || h > H * 1.5) { r._full = false; place(r, H); } else { r._full = true; place(r, h); }
    }
  };
  let run = [];
  for (const c of grid.children) {
    if (c.classList.contains("hit") && !c.classList.contains("folder")) run.push(c);
    else if (!c.classList.contains("aura") && !c.classList.contains("tick")) { flush(run); run = []; }
  }
  flush(run);
}

function relayoutGrids() {
  document.querySelectorAll(".jgrid").forEach((g) => { if (g.offsetParent) justify(g); });
  if (typeof drawScrub === "function") drawScrub();
}
// a grid is laid out again when its width changes (the window, the rail, the scroller's bar)
const jgridSeen = new ResizeObserver((all) => {
  for (const e of all) if (e.target._w !== e.target.clientWidth) justify(e.target);
  drawScrub();
});
new MutationObserver(() => document.querySelectorAll(".jgrid").forEach((g) => { if (!g._watched) { g._watched = true; jgridSeen.observe(g); } }))
  .observe(document.body, { childList: true, subtree: true });

// ---- the years at the right of «Усі файли»: a column beside the photos with a thumb; a press or a drag
// on it goes to that place in time (the files up to it are loaded first).

function scrubYears() {
  const box = $("hits"), months = box._months || [], total = box._total || 0;
  const years = [];
  let before = 0;
  for (const x of months) {
    const y = x.m ? x.m.slice(0, 4) : "";
    if (y && (!years.length || years[years.length - 1].y !== y)) years.push({ y, at: before });
    before += x.n;
  }
  return { years, total };
}

function drawScrub() {
  const sc = $("scrub");
  if (!sc) return;
  const { years, total } = scrubYears();
  const on = currentTab() === "search" && years.length > 1 && !$("hits").hidden;
  sc.hidden = !on;
  $("search").classList.toggle("has-scrub", on);
  if (!on) return;
  sc.querySelectorAll(".scrub-y").forEach((x) => x.remove());
  const top = 150, h = sc.clientHeight - top - 30;
  let last = -100;
  for (const y of years) {
    const at = top + (y.at / total) * h;
    if (at - last < 22) continue; // years too close to read are left out
    last = at;
    const t = el("button", { class: "scrub-y", text: y.y, onclick: (e) => { e.stopPropagation(); scrubTo(y.at); } });
    t.style.top = `${at}px`;
    t.dataset.y = y.y;
    sc.append(t);
  }
  markScrub();
}

// where the grid is now: the first tile in view, as a share of all the files
function markScrub() {
  const sc = $("scrub"), box = $("hits");
  if (!sc || sc.hidden || sc.classList.contains("drag")) return;
  const total = box._total || 1, top = 150, h = sc.clientHeight - top - 30;
  const y0 = box.getBoundingClientRect().top + 120;
  let i = 0, year = "";
  for (let k = 0; k < shownHits.length; k++) {
    const c = box._cards?.[k];
    if (!c) break;
    if (c.getBoundingClientRect().bottom >= y0) { i = k; year = (shownHits[k].when || "").slice(0, 4); break; }
  }
  $("scrub-thumb").style.top = `${top + (i / total) * h - 22}px`;
  sc.querySelectorAll(".scrub-y").forEach((x) => x.classList.toggle("on", x.dataset.y === year));
}

async function scrubTo(index) {
  const box = $("hits");
  // the month that holds file `index`, and how far into it the file is
  let at = 0, n = 1;
  for (const x of box._months || []) { n = x.n || 1; if (at + x.n > index) break; at += x.n; }
  const frac = Math.min(1, Math.max(0, (index - at) / n));
  // the files up to the end of that month are loaded first, so a drag can move through its rows
  while (shownHits.length < Math.min(at + n, box._total || 0) && box._more != null) {
    const more = box.querySelector(".more");
    if (!more || !more._load) break;
    const before = shownHits.length;
    await more._load();
    if (shownHits.length === before) break;
  }
  const card = box._cards?.[at];
  if (!card) return;
  let head = card.previousElementSibling;
  while (head && !head.classList.contains("mh")) head = head.previousElementSibling;
  const target = head || card;
  let end = card.nextElementSibling;
  while (end && !end.classList.contains("mh") && !end.classList.contains("more")) end = end.nextElementSibling;
  const topH = parseFloat(getComputedStyle($("search")).getPropertyValue("--top-h")) || 130;
  const y = target.offsetTop + (head ? parseFloat(getComputedStyle(head).paddingTop) : 0) - topH;
  const span = (end ? end.offsetTop : box.scrollHeight) - target.offsetTop;
  box.scrollTop = y + span * frac;
  markScrub();
}

{
  const sc = $("scrub");
  const pick = (e) => {
    const { total } = scrubYears(), top = 150, h = sc.clientHeight - top - 30;
    const f = Math.min(1, Math.max(0, (e.clientY - sc.getBoundingClientRect().top - top) / h));
    return Math.min(total - 1, Math.floor(f * total));
  };
  // like a scroll bar: a press anywhere goes there at once, a drag moves the grid as it goes, the wheel
  // over it scrolls the grid; the years beside it are only signposts
  let want = null, busy = false;
  const go = async () => {
    if (busy) return;
    busy = true;
    while (want != null) {
      const i = want;
      want = null;
      await scrubTo(i);
    }
    busy = false;
  };
  const thumbAt = (ev) => { $("scrub-thumb").style.top = `${Math.min(sc.clientHeight - 74, Math.max(128, ev.clientY - sc.getBoundingClientRect().top - 22))}px`; };
  sc.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || e.target.closest(".scrub-y")) return;
    e.preventDefault();
    sc.setPointerCapture(e.pointerId);
    sc.classList.add("drag");
    let last = -1;
    const move = (ev) => {
      thumbAt(ev);
      const i = pick(ev);
      if (i !== last) { last = i; want = i; go(); }
    };
    const up = (ev) => {
      sc.removeEventListener("pointermove", move);
      sc.removeEventListener("pointerup", up);
      sc.removeEventListener("pointercancel", up);
      sc.classList.remove("drag");
      want = pick(ev);
      go().then(markScrub);
    };
    move(e);
    sc.addEventListener("pointermove", move);
    sc.addEventListener("pointerup", up);
    sc.addEventListener("pointercancel", up);
  });
  sc.addEventListener("wheel", (e) => {
    e.preventDefault();
    $("hits").scrollTop += e.deltaMode === 1 ? e.deltaY * 33 : e.deltaY;
  }, { passive: false });
  let raf = 0;
  $("hits").addEventListener("scroll", () => { if (!raf) raf = requestAnimationFrame(() => { raf = 0; markScrub(); }); });
}

// the room the floating search takes at the top of the grid
new ResizeObserver(() => {
  const r = $("search-top").getBoundingClientRect();
  if (r.height) $("search").style.setProperty("--top-h", `${Math.round(r.height + 14 + 20)}px`);
}).observe($("search-top"));

// «Усі файли» and what a search found: the same bar as in Photos while files are selected.
{
  const hits = $("hits");
  hits.dataset.selscope = "";
  // a new label shows in the chip row at once; the grid itself is read again once the selection is let go
  const bar = selectionBar(hits, () => [], { changed: () => { loadSlices(false); runTimer = later(() => runFilter({ keep: true }), 200, runTimer); },
    marked: () => loadSlices(false) });
  hits.before(bar);
}

// Delete (on a Mac also Cmd+Backspace, as in Finder) puts the selected files in the bin; a toast offers to
// put them back. Backspace alone never does: on Windows it means «back».
// A tile that only shows where the user also added a file (its bytes are kept in another folder) stays.
async function trashSelected(scope, how) {
  let cards = [...scope.querySelectorAll(".hit.on")].filter((c) => c._hit?.id);
  // a copy or link he made goes away from this folder only; the file itself stays where it lies
  const made = cards.filter((c) => c._hit.place_kind);
  for (const c of made) {
    try { await invoke("place_remove", { place: c._hit.place }); } catch (e) { toast(plain(e)); }
  }
  if (made.length) {
    cards = cards.filter((c) => !c._hit.place_kind);
    if (!cards.length) {
      toast(made.length === 1 ? (made[0]._hit.place_kind === "link" ? "Посилання прибрано, сам файл лишився" : "Копію прибрано, сам файл лишився") : "Копії й посилання прибрано, самі файли лишилися");
      clearSelection(scope);
      afterTrash();
      return;
    }
  }
  const ids = [...new Set(cards.filter((c) => c._hit.copy_of == null).map((c) => c._hit.id))];
  if (!ids.length) {
    const c = cards[0]?._hit;
    if (c) toast(`Цей файл зберігається в «${c.copy_of ? c.copy_of.split("/").pop() : "Архів"}». Прибрати його можна там.`);
    return;
  }
  let gone;
  try {
    gone = (await act("trash", { files: ids, how })).trashed || ids;
  } catch (e) {
    return toast(plain(e));
  }
  ids.splice(0, ids.length, ...gone);
  clearSelection(scope);
  cards.filter((c) => ids.includes(c._hit.id)).forEach((c) => c.remove());
  const undo = el("button", { class: "quiet", onclick: async () => {
    $("toast").hidden = true;
    try { await act("restore", { files: ids }); } catch (e) { return toast(plain(e)); }
    afterTrash();
  } }, icon("undo-2"), "Повернути");
  toast(ids.length === 1 ? "Файл у кошику" : `${filesText(ids.length)} у кошику`, undo);
  afterTrash();
}
function afterTrash() {
  loadTree();
  loadSideCounts();
  if (currentTab() === "search") runTimer = later(() => runFilter({ keep: true }), 100, runTimer);
  if (currentTab() === "view" && folderNow != null && document.querySelector(".tab.on .folder-files")) refreshFolder();
}
document.addEventListener("keydown", (e) => {
  if (e.key !== "Delete" && !(e.key === "Backspace" && e.metaKey && /Mac/.test(navigator.platform))) return;
  if (!$("ql").hidden || e.target.closest?.("input, textarea, select, [contenteditable=true], dialog")) return;
  const tab = currentTab();
  if (tab !== "search" && tab !== "view") return;
  const scope = tab === "search" ? $("hits") : document.querySelector(".tab.on .folder-files");
  if (!scope?.querySelector(".hit.on")) return;
  e.preventDefault();
  trashSelected(scope, "key");
});

$("drop-add").addEventListener("click", () => fabActions.files());

// Labels with one name (left from the old typed labels): merged only when the user presses «Об'єднати».
async function showTwins(box, done) {
  const note = done ? [el("p", { class: "muted", text: done })] : [];
  let groups;
  try {
    groups = await invoke("label_twins");
  } catch (e) {
    console.error(e);
    return box.replaceChildren();
  }
  if (!groups.length) return box.replaceChildren(...note);
  const act = async (cmd, ids, done, name) => {
    try {
      await invoke(cmd, name ? { ids, name } : { ids });
      await keepPlace(box, () => showTwins(box, done));
      runTimer = later(() => runFilter({ keep: true }), 200, runTimer);
    } catch (e) {
      box.append(el("p", { class: "error", text: plain(e) }));
    }
  };
  box.replaceChildren(...note,
    el("h3", { text: "Мітки з однаковою назвою" }),
    // the same card as in «Знахідки»: each label's cover, the name, a short line per label, the question
    el("div", { class: "findings" }, groups.map((g) => {
      const covers = g.labels.filter((l) => l.thumb).slice(0, 2);
      const short = (l) => [l.hint, filesText(l.files), l.proposed ? `ще ${l.proposed} у пропозиціях` : ""].filter(Boolean).join(" · ");
      return el("div", { class: "finding k-twin" },
        el("div", { class: "samples n" + Math.max(1, covers.length) },
          covers.length ? covers.map((l) => el("span", {}, el("img", { src: convertFileSrc(l.thumb), alt: "", decoding: "async" })))
            : el("span", {}, icon("tag"))),
        el("div", { class: "finding-text" },
          el("h3", { text: g.name }),
          g.labels.map((l) => el("p", { class: "muted", text: short(l) })),
          el("p", { class: "finding-q", text: "Це одна мітка?" }),
          mergeRow(g.labels.map((l) => l.name), (name) => act("label_merge", g.labels.map((l) => l.id), `Злито в одну мітку «${name}».`, name),
            el("button", { class: "no", text: "Це різні", onclick: () => act("label_distinct", g.labels.map((l) => l.id), `«${g.name}»: лишаються різними, більше не пропоную.`) }))));
    })));
}

// The name field and «Злити» of a merge proposal, with the other answers beside them.
function mergeRow(names, merge, ...others) {
  const go = el("button", { class: "yes", text: "Злити", disabled: true });
  const field = mergeName(names, () => (go.disabled = !field.input.value.trim()));
  const run = () => { const n = field.input.value.trim(); if (n) { go.disabled = true; merge(n); } };
  go.onclick = (e) => { e.stopPropagation(); run(); };
  field.input.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); run(); } });
  return el("div", { class: "merge-row-ask" }, field.box, el("div", { class: "finding-actions" }, go, ...others));
}

// How often each slice is opened and each label picked, so the row above the field shows the most used.
// Kept in this window for now (not in the archive).
const USED_KEY = "skrynia.used";
let used = {};
try { used = JSON.parse(localStorage.getItem(USED_KEY)) || {}; } catch { used = {}; }
function bump(k) {
  used[k] = (used[k] || 0) + 1;
  try { localStorage.setItem(USED_KEY, JSON.stringify(used)); } catch { /* the count is only a hint */ }
}

let allSlices = [];
let allLabels = [];
const TOP_ROWS = 1;

async function loadSlices(run = true) {
  if (!$("kinds").childElementCount) {
    $("kinds").replaceChildren(...KIND_CHIPS.map(([name, kinds]) =>
      el("button", { class: "kind-chip", "data-kinds": kinds.join(","), "aria-pressed": "false", text: name,
        onclick: (e) => { const b = e.currentTarget; b.classList.toggle("on"); b.setAttribute("aria-pressed", String(b.classList.contains("on"))); markFilters(); changed(); } })));
  }
  try {
    const [list, labels] = await Promise.all([invoke("slices_list"), invoke("labels_all").catch(() => allLabels)]);
    allSlices = list;
    allLabels = labels;
    drawTop();
    if (!$("more").hidden) drawMore();
    // a slice or a label's note that could not be read: for the log, not for the person
    invoke("slices_warnings").then((w) => w.warnings.length && console.warn(w.warnings)).catch(() => {});
  } catch (e) {
    sliceError(e);
  }
  // the same files after a change keep their place; another query starts from the top (runFilter decides)
  if (run) await runFilter({ keep: true });
}

// The row above the field: «Усі файли», then the most used slices and labels, as many as fit in two lines,
// and «Ще…» at the end, which opens all of them.
function drawTop() {
  // a stable order: the saved slices first, then the labels with the most files; chips never jump around
  const labels = allLabels.filter((l) => l.files > 0)
    .sort((a, b) => b.files - a.files || a.name.localeCompare(b.name, "uk"));
  const items = [
    ...allSlices.filter((s) => !s.error).map((s) => ({ make: () => sliceChip(s) })),
    ...labels.map((l) => ({ make: () => labelPick(l) })),
  ];
  topTotal = items.length;
  $("slice-chips").replaceChildren(
    el("span", { class: "slice-chip all", role: "button", tabindex: "0", text: "Усі файли", onclick: allFiles }),
    ...items.slice(0, 40).map((x) => x.make()),
    el("span", { class: "more-chip", id: "more-chip", role: "button", tabindex: "0", text: "Ще…", onclick: toggleMore }));
  fitTop();
  markChips();
}

function fitTop() {
  const kids = [...$("slice-chips").children];
  if (!kids.length) return;
  for (const k of kids) k.hidden = false;
  if (!kids[0].offsetHeight) return; // the tab is not shown
  const more = kids[kids.length - 1];
  const limit = kids[0].offsetTop + (kids[0].offsetHeight + 6) * (TOP_ROWS - 1) + 2;
  const middle = kids.slice(1, -1);
  for (const k of middle) if (k.offsetTop > limit) k.hidden = true;
  const shown = middle.filter((k) => !k.hidden);
  while (more.offsetTop > limit && shown.length) shown.pop().hidden = true;
  // «Ще…» only when something is really left out
  more.hidden = !middle.some((k) => k.hidden) && topTotal <= middle.length;
}
let topTotal = 0;

// «Зберегти зріз» only when there is something to keep: words or labels in the field, a type or dates.
function drawSaveButton() {
  const d = document.querySelector("details.filters");
  const any = toks.some(isTerm) || !!complex || !!d?.querySelector(".kind-chip.on") || !!datesOf($("date-when").value) || !!keptNear;
  const save = $("slice-save");
  const same = openSlice && openSlice.q === JSON.stringify(buildQuery());
  if (save && $("slice-name").hidden) save.hidden = !any || !!same || inAll();
}
window.addEventListener("resize", () => (fitTimer = later(fitTop, 100, fitTimer)));
let fitTimer = null;

// A label chip above the field or in «Ще…»: a press puts the label into the formula.
function labelPick(l) {
  // how many files: a small number inside the chip, not a tooltip that would cover the buttons under the row
  const chip = el("span", {
    class: "tok label pick", role: "button", tabindex: "0", text: "#" + (l.hint ? `${l.name} (${l.hint})` : l.name),
    "aria-label": `${l.name}: ${countText(l)}`,
  }, el("span", { class: "n", text: String(l.files ?? "") }));
  if (l.twins && !l.hint) chip.title = "Є ще мітка з такою назвою";
  chip.dataset.label = l.id;
  chip.setAttribute("aria-pressed", "false");
  chip.addEventListener("click", () => addLabel(l));
  chip.addEventListener("contextmenu", (e) => labelMenu(e, l.id));
  return chip;
}

// A label chip is a switch, as a filter in Photos: the first press adds the label, the second takes it out.
function addLabel(l) {
  const at = toks.findIndex((t) => t.t === "label" && t.id === l.id);
  if (at >= 0) {
    removeTok(at);
    complex = null;
    changed();
    markChips();
    return;
  }
  toks.push({ t: "label", id: l.id, name: l.name, hint: l.hint });
  bump(`l:${l.id}`);
  complex = null;
  changed();
  markChips();
}

// «Ще…»: every slice and label in two parts, with a search of its own. Under the chips on a computer,
// a sheet from the bottom on a phone.
function toggleMore() {
  if ($("more").hidden) openMore();
  else closeMore();
}
function openMore() {
  $("more").hidden = false;
  $("more-chip")?.classList.add("on");
  $("more-q").value = "";
  drawMore();
  $("more-q").focus();
}
function closeMore() {
  $("more").hidden = true;
  $("more-chip")?.classList.remove("on");
}
function drawMore() {
  const q = $("more-q").value.trim().replace(/^#/, "");
  // any word, a part or a slip finds a label or a slice; the better hits first, then the most files
  const tier = (name) => (q ? findTier(q, name) : 0);
  const best = (...names) => Math.min(...names.filter(Boolean).map(tier).map((t) => (t < 0 ? 99 : t)));
  const slices = allSlices.filter((s) => !s.error && best(s.name) < 99)
    .sort((a, b) => best(a.name) - best(b.name));
  const labels = allLabels.filter((l) => l.files > 0 && best(l.name, l.hint) < 99)
    .sort((a, b) => best(a.name, a.hint) - best(b.name, b.hint) || b.files - a.files);
  $("more-slices").replaceChildren(...(slices.length ? slices.map(sliceChip) : [el("span", { class: "muted small", text: q ? "Немає таких зрізів" : "Зрізів ще немає" })]));
  $("more-labels").replaceChildren(...(labels.length ? labels.slice(0, 300).map(labelPick) : [el("span", { class: "muted small", text: "Немає таких міток" })]));
  if (labels.length > 300) $("more-labels").append(el("span", { class: "muted small", text: `і ще ${labels.length - 300}: уточни пошук` }));
  markChips();
}
$("more-q").addEventListener("input", drawMore);
$("more-q").addEventListener("keydown", (e) => { if (e.key === "Escape") closeMore(); });
// a press anywhere outside the panel closes it, as menus do
document.addEventListener("pointerdown", (e) => {
  if ($("more").hidden || e.target.closest("#more, #more-chip")) return;
  closeMore();
});
document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !$("more").hidden) closeMore(); });

// Light up the chip of the slice shown. The chips are not rebuilt, so a double-click still reaches the same chip.
function markChips() {
  for (const c of document.querySelectorAll("#slice-chips .tok.pick, #more .tok.pick")) {
    const on = toks.some((t) => t.t === "label" && t.id === c.dataset.label);
    c.classList.toggle("on", on);
    c.setAttribute("aria-pressed", String(on));
  }
  for (const c of document.querySelectorAll("#slice-chips .slice-chip, #more .slice-chip")) {
    c.classList.toggle("on", openSlice ? c.dataset.file === openSlice.file : !c.dataset.file && !toks.length && !complex);
  }
}

async function loadSlice(file) {
  try {
    const s = await invoke("slice_open", { file });
    openSlice = { file: s.file, name: s.name };
    bump(`s:${s.file}`);
    fromQuery(s);
    openSlice.q = JSON.stringify(buildQuery());
    drawSaveButton();
    $("slice-name").value = s.name;
    $("slice-name").hidden = true;
    markChips();
    runFilter();
    if (s.error) sliceError(s.error);
  } catch (e) {
    sliceError(e);
  }
}

// «Усі файли» when all files are already shown changes nothing: the grid keeps its place.
function showsEverything() {
  const q = buildQuery();
  return !openSlice && !toks.length && !complex && !keptNear && !!q.filter.all && !q.filter.all.length
    && q.sort === "newest" && !!$("hits").childElementCount;
}
function allFiles() {
  if (showsEverything()) { $("ff-input").value = ""; closeList(); markChips(); return; }
  openSlice = null;
  resetFilter();
  $("slice-name").value = "";
  $("slice-name").hidden = true;
  render();
  markChips();
  runFilter();
}

// A short name for a new slice from its first labels: «Шрайк», «Шрайк і ще 2». The formula is never the name.
function autoName() {
  const labels = toks.filter((t) => t.t === "label").map((t) => t.name);
  if (labels.length) return labels.length === 1 ? labels[0] : `${labels[0]} і ще ${labels.length - 1}`;
  const words = toks.filter((t) => t.t === "text" || t.t === "unknown").map((t) => t.v);
  return words.length ? words[0] : "Новий зріз";
}

async function saveSlice() {
  const name = $("slice-name").value.trim();
  if (!name) return sliceError("Дай зрізу назву.");
  // the slice shown is saved over only under its own name; any other name makes a new slice
  const over = openSlice && openSlice.name.toLowerCase() === name.toLowerCase() ? openSlice.file : null;
  try {
    const s = await invoke("slice_save", { name, query: buildQuery(), over });
    const was = openSlice;
    openSlice = { file: s.file, name: s.name, q: JSON.stringify(buildQuery()) };
    sliceError(null);
    $("slice-name").hidden = true;
    await loadSlices(false);
    drawSaveButton();
    // «Скасувати» takes the save back: a new slice goes, one saved over is as it was
    const undo = async () => {
      $("toast").hidden = true;
      try {
        if (s.before != null) {
          await invoke("slice_put_back", { file: s.file, text: s.before });
          openSlice = was;
        } else {
          await invoke("slice_delete", { file: s.file });
          openSlice = null;
        }
        await loadSlices(false);
        markChips();
        drawSaveButton();
      } catch (e) {
        sliceError(e);
      }
    };
    toast(`Зріз «${s.name}» збережено`, el("button", { class: "quiet", text: "Скасувати", onclick: undo }));
  } catch (e) {
    sliceError(e);
  }
}

// The name field shows only when saving, already filled in; a second press (or Enter) saves.
$("slice-save").addEventListener("click", () => {
  const input = $("slice-name");
  if (input.hidden) {
    input.hidden = false;
    input.value = openSlice ? openSlice.name : autoName();
    input.focus();
    input.select();
    return;
  }
  saveSlice();
});
$("slice-name").addEventListener("keydown", (e) => {
  if (e.key === "Enter") saveSlice();
  if (e.key === "Escape") $("slice-name").hidden = true;
});

// Double-click on a slice chip (a long press on a touch screen) renames it in place.
function renameChip(chip, s) {
  const input = el("input", { class: "slice-rename", value: s.name, spellcheck: "false" });
  let done = false;
  const finish = async (save) => {
    if (done) return;
    done = true;
    const name = input.value.trim();
    if (save && name && name !== s.name) {
      try {
        const r = await invoke("slice_rename", { file: s.file, name });
        if (r.file !== s.file && used[`s:${s.file}`]) {
          used[`s:${r.file}`] = used[`s:${s.file}`];
          delete used[`s:${s.file}`];
          try { localStorage.setItem(USED_KEY, JSON.stringify(used)); } catch { /* only a hint */ }
        }
        if (openSlice && openSlice.file === s.file) openSlice = r;
        sliceError(null);
      } catch (e) {
        sliceError(e);
      }
    }
    loadSlices();
  };
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") finish(true);
    if (e.key === "Escape") finish(false);
  });
  input.addEventListener("blur", () => finish(true));
  chip.replaceWith(input);
  input.focus();
  input.select();
}

// A slice chip: a press opens the slice (a second press goes back to «Усі файли»); «…» or a right click
// has «Перейменувати» and «Видалити зріз»; a double-click renames in place, as before.
function sliceChip(s) {
  // a saved search: a magnifier before its name, so it is not taken for a label
  const chip = el("span", { class: "slice-chip", role: "button", tabindex: "0", title: s.description || "" }, el("span", { class: "sname", text: s.name }));
  chip.dataset.file = s.file;
  const menu = (x, y) => popMenu(x, y, [
    ["Перейменувати", () => renameChip(chip, s)],
    ["Видалити зріз", () => deleteSlice(s), { danger: true }],
  ]);
  const dots = el("span", { class: "dots", role: "button", tabindex: "0", "aria-label": "Ще дії" }, icon("ellipsis"));
  dots.addEventListener("click", (e) => {
    e.stopPropagation();
    const r = dots.getBoundingClientRect();
    menu(r.left, r.bottom + 4);
  });
  dots.addEventListener("dblclick", (e) => e.stopPropagation());
  chip.append(dots);
  chip.addEventListener("contextmenu", (e) => { e.preventDefault(); menu(e.clientX, e.clientY); });
  // in «Ще…» the panel closes a moment later, so a double-click can still rename
  let closing = null;
  chip.addEventListener("click", () => {
    if (openSlice && openSlice.file === s.file && !chip.closest("#more")) return allFiles();
    loadSlice(s.file);
    if (chip.closest("#more")) closing = setTimeout(closeMore, 300);
  });
  chip.addEventListener("dblclick", () => { clearTimeout(closing); renameChip(chip, s); });
  let hold = null;
  chip.addEventListener("pointerdown", (e) => {
    if (e.pointerType === "touch") hold = setTimeout(() => renameChip(chip, s), 600);
  });
  for (const ev of ["pointerup", "pointerleave", "pointercancel"]) chip.addEventListener(ev, () => clearTimeout(hold));
  return chip;
}

// A deleted slice is kept aside, so «Скасувати» brings it back as it was.
async function deleteSlice(s) {
  try {
    const r = await invoke("slice_delete", { file: s.file });
    const was = openSlice && openSlice.file === s.file ? openSlice : null;
    if (was) openSlice = null;
    await loadSlices(false);
    markChips();
    drawSaveButton();
    toast(`Зріз «${s.name}» видалено`, el("button", { class: "quiet", text: "Скасувати", onclick: async () => {
      $("toast").hidden = true;
      try {
        const back = await invoke("slice_restore", { kept: r.kept });
        // the slice that was open comes back open, if nothing was changed meanwhile
        if (was && !openSlice && was.q === JSON.stringify(buildQuery())) openSlice = { ...was, file: back?.file || was.file };
        await loadSlices(false);
        markChips();
        drawSaveButton();
      } catch (e) {
        sliceError(e);
      }
    } }));
  } catch (e) {
    sliceError(e);
  }
}

for (const id of ["date-from", "date-to"]) $(id).addEventListener("change", changed);
$("date-when").addEventListener("change", () => {
  $("date-pick").hidden = $("date-when").value !== "pick";
  markFilters();
  changed();
});
$("sort").addEventListener("change", changed);

// ---------------------------------------------------------------- people

function faceCrop(f) {
  const S = 84;
  const box = el("div", { class: "crop" });
  if (f.path && f.width && f.box) {
    const [x, y, w, h] = f.box;
    const k = S / (Math.max(w, h) * 1.3);
    box.style.backgroundImage = `url("${convertFileSrc(f.path)}")`;
    box.style.backgroundSize = `${f.width * k}px ${f.height * k}px`;
    box.style.backgroundPosition = `${S / 2 - (x + w / 2) * k}px ${S / 2 - (y + h / 2) * k}px`;
  } else box.append(icon("users"));
  return box;
}

async function loadPeople() {
  if (peopleTimer) { clearTimeout(peopleTimer); peopleTimer = null; }
  try {
    const g = await invoke("people_groups", { faces: 12 });
    if (g.groups.length) {
      $("people-line").replaceChildren();
      peopleShown = "";
    } else {
      // the page is redrawn as the work goes on; the same state keeps its button (a redraw under the
      // pointer would swallow the click)
      const shown = JSON.stringify([g.pictures, g.model, g.waiting, g.faces, paused, facesAsked,
        (lastWork.notes || {}).battery || "", (lastWork.notes || {}).faces || ""]);
      if (shown !== peopleShown || !$("people-line").firstChild) $("people-line").replaceChildren(...whyNoPeople(g));
      peopleShown = shown;
    }
    $("groups").replaceChildren(...g.groups.slice(0, 100).map(groupCard));
  } catch (e) {
    $("people-line").textContent = plain(e);
    peopleShown = "";
  }
}

// No groups yet: say what is missing and what to press, from what the core and the work last said.
let peopleTimer = null;
let peopleShown = "";
function loadPeoplePaced() {
  if (peopleTimer) return;
  peopleTimer = setTimeout(() => { peopleTimer = null; loadPeople(); }, 3000);
}

// Set when the install said «ready» but the page still finds no face model: then it says so in words
// instead of drawing the same button again (a press must never look like nothing happened).
let facesAsked = false;
let runtimeAsideDone = false; // the broken runtime was replaced in this run: a new failure means reopen

// A button that shows at once that it was pressed, and comes back when the work behind it ends.
function busyButton(text, busyText, work) {
  const b = el("button", { text });
  b.addEventListener("click", async () => {
    if (b.disabled) return;
    b.disabled = true;
    b.textContent = busyText;
    try {
      await work();
    } catch (e) {
      toast(plain(e));
    } finally {
      b.disabled = false;
      b.textContent = text;
    }
  });
  return b;
}

function whyNoPeople(g) {
  const empty = (title, text, ...extra) => el("div", { class: "empty" }, icon("users"), el("p", { class: "empty-title", text: title }), text ? el("p", { class: "muted", text }) : null, ...extra);
  if (!g.pictures) return [empty("Тут будуть люди", "Коли в архіві з'являться фото, Скриня згрупує обличчя.")];
  if (!g.model)
    return [empty("Знайди людей на фото",
      facesAsked ? "Розпізнавання облич ще не готове: Скриня не знайшла його після встановлення. Спробуй ще раз." : "Скриня згрупує обличчя, а ти даси їм імена.",
      busyButton(facesAsked ? "Спробувати ще раз" : "Увімкнути розпізнавання облич", "Перевіряю…", async () => {
        if (await needFeature("faces")) {
          facesAsked = true;
          await loadPeople();
        }
      }))];
  facesAsked = false;
  // the model is here but would not start (a broken download, the card's driver): say it, never
  // «шукаю обличчя» forever; the work tries again by itself, and the button asks it to now
  const broken = (lastWork.notes || {}).faces; // for the log only: it can name files
  if (broken) console.warn("faces:", broken);
  if (broken && g.waiting && broken.startsWith("ONNX Runtime не відкривається"))
    // the part that runs every model is broken: one press puts it aside and downloads it again
    return [empty("Розпізнавання облич не запускається",
      runtimeAsideDone ? "Скриня ще тримає стару частину. Закрий і знову відкрий Скриню." : "Пошкоджена частина, що запускає моделі. Скриня завантажить її наново.",
      runtimeAsideDone ? null : busyButton("Встановити наново", "Готую…", async () => {
        await invoke("runtime_aside");
        if (await needFeature("faces", "Розпізнаванню облич потрібна частина, що запускає моделі")) {
          runtimeAsideDone = true;
          await invoke("work_retry");
          await loadPeople();
        }
      }))];
  if (broken && g.waiting)
    return [empty("Розпізнавання облич не запустилося", "Скриня спробує ще раз сама, коли закінчить інші файли. Можна й зараз.",
      busyButton("Спробувати зараз", "Пробую…", async () => {
        await invoke("work_retry");
        toast("Пробую ще раз. Якщо вийде, тут з'являться обличчя.");
      }))];
  if (paused)
    return [empty("Розбір файлів на паузі", "Обличчя почну шукати, щойно розбір увімкнеться.",
      el("button", { text: "Увімкнути", onclick: async () => {
        try {
          paused = await invoke("work_pause", { pause: false });
          showWork();
          loadPeople();
        } catch (e) { toast(plain(e)); }
      } }))];
  if ((lastWork.notes || {}).battery && g.waiting)
    return [empty("Чекаю на живлення від мережі", "Обличчя почну шукати, коли комп'ютер буде від мережі.")];
  if (g.waiting) return [empty("Шукаю обличчя", `Лишилось ${g.waiting} фото. Групи з'являться тут самі.`)];
  if (g.faces) return [empty("Складаю групи облич", "Сторінка оновиться сама.")];
  return [empty("Облич не знайдено", null)];
}

function groupCard(grp) {
  const input = el("input", { placeholder: grp.person ? "Інше ім'я" : "Хто це?", spellcheck: "false" });
  const name = async () => {
    if (!input.value.trim()) return;
    try {
      await invoke("name_group", { number: grp.number, name: input.value });
      keepPlace($("people"), loadPeople);
    } catch (e) {
      $("people-line").textContent = plain(e);
    }
  };
  input.addEventListener("keydown", (e) => e.key === "Enter" && name());
  const hints = grp.hints.map((h) => `можливо, ${h.name}`).join("; ");
  return el("div", { class: "group" },
    el("strong", { text: grp.person || `Група ${grp.number}` }),
    el("span", { class: "muted", text: `  ${grp.count} фото${hints ? ` · ${hints}` : ""}` }),
    el("div", { class: "faces" },
      grp.faces.map((f, i) =>
        el("div", { class: "face", title: f.name || "" },
          faceCrop(f),
          grp.person && f.named === false
            ? el("button", {
                text: "не ця людина",
                onclick: async () => {
                  try {
                    await invoke("not_person", { number: grp.number, position: i });
                    keepPlace($("people"), loadPeople);
                  } catch (e) {
                    $("people-line").textContent = plain(e);
                  }
                },
              })
            : null))),
    el("div", { class: "row" }, input, el("button", { text: "Назвати", onclick: name })));
}

// ---------------------------------------------------------------- dictation
//
// The text is a row of phrases, each editable at once. The grey tail is the quick reading still being
// heard; when the phrase ends the accurate reading takes its place. A phrase the user typed into is his:
// nothing the model hears afterwards overwrites it, and nothing is offered beside it. A phrase he has
// clicked into is not changed under the cursor.
//
// As in Telegram: when he types into the grey tail, the words it showed become his; what is said after
// them goes into a new grey tail at the end, and the accurate reading of the phrase leaves out the words
// he already took. New words never go into the middle of his text.

let dictating = false;
let savedTxt = null;
let tail = null;
// the phrase whose first words the user took into his own text: {start, words}
let taken = null;
const words = (t) => (t || "").trim().split(/\s+/).filter(Boolean);
// the words of a phrase the user has not taken yet
function untaken(start, text) {
  if (!taken || taken.start !== start) return text;
  return words(text).slice(taken.words).join(" ");
}

function phraseRow(start, end, text, cls) {
  const row = el("div", { class: "seg-row" });
  const p = el("p", { class: `seg ${cls || ""}`, contenteditable: "true", spellcheck: "false", text });
  p.dataset.start = start;
  p.dataset.end = end ?? start;
  p.dataset.shown = text;
  p.addEventListener("input", () => {
    if (!noteMode && !p.classList.contains("mine")) {
      if (p === tail) {
        // the words the tail showed are his now; the phrase goes on in a new tail at the end
        const start = Number(p.dataset.start);
        if (!taken || taken.start !== start) taken = { start, words: 0 };
        taken.words += words(p.dataset.shown).length;
        tail = null;
      }
      p.classList.add("mine");
      p.classList.remove("tail");
      p.title = "";
      delete p.dataset.heard;
    }
    edited();
  });
  // a phrase being clicked into keeps still; what was heard meanwhile is put in when the cursor leaves
  p.addEventListener("blur", () => {
    if (p.dataset.heard !== undefined && !p.classList.contains("mine")) {
      p.textContent = p.dataset.heard;
      p.dataset.shown = p.dataset.heard;
    }
    delete p.dataset.heard;
  });
  row.append(el("a", { class: "time", text: clock(start) }), p);
  $("phrases").append(row);
  return p;
}

// set what the model heard, unless the phrase is the user's or he is in it right now
function heard(p, text) {
  if (p.classList.contains("mine")) return false;
  if (document.activeElement === p) p.dataset.heard = text;
  else {
    p.textContent = text;
    p.dataset.shown = text;
  }
  return true;
}

// what a phrase holds with its line breaks: a typed note keeps its paragraphs (textContent drops them,
// innerText is empty while the tab is hidden)
function typedText(node) {
  let out = "";
  for (const c of node.childNodes) {
    if (c.nodeType === 3) out += c.nodeValue;
    else if (c.nodeName === "BR") out += "\n";
    else {
      const block = /^(DIV|P|LI)$/.test(c.nodeName);
      if (block && out && !out.endsWith("\n")) out += "\n";
      out += typedText(c);
    }
  }
  return out;
}

// the text as it stands, with the user's edits: phrases more than 3 s apart start a new paragraph
function dictationText() {
  let out = "";
  let last = null;
  for (const p of $("phrases").querySelectorAll(".seg")) {
    const t = typedText(p).trim();
    if (!t) continue;
    const start = Number(p.dataset.start);
    if (last !== null) out += start - last > 3 ? "\n\n" : " ";
    out += t;
    last = Number(p.dataset.end);
  }
  return out;
}

// The note in the tab is kept as it is typed, like a notes app: no save button. A typed note's file is
// made with its first words and removed as soon as it is left empty; a voice note's text is written
// over its recording's text once the recording is saved.
let noteMode = false;
// The text of the file as the editing started from it, or as this window saved it last: what another program writes
// into the file after that is kept beside his text. And the same text as the field showed it: while the field still
// shows that, there is nothing to save.
let was = "";
let shown = null;
let keepTimer = null;
let keeping = Promise.resolve();

function edited() {
  clearTimeout(keepTimer);
  keepTimer = setTimeout(keep, 700);
}

function keep() {
  clearTimeout(keepTimer);
  keepTimer = null;
  keeping = keeping.then(keepNow, keepNow);
  return keeping;
}

async function keepNow() {
  const text = dictationText();
  if (text === shown) return;
  const kept = savedTxt;
  try {
    if (noteMode) {
      if (!savedTxt) {
        if (!text.trim()) return;
        savedTxt = await invoke("note_save", { text });
        $("saved").textContent = "Збережено";
      } else {
        const there = await invoke("note_put", { txt: savedTxt, was, text });
        $("saved").textContent = there ? "Збережено" : "";
      }
    } else if (savedTxt) {
      await invoke("dictate_rewrite", { txt: savedTxt, was, text });
      $("saved").textContent = "Збережено";
    }
    // another note may be open by now
    if (savedTxt && (!kept || savedTxt === kept)) was = shown = text;
    notesSoon();
  } catch (e) {
    $("saved").textContent = plain(e, "Не вдалося зберегти нотатку.");
  }
}

// ---- «Усі нотатки» under the note: every note, newest first (docs/decisions.md: «Нотатки» opens on the
// list of the archive's notes). One click selects a note, a double click or Enter opens it: a note made in
// Скриня opens here in the field, ready for typing; a note from the archive opens in the viewer.
let notesTimer = null;
function notesSoon() {
  clearTimeout(notesTimer);
  notesTimer = setTimeout(loadNotes, 400);
}

function noteTitle(h) {
  const first = (h.text || h.lines || "").split("\n").map((x) => x.trim()).find(Boolean);
  if (first) return first.length > 80 ? first.slice(0, 80) + "…" : first;
  return (h.name || "").replace(/\.(txt|md|markdown)$/i, "");
}

function noteWhen(t) {
  if (!t) return "";
  const d = new Date(t);
  if (isNaN(d)) return t.slice(0, 10);
  const today = new Date();
  const same = d.toDateString() === today.toDateString();
  return same ? d.toLocaleTimeString("uk-UA", { hour: "2-digit", minute: "2-digit" })
    : d.toLocaleDateString("uk-UA", { day: "numeric", month: "long", year: d.getFullYear() === today.getFullYear() ? undefined : "numeric" });
}

async function loadNotes() {
  const box = $("notes-list");
  let r;
  try {
    r = await page("notes");
  } catch (e) {
    note(box, plain(e), "error");
    return;
  }
  const files = r.files || [];
  const archived = files.filter((h) => !h.own);
  const chosen = box.querySelector(".note-row.on")?.dataset.id;
  const rows = files.map((h) => {
    const rest = (h.text || h.lines || "").trim().split("\n").slice(1).join(" ").trim();
    const row = el("div", { class: "note-row", role: "option", tabindex: "-1" },
      el("div", { class: "note-title", text: noteTitle(h) }),
      el("div", { class: "note-meta muted small" },
        el("span", { text: noteWhen(h.taken_at) }),
        el("span", { class: "note-from", text: h.own ? (h.voice ? "Голосова" : "") : "З архіву" }),
        rest ? el("span", { class: "note-rest", text: rest }) : null));
    row.dataset.id = h.id;
    const pick = () => {
      box.querySelectorAll(".note-row.on").forEach((x) => { x.classList.remove("on"); x.setAttribute("aria-selected", "false"); });
      row.classList.add("on");
      row.setAttribute("aria-selected", "true");
      row.tabIndex = 0;
      row.focus({ preventScroll: true });
    };
    const open = () => (h.own ? openOwnNote(h) : window.openFileView(h.id, archived));
    row.addEventListener("click", () => { pick(); open(); });
    row.addEventListener("keydown", (e) => {
      if (e.key === "Enter") { e.preventDefault(); open(); }
      else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const next = e.key === "ArrowDown" ? row.nextElementSibling : row.previousElementSibling;
        next?.click();
        next?.scrollIntoView({ block: "nearest" });
      }
    });
    if (h.id === chosen) row.classList.add("on");
    return row;
  });
  if (!rows.length) box.replaceChildren(el("p", { class: "muted", text: "Нотаток ще немає. Те, що ти напишеш або надиктуєш вище, з'явиться тут." }));
  else box.replaceChildren(...rows);
}

// a note made in Скриня opens in the field with its text, the cursor at its end
async function openOwnNote(h) {
  await leaveNote(true);
  clearNote();
  $("dictate-line").textContent = "";
  const p = typingRow();
  p.textContent = h.text || "";
  savedTxt = h.note_path;
  // a dictated note is kept by writing over its text; a typed one the usual way
  noteMode = !/[\\/]Диктування[\\/]/.test(h.note_path || "");
  was = h.text || "";
  shown = dictationText();
  $("phrases").scrollIntoView({ block: "nearest" });
  p.focus();
  const range = document.createRange();
  range.selectNodeContents(p);
  range.collapse(false);
  getSelection().removeAllRanges();
  getSelection().addRange(range);
}

// leaving the note (another tab, a new note, the window closing): what is typed is written now. Only a
// new note stops a recording; looking at another tab does not.
async function leaveNote(stop = false) {
  if (stop && dictating) await stopVoice();
  if (keepTimer || noteMode) await keep();
}
addEventListener("beforeunload", () => { if (keepTimer) keep(); });

function clearNote() {
  $("phrases").replaceChildren();
  tail = null;
  taken = null;
  savedTxt = null;
  was = "";
  shown = null;
  $("saved").textContent = "";
}

// Dictation needs speech recognition: when it is not here yet, a dialog asks and installs it first.
async function startVoice() {
  if (!(await needFeature("speech"))) return;
  await leaveNote();
  noteMode = false;
  clearNote();
  $("dictate-line").textContent = "Готуюся…";
  await invoke("dictate_start", { language: dictateLanguage() });
  dictating = true;
  $("mic").classList.add("on");
  $("mic").replaceChildren(icon("square"), "Зупинити");
}

async function stopVoice() {
  $("dictate-line").textContent = "Дочитую останню фразу…";
  const r = await invoke("dictate_stop");
  dictating = false;
  $("mic").classList.remove("on");
  $("mic").replaceChildren(icon("mic"), "Почати диктування");
  $("dictate-line").textContent = `Записано ${clock(r.seconds)}${r.full ? " (це межа: година)" : ""}`;
  if (r.wav) {
    savedTxt = r.txt;
    was = r.text;
    shown = null;
    $("saved").textContent = "Збережено";
    // the last phrase's event may come just after: then keep the user's edits in the saved text
    setTimeout(() => { if ($("phrases").querySelector(".seg.mine")) keep(); }, 500);
  } else $("saved").textContent = "Нічого не записано.";
}

$("mic").addEventListener("click", async () => {
  $("mic").disabled = true;
  try {
    if (!dictating) await startVoice();
    else await stopVoice();
  } catch (e) {
    $("dictate-line").textContent = plain(e, "Не вдалося почати запис. Перевір мікрофон.");
  }
  $("mic").disabled = false;
});

// The language: the one picked is kept for the next time; «сама» lets dictation find it on each phrase.
// It can be changed while speaking: the phrase being said is read again in it.
const LANG_KEY = "dictate-lang";
const LANG_NAMES = { uk: "українська", en: "англійська", ru: "російська", pl: "польська" };
function dictateLanguage() {
  return $("dictate-lang").value || null;
}
try { $("dictate-lang").value = localStorage.getItem(LANG_KEY) || ""; } catch { /* «сама» */ }
if ($("dictate-lang").selectedIndex < 0) $("dictate-lang").value = "";
$("dictate-lang").addEventListener("change", async () => {
  try { localStorage.setItem(LANG_KEY, $("dictate-lang").value); } catch { /* for this run only */ }
  if (!$("dictate-lang").value) $("dictate-lang").options[0].textContent = "Мова: сама";
  if (dictating || storyRecording) {
    try {
      await invoke("dictate_language", { language: dictateLanguage() });
    } catch (e) {
      $("dictate-line").textContent = plain(e);
    }
  }
});
// the language dictation found: shown on «сама», so a wrong guess is seen at once
function languageFound(d) {
  if (!d.chosen) $("dictate-lang").options[0].textContent = `Мова: сама (${LANG_NAMES[d.language] || d.language})`;
}

listen("dictation", ({ payload: d }) => {
  if (d.event === "language") languageFound(d);
  if (d.event === "listening") $("dictate-lang").options[0].textContent = "Мова: сама";
  if (storyRecording) return storyDictation(d);
  if (d.event === "listening") $("dictate-line").textContent = `Слухаю: ${d.device || "мікрофон"}`;
  else if (d.event === "draft") {
    // a new phrase: the words taken from the one before are done with
    if (taken && taken.start !== d.start) taken = null;
    const text = untaken(d.start, d.text);
    if (!tail) {
      if (text) tail = phraseRow(d.start, d.start, text, "tail");
    } else if (text) heard(tail, text);
  } else if (d.event === "final") {
    const ph = d.phrase;
    // the accurate reading leaves out the words the user already took (they may come in several parts)
    let text = ph.text;
    if (taken) {
      const w = words(text);
      const drop = Math.min(taken.words, w.length);
      taken.words -= drop;
      text = w.slice(drop).join(" ");
    }
    if (tail) {
      // the accurate reading of the tail's phrase takes its place
      const p = tail;
      tail = null;
      if (!text) {
        if (!p.classList.contains("mine")) p.closest(".seg-row").remove();
        return;
      }
      p.dataset.start = ph.start;
      p.dataset.end = ph.end;
      p.classList.remove("tail");
      heard(p, text);
    } else if (text) phraseRow(ph.start, ph.end, text);
  } else if (d.event === "error") $("dictate-line").textContent = plain(d.error, "Розпізнавання мовлення зупинилося. Спробуй ще раз.");
});

// ---------------------------------------------------------------- stories about an import batch

// The story shown: {batch, name}. Its cards change nothing until «Так»; «Ні» is remembered.
const story = { batch: null, name: null };
let storyRecording = false;

function storyError(e) {
  $("story-error").textContent = e ? plain(e) : "";
}
// every file the user added counts, also one whose same bytes were already in the archive
const batchAdded = (b) => Math.max(b.added || 0, b.files || 0);
const batchTitle = (b) => `Додано ${humanDate(b.started, { time: false, short: true })}: ${filesText(batchAdded(b))}`;
// the files of the batch whose same bytes the archive already keeps (from before or from this batch)
const batchCopies = (b) => {
  const n = b.stored == null ? 0 : batchAdded(b) - b.stored;
  return n > 0 ? (n === 1 ? "1 з них такий самий, як інший файл архіву" : `${n} з них такі самі, як інші файли архіву`) : "";
};

async function tellAbout(batch) {
  showTab("story");
  await loadBatches();
  selectBatch(batch);
}

// «Розповіді»: every import as a card, grouped by years and months like «Усі файли» (decisions.md, «Розповіді»).
// One click or Enter opens a card; the microphone on a card opens it and starts telling.
let batches = [];
let storyFilter = "all";
async function loadBatches() {
  try {
    batches = (await invoke("story_batches")).batches || [];
  } catch (e) {
    storyError(e);
    return;
  }
  drawBatches();
  if (story.batch != null && !$("story-open").hidden) {
    const b = batches.find((x) => x.id === story.batch);
    if (b) $("story-batch").textContent = batchTitle(b);
  }
}

function drawBatches() {
  const list = $("batch-list");
  // an import that brought nothing new (every file was skipped) has nothing to tell about
  const real = batches.filter((b) => b.files > 0);
  const shown = storyFilter === "untold" ? real.filter((b) => !b.stories.length) : real;
  if (!real.length) return fill(list, el("div", { class: "empty" }, icon("book-open"), el("p", { class: "empty-title", text: "Тут з'являться файли, які ти додаси" })));
  if (!shown.length) return fill(list, el("p", { class: "muted", text: "Про всі додані файли вже є розповідь." }));
  const years = [];
  for (const b of shown) {
    const d = new Date(b.started);
    const y = d.getFullYear(), m = d.getMonth();
    let Y = years[years.length - 1];
    if (!Y || Y.y !== y) years.push((Y = { y, months: [] }));
    let M = Y.months[Y.months.length - 1];
    if (!M || M.m !== m) Y.months.push((M = { m, items: [] }));
    M.items.push(b);
  }
  const month = (m) => new Date(2000, m, 1).toLocaleDateString("uk", { month: "long" });
  fill(list, years.map((Y) => el("section", { class: "batch-year" },
    el("h2", { class: "year-title", text: String(Y.y) }),
    Y.months.map((M) => [el("h3", { class: "month-title", text: month(M.m) }),
      el("div", { class: "batch-grid" }, M.items.map(batchCard))]))));
}

function batchCard(b) {
  const open = () => selectBatch(b.id);
  const card = el("div", { class: "batch-card", tabindex: "0", "data-batch": String(b.id),
    onclick: open, onkeydown: (e) => e.key === "Enter" && e.target === card && open() },
    el("div", { class: "batch-cover n" + Math.min(4, (b.samples || []).length) }, (b.samples || []).slice(0, 4).map((h) => el("span", {}, picture(h)))),
    el("div", { class: "batch-info" },
      el("div", { class: "name", text: batchTitle(b) }),
      b.folder ? el("div", { class: "sub", text: b.folder }) : null,
      batchCopies(b) ? el("div", { class: "sub", text: batchCopies(b) }) : null,
      b.stories.length ? el("div", { class: "sub told" }, icon("book-open"), b.stories.length === 1 ? "Є розповідь" : `Розповідей: ${b.stories.length}`) : null),
    el("button", { class: "icon-btn batch-mic", title: "Розказати про ці фото", "aria-label": "Розказати про ці фото",
      onclick: (e) => { e.stopPropagation(); selectBatch(b.id, true); } }, icon("mic")));
  return card;
}

for (const f of document.querySelectorAll(".story-filter button")) f.addEventListener("click", () => {
  storyFilter = f.dataset.f;
  document.querySelectorAll(".story-filter button").forEach((x) => x.classList.toggle("on", x === f));
  drawBatches();
});
$("story-back").addEventListener("click", () => storyList());
function storyList() {
  if (storyRecording) return;
  $("story-open").hidden = true;
  $("story-list-view").hidden = false;
  document.querySelector(`.batch-card[data-batch="${story.batch}"]`)?.classList.add("on");
}

async function selectBatch(id, talk) {
  story.batch = id;
  story.name = null;
  storyError();
  const b = batches.find((x) => x.id === id);
  $("story-list-view").hidden = true;
  $("story-open").hidden = false;
  $("story").scrollTop = 0;
  $("story-batch").textContent = b ? batchTitle(b) : "";
  fill($("story-strip"));
  $("story-note").hidden = true;
  fill($("story-cards"));
  $("story-others").replaceChildren(...(b?.stories || []).map((n) => el("button", { text: n, onclick: () => openStory(n) })));
  if (talk && !storyRecording) $("story-mic").click();
  if (b && b.stories.length) openStory(b.stories[0]);
  try {
    const files = (await invoke("story_batch_files", { batch: id })).files || [];
    if (story.batch !== id) return;
    fill($("story-strip"), files.map((h) => hitCard(h, files)));
  } catch (e) {
    storyError(e);
  }
}

$("story-mic").addEventListener("click", async () => {
  const mic = $("story-mic");
  mic.disabled = true;
  storyError();
  try {
    if (!storyRecording) {
      if (!(await needFeature("speech", "Щоб розповісти голосом, потрібне розпізнавання мовлення"))) { mic.disabled = false; return; }
      $("story-live").replaceChildren();
      $("story-live").hidden = false;
      $("story-line").textContent = "Готуюся…";
      storyRecording = true;
      await invoke("dictate_start", { language: dictateLanguage() });
      mic.classList.add("on");
      mic.replaceChildren(icon("square"), "Готово");
    } else {
      $("story-line").textContent = "Дочитую останню фразу й зберігаю…";
      const s = await invoke("story_stop", { batch: story.batch });
      storyRecording = false;
      mic.classList.remove("on");
      mic.replaceChildren(icon("mic"), "Розказати про ці фото");
      $("story-draft").textContent = "";
      $("story-live").hidden = true;
      $("story-line").textContent = "";
      await loadBatches();
      openStory(s.name);
    }
  } catch (e) {
    storyRecording = false;
    mic.classList.remove("on");
    mic.replaceChildren(icon("mic"), "Розказати про ці фото");
    $("story-line").textContent = "";
    storyError(e);
  }
  mic.disabled = false;
});

function storyDictation(d) {
  if (d.event === "listening") $("story-line").textContent = `Слухаю: ${d.device || "мікрофон"}`;
  else if (d.event === "language") $("story-line").textContent = `Слухаю, мова: ${LANG_NAMES[d.language] || d.language}`;
  else if (d.event === "draft") $("story-draft").textContent = d.text;
  else if (d.event === "final") {
    $("story-draft").textContent = "";
    $("story-live").append(el("p", { text: d.phrase.text }));
  } else if (d.event === "error") $("story-line").textContent = plain(d.error, "Розпізнавання мовлення зупинилося. Спробуй ще раз.");
}

$("story-save-typed").addEventListener("click", async () => {
  const text = $("story-typed").value.trim();
  if (!text) return;
  try {
    const s = await invoke("story_write", { batch: story.batch, text });
    $("story-typed").value = "";
    await loadBatches();
    openStory(s.name);
  } catch (e) {
    storyError(e);
  }
});

// The note as Obsidian shows it: the player in view mode, the plain `![[…]]` line in edit mode.
function storyView(s, editing) {
  const box = $("story-note");
  box.hidden = false;
  if (editing) {
    const area = el("textarea", { rows: "6" });
    area.value = s.body;
    fill(box,
      el("h3", { text: s.name }),
      area,
      el("div", { class: "row" },
        el("button", { text: "Зберегти", onclick: async () => {
          try {
            await invoke("story_edit", { name: s.name, was: s.body, body: area.value });
            openStory(s.name);
          } catch (e) {
            storyError(e);
          }
        } }),
        el("button", { class: "quiet", text: "Скасувати", onclick: () => storyView(s, false) })));
    return;
  }
  fill(box,
    el("h3", { text: s.name }),
    s.audio ? el("audio", { controls: "", src: convertFileSrc(s.audio) }) : null,
    s.waiting
      ? el("p", { class: "muted", text: "Розшифровую запис… Голосові нотатки йдуть у черзі першими." })
      : el("p", { class: "story-text", text: s.text || "(порожньо)" }),
    s.events.length ? el("p", {}, "Мітки: ", s.events.map((n) => el("span", { class: "label", text: n }))) : null,
    s.waiting ? null : el("button", { class: "quiet", text: "Редагувати", onclick: () => storyView(s, true) }));
}

function heardInStory(cues) {
  const parts = [];
  for (const d of cues.days || []) parts.push(d.heard);
  for (const n of cues.named || []) parts.push(n.names.join(" / "));
  return parts.length ? `Почула в розповіді: ${parts.join("; ")}.` : "";
}

async function openStory(name) {
  story.name = name;
  storyError();
  try {
    const r = await invoke("story_proposals", { name });
    if (story.name !== name) return;
    storyView(r.story, false);
    showCards(r);
  } catch (e) {
    storyError(e);
  }
}

function photoTile(h, ticked) {
  const box = el("input", { type: "checkbox" });
  box.checked = true;
  const tile = el("div", { class: "ph", title: h.rel || h.name },
    picture(h),
    box);
  const flip = () => {
    if (box.checked) ticked.add(h.id);
    else ticked.delete(h.id);
    tile.classList.toggle("off", !box.checked);
  };
  box.addEventListener("click", (e) => { e.stopPropagation(); flip(); });
  tile.addEventListener("click", () => { box.checked = !box.checked; flip(); });
  return tile;
}

function card(p) {
  const ticked = new Set(p.files);
  const n = p.files.length;
  const ev = p.event || {};
  const named = p.kind === "join" && ev.label;
  let title;
  if (p.kind === "together") title = p.told ? `Ці ${n} фото, про які ти розповідав, схоже, пов'язані: додати мітку?` : `Ці ${n} фото, схоже, пов'язані: додати мітку?`;
  else if (named) title = `Бракує мітки #${ev.name} на ${n} фото`;
  else title = `${n} фото пов'язані з ${ev.files} давнішими${ev.from ? ` (${ev.from}${ev.to && ev.to !== ev.from ? `–${ev.to}` : ""})` : ""}: додати їм спільну мітку?`;
  const nameInput = named ? null : el("input", { placeholder: "Назва мітки", spellcheck: "false" });
  if (nameInput && p.name) nameInput.value = p.name;
  const line = el("p", { class: "muted small" });
  const node = el("div", { class: "card" },
    el("h4", { text: title }),
    p.why.length ? el("ul", {}, p.why.map((w) => el("li", { text: w }))) : null,
    el("div", { class: "photos" }, (p.photos || []).map((h) => photoTile(h, ticked))),
    n > (p.photos || []).length ? el("p", { class: "muted small", text: `і ще ${n - p.photos.length} (вони теж відмічені)` }) : null,
    ev.photos && ev.photos.length ? el("div", { class: "old" }, el("p", { class: "muted small", text: named ? "З міткою вже:" : "Давніші файли:" }),
      el("div", { class: "photos" }, ev.photos.map((h) => el("div", { class: "ph" },
        picture(h))))) : null,
    el("div", { class: "row" },
      nameInput,
      el("button", { text: "Так", onclick: async (e) => {
        e.target.disabled = true;
        try {
          const r = await invoke("story_accept", { name: story.name, key: p.key, files: [...ticked], eventName: nameInput ? nameInput.value : "" });
          storyView(r.story, false);
          showCards(r, `Додано мітку #${r.accepted.name} до ${r.accepted.files} фото.`);
        } catch (err) {
          line.textContent = String(err);
          e.target.disabled = false;
        }
      } }),
      el("button", { class: "no", text: "Ні", onclick: async () => {
        try {
          showCards(await invoke("story_decline", { name: story.name, key: p.key }));
        } catch (err) {
          line.textContent = String(err);
        }
      } })),
    line);
  return node;
}

function showCards(r, done) {
  const list = r.proposals || [];
  fill($("story-cards"),
    done ? el("p", { text: done }) : null,
    r.waiting || !heardInStory(r.cues || {}) ? null : el("p", { class: "muted story-heard", text: heardInStory(r.cues || {}) }),
    list.map(card),
    !r.waiting && !list.length ? el("p", { class: "muted", text: "Пропозицій немає." }) : null);
}

// ---------------------------------------------------------------- start

// The archive opened last opens again; with none, the welcome screen asks for one.
(async () => {
  const s = await drawRecent();
  let r = null;
  try { r = await invoke("open_spaces"); } catch (e) { console.error(e); }
  if (r && r.list.some((x) => x.open)) {
    setSpaces(r);
    await spaceEntered();
    askMissingEmoji();
    return;
  }
  // nothing opened: the folder opened last, so an archive that wants «Оновити» says so
  if (s.data && (await openArchive(s.data))) return;
  showWelcome(true);
})();

// ---------------------------------------------------------------- «+»: add files, notes, a space

function fabOpen(open) {
  document.body.classList.toggle("fab-open", open);
  $("fab").setAttribute("aria-label", open ? "Закрити" : "Додати");
  $("fab-actions").setAttribute("aria-hidden", String(!open));
}
$("fab").addEventListener("click", () => fabOpen(!document.body.classList.contains("fab-open")));
$("fab-backdrop").addEventListener("click", () => fabOpen(false));
document.addEventListener("keydown", (e) => {
  // Esc closes the open «+» first (and only that), then leaves full screen
  if (e.key === "Escape" && document.body.classList.contains("fab-open")) {
    e.preventDefault();
    fabOpen(false);
  }
});

let toastTimer = null;
function toast(...kids) {
  clearTimeout(toastTimer);
  fill($("toast"), ...kids);
  $("toast").hidden = false;
  // a plain note goes after 4 s; one with a button (such as «Повернути») stays long enough to press it
  const button = kids.some((k) => k instanceof Element && (k.tagName === "BUTTON" || k.querySelector("button")));
  toastTimer = setTimeout(() => ($("toast").hidden = true), button ? 8000 : 4000);
}

async function addPaths(paths) {
  if (!paths || !paths.length) return;
  const space = await spaceForNew();
  if (inAll() && !space) return;
  toast("Додаю в архів…");
  try {
    await invoke("import_paths", { paths, space });
  } catch (e) {
    toast(plain(e, "Не вдалося додати файли."));
  }
}

// an empty field to type a note in, with no time in a recording
function typingRow() {
  noteMode = true;
  const p = phraseRow(0, 0, "", "");
  p.previousSibling.remove();
  p.dataset.placeholder = "Пиши тут, або натисни «Почати диктування» і говори";
  return p;
}

// a typed note: opens at once, empty, with the cursor in it; it keeps itself as it is typed
async function newTextNote() {
  await leaveNote(true);
  showTab("dictate");
  clearNote();
  $("dictate-line").textContent = "";
  typingRow().focus();
}

// The tab opened from the rail: when nothing is there yet (no recording, no note), the field is ready
// to type in at once, as in a notes app.
function readyToType() {
  const segs = $("phrases").querySelectorAll(".seg");
  if (!dictating && !segs.length) {
    clearNote();
    typingRow().focus();
    return;
  }
  // coming back to the tab: the cursor goes back into the note, at the end of its text
  const last = segs[segs.length - 1];
  if (!last || dictating && !noteMode) return;
  last.focus();
  const r = document.createRange();
  r.selectNodeContents(last);
  r.collapse(false);
  getSelection().removeAllRanges();
  getSelection().addRange(r);
}
// a click on the empty part of the note puts the cursor at the end of its text
$("phrases").addEventListener("mousedown", (e) => {
  if (e.target !== $("phrases")) return;
  const segs = $("phrases").querySelectorAll(".seg");
  const last = segs[segs.length - 1];
  if (!last) return;
  e.preventDefault();
  last.focus();
  const r = document.createRange();
  r.selectNodeContents(last);
  r.collapse(false);
  getSelection().removeAllRanges();
  getSelection().addRange(r);
});

const fabActions = {
  files: async () => {
    // the system dialog: one file or many (a whole folder can also be dropped on the window)
    const picked = await window.__TAURI__.dialog.open({ multiple: true, title: "Додати файли в архів" });
    addPaths(Array.isArray(picked) ? picked : picked ? [picked] : []);
  },
  // a voice note: a new note with the recording already on; the text comes into it as it is heard
  voice: async () => {
    showTab("dictate");
    if (dictating) return;
    $("mic").disabled = true;
    try {
      await startVoice();
    } catch (e) {
      $("dictate-line").textContent = plain(e, "Не вдалося почати запис. Перевір мікрофон.");
    }
    $("mic").disabled = false;
  },
  text: newTextNote,
};
for (const b of document.querySelectorAll(".fab-action")) {
  b.addEventListener("click", async () => {
    fabOpen(false);
    try {
      await fabActions[b.dataset.act]();
    } catch (e) {
      toast(plain(e));
    }
  });
}

// files and folders dropped anywhere on the window are added the same way
try {
  window.__TAURI__.webview.getCurrentWebview().onDragDropEvent(({ payload: d }) => {
    if (!archive) return;
    if (d.type === "enter" || d.type === "over") $("drop-veil").hidden = false;
    else if (d.type === "leave") $("drop-veil").hidden = true;
    else if (d.type === "drop") {
      $("drop-veil").hidden = true;
      addPaths(d.paths);
    }
  });
} catch (e) {
  console.warn("drag and drop:", e);
}

// F11 or Alt+Enter: the whole screen, with no title bar or buttons; F11 or Alt+Enter again (or Esc) brings the window back as it was
let fullScreen = false;
async function setFullScreen(on) {
  try {
    await window.__TAURI__.window.getCurrentWindow().setFullscreen(on);
    fullScreen = on;
  } catch (e) {
    console.error(e);
  }
}
// caught before any field sees it, so Alt+Enter neither puts a new line in a note nor presses a field's Enter
document.addEventListener("keydown", (e) => {
  if (e.key === "F11" || (e.key === "Enter" && e.altKey && !e.ctrlKey && !e.shiftKey && !e.metaKey)) {
    e.preventDefault();
    e.stopPropagation();
    setFullScreen(!fullScreen);
  }
}, true);
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && fullScreen && !e.defaultPrevented) setFullScreen(false);
});

// ---------------------------------------------------------------- the archive's folders at the left

// Folders open in place in the sidebar (the folders under them); a click also shows the folder at the right.
const treeOpen = new Set();


// `space`: the folders of that space (a space's folder in the tree of several spaces); a click on one
// moves into that space first.
async function treeList(dir, box, space) {
  let r;
  try {
    r = await invoke("folder_list", space ? { dir, space } : { dir });
  } catch (e) {
    console.error(e);
    return fill(box);
  }
  const rows = [];
  const mark = (p) => (space ? `${space}\n${p}` : p);
  for (const f of r.folders) {
    const kids = el("div", { class: "tree-kids" });
    kids.hidden = !treeOpen.has(mark(f.path));
    const row = el("div", { class: `tree-item folder${treeOpen.has(mark(f.path)) ? " open" : ""}` },
      el("span", { class: "arrow", text: "▸" }), icon("folder"), el("span", { class: "nm", text: f.name }), el("span", { class: "count", text: String(f.files) }));
    row.dataset.path = f.path;
    if (space) row.dataset.space = space;
    row.addEventListener("click", (e) => {
      const onArrow = e.target.closest(".arrow");
      const open = onArrow ? !treeOpen.has(mark(f.path)) : true;
      if (open) treeOpen.add(mark(f.path)); else treeOpen.delete(mark(f.path));
      row.classList.toggle("open", open);
      kids.hidden = !open;
      if (open) treeList(f.path, kids, space);
      if (!onArrow) {
        if (space && space !== spaces.now) goSpace(space, { then: () => openFolder(f.path) });
        else openFolder(f.path);
      }
    });
    if (treeOpen.has(mark(f.path))) treeList(f.path, kids, space);
    rows.push(row, kids);
  }
  fill(box, ...rows);
  box.closest(".side")?.querySelector(".side-head")?.toggleAttribute("hidden", !dir && !rows.length);
}

function loadTree() {
  if (!spaceRoots($("tree-root"))) treeList("", $("tree-root"));
  const box = $("panel2-body").querySelector(".tree-list") || $("panel2-body");
  if (panel2Now === "folders-root" && !spaceRoots(box)) treeList("", box);
}

// ---------------------------------------------------------------- the second panel
// Beside the sidebar in two tabs only (decisions.md, «A second panel»): in «Папки» the folder tree, in «Мітки»
// the list of labels with a search of its own. About 240 px wide; its edge is dragged to change the width,
// the button at its top hides it, and both are kept between runs. Rows here are places to go, as in the
// sidebar of Finder: one click opens the folder or the label.
let panel2Now = null;
const PANEL2 = { "folders-root": "Папки", labels: "Мітки" };
function panel2Closed() { return localStorage.getItem("panel2-closed") === "1"; }
function panel2(name) {
  const box = $("panel2"), show = $("panel2-show");
  const want = PANEL2[name] ? name : null;
  if (!want) { box.hidden = true; show.hidden = true; panel2Now = null; return; }
  box.hidden = panel2Closed();
  show.hidden = !panel2Closed();
  if (panel2Now === want) return;
  panel2Now = want;
  $("panel2-title").textContent = PANEL2[want];
  const body = $("panel2-body");
  if (want === "folders-root") {
    const list = el("div", { class: "tree-list panel2-list" });
    fill(body, list);
    if (!spaceRoots(list)) treeList("", list);
  } else panel2Labels(body);
}
async function panel2Labels(body) {
  const find = el("input", { class: "panel2-search", type: "search", placeholder: "Знайти мітку", "aria-label": "Знайти мітку" });
  const list = el("div", { class: "tree-list panel2-list" });
  fill(body, find, list);
  let all = [];
  const draw = () => {
    const q = find.value.trim().toLocaleLowerCase("uk");
    const shown = q ? all.filter((l) => l.name.toLocaleLowerCase("uk").includes(q)) : all;
    fill(list, shown.length ? shown.map((l) => {
      const row = el("div", { class: "tree-item", tabindex: "0", "data-label": l.id,
        onclick: () => openLabel(l.id, { tab: "labels" }), onkeydown: (e) => e.key === "Enter" && openLabel(l.id, { tab: "labels" }) },
        icon("tag"), el("span", { class: "nm", text: l.name }), el("span", { class: "count", text: String(l.files) }));
      return row;
    }) : el("p", { class: "panel2-empty", text: q ? "Такої мітки немає" : "Міток ще немає" }));
  };
  find.addEventListener("input", draw);
  find.addEventListener("keydown", (e) => { if (e.key === "Escape" && find.value) { e.stopPropagation(); find.value = ""; draw(); } });
  draw();
  try { all = (await page("albums")).labels; } catch (e) { console.error(e); }
  draw();
}
function panel2Refresh() { const n = panel2Now; panel2Now = null; if (n) panel2(n); }
$("panel2-hide").addEventListener("click", () => { localStorage.setItem("panel2-closed", "1"); panel2Refresh(); });
$("panel2-show").addEventListener("click", () => { localStorage.setItem("panel2-closed", "0"); panel2Refresh(); });
{
  const w = parseInt(localStorage.getItem("panel2-w"), 10);
  if (w >= 180 && w <= 420) document.documentElement.style.setProperty("--panel2-w", w + "px");
  $("panel2-edge").addEventListener("pointerdown", (e) => {
    const edge = $("panel2-edge"), box = $("panel2");
    const left = box.getBoundingClientRect().left;
    edge.classList.add("drag");
    edge.setPointerCapture(e.pointerId);
    const move = (m) => {
      const px = Math.round(Math.max(180, Math.min(420, m.clientX - left)));
      document.documentElement.style.setProperty("--panel2-w", px + "px");
      localStorage.setItem("panel2-w", String(px));
    };
    const up = () => { edge.classList.remove("drag"); edge.removeEventListener("pointermove", move); edge.removeEventListener("pointerup", up); };
    edge.addEventListener("pointermove", move);
    edge.addEventListener("pointerup", up);
    e.preventDefault();
  });
}

// A folder as Finder shows it: its folders first, then its files, in one grid. A double-click goes into
// a folder; the line above leads back up by the folders' names.
let folderNow = null;
function openFolder(path) {
  document.querySelectorAll(".tree-item.on").forEach((x) => x.classList.remove("on"));
  const sel = several() ? `.tree-item[data-path="${CSS.escape(path)}"][data-space="${CSS.escape(spaces.now)}"]` : `.tree-item[data-path="${CSS.escape(path)}"]`;
  document.querySelector(path || !several() ? sel : `.tree-item.space-root[data-space="${CSS.escape(spaces.now)}"]`)?.classList.add("on");
  folderNow = path;
  markRail("folders-root");
  openView((v) => drawFolder(v, path), null, `folder:${path}`);
}

// The folder that is open, drawn again in place after a change (files to the bin, back, labels).
function refreshFolder() {
  const v = $("view");
  if (folderNow != null && v) keepPlace(v, () => drawFolder(v, folderNow));
}

async function drawFolder(v, path) {
    folderNow = path;
    markRail("folders-root");
    // «Усі сховища»: the spaces are its folders
    if (!path && inAll() && several()) {
      return fill(v, el("h2", { text: "Усі сховища" }), el("div", { class: "albums" }, openSpaces().map((s) => el("div", {
        class: "album space-album", tabindex: "0",
        onclick: () => goSpace(s.key, { then: () => openFolder("") }),
        onkeydown: (e) => e.key === "Enter" && goSpace(s.key, { then: () => openFolder("") }) },
        el("div", { class: "cover" }, emojiPic(s.emoji, "emo big-emo")),
        el("div", { class: "name", text: s.name })))));
    }
    let r;
    try {
      r = await invoke("folder_list", { dir: path });
    } catch (e) {
      return fill(v, backLink("Назад"), el("p", { class: "error", text: plain(e, "Не вдалося відкрити папку.") }));
    }
    const files = r.files.map((h) => ({ ...h, name: h.disk_name }));
    const parts = path ? path.split("/") : [];
    // the way back up shows only inside a folder, as in Photos: ‹ and the name of the folder above
    const up = parts.slice(0, -1).join("/");
    // with several spaces the top of a space is called by the space's name
    const top = several() && spaceHere() ? spaceHere().name : "Архів";
    const crumbs = parts.length ? el("button", { class: "back-up", onclick: () => openFolder(up) },
      icon("chevron-left"), parts.length > 1 ? parts[parts.length - 2] : top) : null;
    // folders as albums, as on «Мітки»: the first picture inside, the name, how many files; a click opens it
    const albums = r.folders.length ? el("div", { class: "albums" }, r.folders.map((f) => el("div", { class: "album", tabindex: "0",
      onclick: () => openFolder(f.path), onkeydown: (e) => e.key === "Enter" && openFolder(f.path) },
      el("div", { class: "cover" }, f.cover ? el("img", { src: convertFileSrc(f.cover), loading: "lazy", decoding: "async", alt: "" }) : icon("folder")),
      el("div", { class: "name", text: f.name }),
      el("div", { class: "sub", text: filesText(f.files) })))) : null;
    const grid = files.length ? el("div", { class: "hits jgrid folder-files", "data-selscope": "" }, files.map((h) => hitCard(h, files))) : null;
    // selected files: labels on and off, or into the bin, as on «Усі файли» (the folder itself stays as it is)
    const bar = grid ? selectionBar(grid, () => [], { changed: () => loadSlices() }) : null;
    fill(v, crumbs, el("h2", { text: parts.length ? parts[parts.length - 1] : top }),
      albums, bar, grid,
      albums || grid ? null : el("div", { class: "empty" }, icon("folder-open"), el("p", { class: "empty-title", text: "Папка порожня" })));
}

// «Нові файли класти в»: a list of the archive's folders; kept as soon as one is picked
async function loadPlace() {
  const sel = $("new-place");
  try {
    const now = await invoke("new_files_folder", { folder: null });
    const r = await invoke("folder_list", { dir: "" });
    const names = r.folders.map((f) => f.path);
    if (now && !names.includes(now)) names.push(now);
    fill(sel, el("option", { value: "", text: "Головна папка архіву" }), names.map((n) => el("option", { value: n, text: n })));
    sel.value = now || "";
  } catch (e) {
    console.error(e);
  }
}
$("new-place").addEventListener("change", async () => {
  try {
    await invoke("new_files_folder", { folder: $("new-place").value });
  } catch (e) {
    toast(plain(e));
    loadPlace();
  }
});

// «Тип, дата, місце на мапі» is a dropdown: a click outside closes it; its button is marked while a filter is set
document.addEventListener("click", (e) => {
  const d = document.querySelector("details.filters");
  if (d && d.open && !e.target.closest("details.filters")) d.open = false;
});
function markFilters() {
  const d = document.querySelector("details.filters");
  if (!d) return;
  const set = !!d.querySelector(".kind-chip.on") || !!datesOf($("date-when").value);
  d.classList.toggle("set", set);
  // the button says what is on, as Finder's filter does: «Фото, цей рік»
  const parts = [...d.querySelectorAll(".kind-chip.on")].map((b) => b.textContent);
  const when = $("date-when");
  if (when.value && datesOf(when.value)) parts.push(when.value === "pick" ? "свої дати" : when.selectedOptions[0].textContent.toLowerCase());
  d.querySelector("summary .sum").textContent = parts.length ? parts.join(", ").replace(/^./, (c) => c.toUpperCase()) : "Тип і дата";
  if (typeof drawSaveButton === "function") drawSaveButton();
}
document.querySelector("details.filters")?.addEventListener("input", markFilters);
document.querySelector("details.filters")?.addEventListener("change", markFilters);

// ---------------------------------------------------------------- the rail: two widths, switched by pulling its edge

const RAIL_NARROW = 68, RAIL_WIDE = 216;
function railWide(on) {
  document.body.classList.toggle("rail-wide", on);
  try { localStorage.setItem("rail", on ? "wide" : "narrow"); } catch (e) { /* stays for this run only */ }
  if (typeof relayoutGrids === "function") relayoutGrids();
}
try { document.body.classList.toggle("rail-wide", localStorage.getItem("rail") === "wide"); } catch (e) { /* narrow */ }

$("rail-edge").addEventListener("pointerdown", (e) => {
  e.preventDefault();
  const edge = $("rail-edge"), ghost = $("rail-ghost");
  edge.setPointerCapture(e.pointerId);
  edge.classList.add("drag");
  document.body.classList.add("rail-drag");
  $("rail-tip").hidden = true;
  const startX = e.clientX, from = document.body.classList.contains("rail-wide");
  let wide = from, moved = false;
  const move = (ev) => {
    if (Math.abs(ev.clientX - startX) > 3) moved = true;
    // the edge follows the pointer; the dashed outline shows which of the two widths a release gives
    wide = ev.clientX > (RAIL_NARROW + RAIL_WIDE) / 2;
    ghost.hidden = !moved;
    ghost.style.width = `${wide ? RAIL_WIDE : RAIL_NARROW}px`;
  };
  const up = () => {
    edge.removeEventListener("pointermove", move);
    edge.removeEventListener("pointerup", up);
    edge.removeEventListener("pointercancel", up);
    edge.classList.remove("drag");
    document.body.classList.remove("rail-drag");
    ghost.hidden = true;
    if (moved && wide !== from) railWide(wide);
  };
  edge.addEventListener("pointermove", move);
  edge.addEventListener("pointerup", up);
  edge.addEventListener("pointercancel", up);
});
// a double-click on the edge switches too, as a split view's divider does
$("rail-edge").addEventListener("dblclick", () => railWide(!document.body.classList.contains("rail-wide")));

// narrow: a button's name shows as a tip beside it
for (const b of document.querySelectorAll("nav.pages button")) {
  b.addEventListener("pointerenter", () => {
    if (document.body.classList.contains("rail-wide") || document.body.classList.contains("rail-drag")) return;
    const tip = $("rail-tip"), r = b.getBoundingClientRect();
    tip.textContent = b.dataset.tip || b.querySelector(".lbl")?.childNodes[0]?.textContent || "";
    tip.style.top = `${r.top + r.height / 2}px`;
    tip.hidden = false;
  });
  b.addEventListener("pointerleave", () => { $("rail-tip").hidden = true; });
  b.addEventListener("pointerdown", () => { $("rail-tip").hidden = true; });
  b.setAttribute("aria-label", b.querySelector(".lbl")?.childNodes[0]?.textContent || "");
}

// the ‹ › of the file view stay at fixed places by the window edges (style.css), whatever the picture

// Zoom in the file view, as in Photos: the wheel over the picture (or a pinch) zooms at the pointer,
// a double click zooms in there and out again, + and − zoom, 0 fits the picture back; a zoomed picture
// is moved by dragging. Each new file opens fitted.
{
  const stage = $("ql-stage");
  const z = { k: 1, x: 0, y: 0, img: null, drag: null };
  const pic = () => stage.querySelector("img.ql-img");
  // The picture opens at fitScale (sharp.js): a larger one fitted, a smaller one at its own size or, with
  // «Розтягувати малі картинки на весь екран», filling the stage. Its size is set here once it is known.
  const size = (img) => {
    if (!img || !img.naturalWidth) return;
    const b = fitScale(img.naturalWidth, img.naturalHeight, stage.clientWidth, stage.clientHeight);
    img.style.width = `${Math.max(1, Math.floor(img.naturalWidth * b))}px`;
    img.style.height = `${Math.max(1, Math.floor(img.naturalHeight * b))}px`;
  };
  // Whenever the picture is on screen larger than it is (a small one filling the stage, a zoom, a screen with
  // scaling), it is drawn on the canvas over the stage the sharp way (drawSharp: whole-number enlarging with no
  // smoothing, then smoothed down), only the part that is on screen; the picture under it stays for its place.
  const canvas = $("ql-sharp");
  let frame = 0;
  const sharp = () => {
    frame = 0;
    const img = pic();
    const off = () => {
      if (!canvas.hidden) canvas.hidden = true;
      if (img && img.style.opacity) img.style.opacity = "";
    };
    if ($("ql").hidden || !img || !img.naturalWidth || !img.offsetWidth || !stage.clientWidth) return off();
    const dpr = window.devicePixelRatio || 1;
    const k = img === z.img ? z.k : 1;
    const d = (img.offsetWidth / img.naturalWidth) * k * dpr; // device pixels per pixel of the picture
    if (d <= 1.0001) return off();
    const cw = Math.round(stage.clientWidth * dpr), ch = Math.round(stage.clientHeight * dpr);
    if (canvas.width !== cw) canvas.width = cw;
    if (canvas.height !== ch) canvas.height = ch;
    Object.assign(canvas.style, { left: `${stage.offsetLeft}px`, top: `${stage.offsetTop}px`,
      width: `${stage.clientWidth}px`, height: `${stage.clientHeight}px` });
    // where the picture's middle is on the stage: its own place there, moved by the zoom
    const mx = (img.offsetLeft + img.offsetWidth / 2 + (img === z.img ? z.x : 0)) * dpr;
    const my = (img.offsetTop + img.offsetHeight / 2 + (img === z.img ? z.y : 0)) * dpr;
    const ctx = canvas.getContext("2d");
    ctx.clearRect(0, 0, cw, ch);
    drawSharp(ctx, img, mx - (img.naturalWidth * d) / 2, my - (img.naturalHeight * d) / 2, d);
    canvas.hidden = false;
    img.style.opacity = "0";
  };
  const sharpSoon = () => { if (!frame) frame = requestAnimationFrame(sharp); };
  const apply = () => {
    if (!z.img) return;
    z.img.style.transform = z.k === 1 ? "" : `translate(${z.x}px, ${z.y}px) scale(${z.k})`;
    stage.classList.toggle("zoomed", z.k > 1);
    sharpSoon();
  };
  const reset = () => { z.k = 1; z.x = 0; z.y = 0; apply(); };
  // zoom to `k`, keeping the point under (cx, cy) where it is
  const zoomTo = (k, cx, cy) => {
    const img = pic();
    if (!img) return;
    if (img !== z.img) { z.img = img; z.k = 1; z.x = 0; z.y = 0; }
    k = Math.max(1, Math.min(8, k));
    const r = stage.getBoundingClientRect();
    const px = (cx ?? r.left + r.width / 2) - (r.left + r.width / 2);
    const py = (cy ?? r.top + r.height / 2) - (r.top + r.height / 2);
    z.x = px - ((px - z.x) * k) / z.k;
    z.y = py - ((py - z.y) * k) / z.k;
    z.k = k;
    if (k === 1) { z.x = 0; z.y = 0; }
    apply();
  };
  // a new file on the stage: fitted, sized and drawn in the same frame it is put in (one draw per file)
  const placed = () => {
    const img = pic();
    if (img && !img.naturalWidth) img.addEventListener("load", () => { if (pic() === img) { size(img); sharp(); } }, { once: true });
    size(img);
    sharp();
  };
  new MutationObserver(() => {
    z.img = pic(); z.k = 1; z.x = 0; z.y = 0; stage.classList.remove("zoomed");
    if (frame) { cancelAnimationFrame(frame); frame = 0; }
    placed();
  }).observe(stage, { childList: true });
  // the window resized, «Відомості» opened, or the setting changed: the picture fitted again
  new ResizeObserver(() => { size(pic()); sharp(); }).observe(stage);
  document.addEventListener("fill-small", () => { size(pic()); sharp(); });
  matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`).addEventListener?.("change", () => sharpSoon());
  // The wheel, as agreed in docs/decisions.md: over the picture itself it zooms around the pointer; over
  // the black around it, or over the strip of small pictures, it goes to the previous or next file. Once
  // it has gone to another file it keeps going between files until the pointer really moves or the wheel
  // rests a moment, so a wide picture that lands under the pointer does not start zooming.
  const step = { sum: 0, at: 0, x: 0, y: 0, going: false };
  const overPicture = (e) => {
    const img = pic();
    if (!img) return false;
    const r = img.getBoundingClientRect();
    return e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom;
  };
  const onWheel = (e) => {
    if (e.ctrlKey && !pic()) return;
    const dy = e.deltaY * (e.deltaMode === 1 ? 33 : e.deltaMode === 2 ? 400 : 1);
    if (Math.abs(e.deltaX) > Math.abs(e.deltaY)) return; // a sideways swipe is the file view's own
    const now = Date.now();
    if (step.going && (now - step.at > 400 || Math.hypot(e.clientX - step.x, e.clientY - step.y) > 5)) step.going = false;
    const film = e.currentTarget.id === "ql-film";
    // Ctrl+wheel zooms wherever the pointer is
    if (e.ctrlKey || (!film && !step.going && (z.k > 1 || overPicture(e)))) {
      e.preventDefault();
      zoomTo(z.k * Math.pow(1.0015, -dy), e.clientX, e.clientY);
      return;
    }
    // a note or other text in the view scrolls as usual
    if (!film && !pic() && e.target !== stage && e.target.closest(".ql-stage *") && !e.target.closest(".ql-standin, .ql-wait")) return;
    e.preventDefault();
    if (now - step.at > 400) step.sum = 0;
    step.at = now;
    step.x = e.clientX;
    step.y = e.clientY;
    step.sum += dy;
    if (Math.abs(step.sum) < 50) return;
    const way = step.sum > 0 ? 1 : -1;
    step.sum = 0;
    step.going = true;
    showQl(ql.i + way);
  };
  stage.addEventListener("wheel", onWheel, { passive: false });
  $("ql-film").addEventListener("wheel", onWheel, { passive: false });
  stage.addEventListener("dblclick", (e) => {
    if (!pic()) return;
    zoomTo(z.k > 1 ? 1 : 2.5, e.clientX, e.clientY);
  });
  stage.addEventListener("pointerdown", (e) => {
    if (z.k <= 1 || e.button !== 0) return;
    z.drag = { x: e.clientX - z.x, y: e.clientY - z.y };
    stage.setPointerCapture(e.pointerId);
    stage.classList.add("dragging");
  });
  stage.addEventListener("pointermove", (e) => {
    if (!z.drag) return;
    z.x = e.clientX - z.drag.x;
    z.y = e.clientY - z.drag.y;
    apply();
  });
  const drop = () => { z.drag = null; stage.classList.remove("dragging"); };
  stage.addEventListener("pointerup", drop);
  stage.addEventListener("pointercancel", drop);
  document.addEventListener("keydown", (e) => {
    if ($("ql").hidden || !pic() || e.target.closest?.("input, textarea, [contenteditable=true]")) return;
    if (e.key === "+" || e.key === "=") { e.preventDefault(); zoomTo(z.k * 1.4); }
    else if (e.key === "-" || e.key === "_") { e.preventDefault(); zoomTo(z.k / 1.4); }
    else if (e.key === "0") { e.preventDefault(); reset(); }
  });
}
