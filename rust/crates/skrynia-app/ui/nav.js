// Pages that open at once, and back and forward from anywhere.
//
// 1. Every page has its shape from the start (its title, its icon, grey places where the files will be),
//    so no page ever opens empty, also before the core first answers.
// 2. While the window is idle, the pages are prepared one after another in the background (the user's own
//    clicks always come first); a page prepared before shows at once and is read again only when the
//    archive changed, keeping where it was scrolled.
// 3. One history of where the user has been, as in a browser: the pages, the views opened from them (one
//    file, one label, one finding, one folder), the searches. Back and forward come from the mouse's side
//    buttons, Alt+← / Alt+→, the keyboard's own Back and Forward keys, Backspace outside a field, a
//    two-finger swipe on a touchpad and a swipe from the screen's edge. A view comes back exactly as it was
//    left (scrolled, opened, typed), and a menu, a sheet or a file open over the page closes first.

// ---------------------------------------------------------------- the pages

// load: how a page is filled; shape: what it looks like while it is filled the first time; into: the
// part of a page with its own title that waits for the files; ready: prepared while idle.
const TABS = {
  search: { title: "Усі файли", icon: "images", load: loadSearchTab },
  findings: { title: "Знахідки", icon: "sparkles", load: () => loadFindings(), shape: "rows", into: "findings-list", ready: true },
  people: { title: "Люди", icon: "users", load: () => loadPeople(), shape: "faces", into: "groups", ready: true },
  dictate: { title: "Нотатки", icon: "notebook-pen", load: () => loadNotes(), shape: "rows", into: "notes-list" },
  story: { title: "Розповіді", icon: "book-open", load: () => loadBatches(), shape: "list", into: "batch-list", ready: true },
  labels: { title: "Мітки", icon: "tag", load: () => loadLabels(), shape: "tiles", ready: true },
  unsure: { title: "Невпевнено", icon: "circle-help", load: () => loadUnsure(), shape: "rows", ready: true },
  unread: { title: "Не вдалося прочитати", icon: "inbox", load: () => loadUnread(), shape: "tiles", ready: true },
  dups: { title: "Дублікати", icon: "copy", load: () => showDups($("dups")), shape: "tiles", ready: true },
  trash: { title: "Кошик", icon: "trash-2", load: () => loadTrash(), shape: "tiles", ready: true },
  setup: { title: "Параметри", icon: "settings", load: () => loadSettings(), ready: true },
  overview: { title: "Огляд", icon: "chart-column", load: () => loadOverview(), shape: "rows" },
  journal: { title: "Журнал змін", icon: "history", load: () => loadJournal(), shape: "rows" },
  folders: { title: "Папки, звідки взято файли", icon: "folder", load: () => loadFolders(), shape: "rows" },
  device: { title: "Пристрій", icon: "cpu", load: () => { if (!deviceTesting) return loadDevice(); } },
};

// Grey places in the page's own layout: tiles for albums and files, rows for lists, squares for faces.
function shapeOf(kind) {
  const n = kind === "rows" ? 4 : kind === "list" ? 5 : 12;
  const cls = { tiles: "sk-tiles", rows: "sk-rows", faces: "sk-faces", list: "sk-list" }[kind] || "sk-rows";
  return el("div", { class: `sk ${cls}`, "aria-hidden": "true" }, Array.from({ length: n }, () => el("div", { class: "sk-box" })));
}

function pageShape(name) {
  const t = TABS[name];
  return el("div", { class: "sk-page", "aria-busy": "true" },
    el("h2", { class: "sk-title" }, icon(t.icon), " ", t.title),
    shapeOf(t.shape || "rows"));
}

// The shape of a view while it opens: the way back, a title line and tiles.
function viewShape() {
  return el("div", { class: "sk-page", "aria-busy": "true" },
    el("p", {}, el("a", { class: "back", onclick: () => navBack() }, icon("arrow-left"), "Назад")),
    el("div", { class: "sk-line" }),
    shapeOf("tiles"));
}

// Every page that is still empty gets its shape now (the pages fill them when the core answers).
function giveShapes() {
  for (const [name, t] of Object.entries(TABS)) {
    if (!t.shape) continue;
    const box = $(t.into || name);
    if (box && !box.childElementCount) box.replaceChildren(t.into ? shapeOf(t.shape) : pageShape(name));
  }
}

// ---------------------------------------------------------------- reading a page again only when needed

let lastInput = 0; // when the user last pressed, clicked, typed or scrolled
for (const ev of ["pointerdown", "keydown", "wheel", "touchstart"]) addEventListener(ev, () => (lastInput = Date.now()), { capture: true, passive: true });

// Is what the page shows older than the archive? A change the user made is seen at once; the background
// work's changes (which come every second while it reads files) at most every `calm` ms, so a page the
// user is looking at does not keep changing under the mouse.
function outdated(t, calm) {
  if (t.gen == null) return true;
  if (t.changes !== userChanges) return true;
  return t.gen !== knownGen && Date.now() - t.at > calm;
}

// Fill a page if it was never filled or is out of date (see `outdated`); a page that is already up to
// date is left as it is. Where the page was scrolled stays.
async function freshen(name, { calm = 15000, force = false } = {}) {
  const t = TABS[name];
  if (!t || !t.load) return;
  if (t.busy) return t.busy;
  if (!force && !outdated(t, calm)) return;
  const section = $(name);
  const where = section ? keepScroll(section) : [];
  t.gen = knownGen;
  t.changes = userChanges;
  t.at = Date.now();
  t.busy = Promise.resolve().then(t.load).catch((e) => console.error(e)).finally(() => { t.busy = null; });
  await t.busy;
  // the user did not scroll meanwhile: the page stays where it was
  if (section && where.length && Date.now() - lastInput > 300) putScroll(where);
}

// «Усі файли»: the slices and labels above the field, and the files only when the archive changed (the grid
// keeps its place).
async function loadSearchTab() {
  await loadSlices(false);
  const box = $("hits");
  if (box._query === undefined || box._changes !== userChanges || box._gen !== knownGen) await runFilter({ keep: true });
}

// After a page was opened from the core's answer once, open it again at once next time: when the window has
// been idle for a moment, the next page not prepared yet (or out of date) is filled in the background,
// one at a time, never the page in front of the user.
const READY_ORDER = ["findings", "labels", "people", "trash", "story", "dups", "unsure", "unread", "setup"];
let preparing = false;
async function prepareNext() {
  if (preparing || !archive || document.hidden || !$("ql").hidden) return;
  if (Date.now() - lastInput < 1200) return;
  const now = currentTab();
  const name = READY_ORDER.find((n) => n !== now && !TABS[n].busy && outdated(TABS[n], 60000));
  preparing = true;
  try {
    if (name) await freshen(name, { calm: 60000 });
    // the first level of «Папки» too, so its page opens from what is already here
    else await invoke("folder_list", { dir: "" });
  } finally {
    preparing = false;
  }
}
setInterval(prepareNext, 700);
// the archive's generation, to know what is out of date (asking costs the core nothing)
setInterval(() => { if (archive && !document.hidden) refreshGen(); }, 2000);

// ---------------------------------------------------------------- where a page was scrolled

const SCROLLERS = ".hits, .slice-main, .detail, .split, .findings, .albums, .strip, [data-scroll]";
function keepScroll(section) {
  const out = [];
  for (const e of [section, ...section.querySelectorAll(SCROLLERS)]) {
    if (e.scrollTop || e.scrollLeft) out.push({ e, id: e.id, top: e.scrollTop, left: e.scrollLeft });
  }
  return out;
}
function putScroll(list) {
  for (const s of list || []) {
    const e = s.e.isConnected ? s.e : s.id ? $(s.id) : null;
    if (!e) continue;
    e.scrollTop = s.top;
    e.scrollLeft = s.left;
  }
}

// ---------------------------------------------------------------- the history

// A step: {kind: "tab"|"view"|"search", key, …}. `key` says where the step is, so the same place opened
// again (a page refreshed, the same search run after a change) is no new step.
const nav = { list: [], i: -1, busy: false, seq: 0 };
const KEEP_VIEWS = 30; // views kept whole (as left); older ones are built again when gone back to

const here = () => nav.list[nav.i];
const railNow = () => document.querySelector("nav.pages button.on")?.dataset.tab || "search";

// Note what the page now in front looks like, before the window goes somewhere else.
function leave(step) {
  const section = document.querySelector("main > .tab.on");
  step.scroll = section ? keepScroll(section) : [];
  step.gen = knownGen;
  step.changes = userChanges;
  if (step.kind === "view" && section && section.id === "view") {
    step.nodes = [...$("view").childNodes];
    // a video or a recording left playing in a view that is kept would go on being heard
    for (const m of $("view").querySelectorAll("video, audio")) m.pause();
  }
}

function remember(step) {
  if (nav.busy) return;
  const now = here();
  if (now && now.key === step.key) {
    // the same place again: no new step (a page shown again, a view refreshed)
    if (step.build) now.build = step.build;
    now.nodes = null;
    return;
  }
  if (now) leave(now);
  nav.list.splice(nav.i + 1);
  nav.list.push({ ...step, at: Date.now() });
  if (nav.list.length > 300) nav.list.shift();
  nav.i = nav.list.length - 1;
  // only the last views are kept whole; an older one is built again when gone back to
  let views = 0;
  for (let i = nav.list.length - 1; i >= 0; i--) if (nav.list[i].nodes && ++views > KEEP_VIEWS) nav.list[i].nodes = null;
}

function navTab(name) {
  remember({ kind: "tab", tab: name, key: `tab:${name}` });
}

function navView(build, key) {
  remember({ kind: "view", build, rail: railNow(), folder: key && key.startsWith("folder:") ? key.slice(7) : null, key: key || `view:${++nav.seq}` });
}

// «Папки, звідки взято файли» goes into folders inside its own page: each folder is a step.
function navFolders(path) {
  if (currentTab() !== "folders") return;
  remember({ kind: "tab", tab: "folders", path, key: `folders:${path}` });
}

// A search run on «Усі файли». Picking chips one after another quickly is one step; a search changed
// after a pause is a new one. The page itself, with its first search, is one step too.
function navSearch(query) {
  if (nav.busy || currentTab() !== "search") return;
  const key = `search:${JSON.stringify(query)}:${openSlice ? openSlice.file : ""}`;
  const now = here();
  const step = { kind: "search", tab: "search", query, slice: openSlice ? { ...openSlice } : null, key };
  if (now && now.key === key) return;
  if (now && (now.kind === "tab" && now.tab === "search" || now.kind === "search" && Date.now() - now.at < 1500)) {
    Object.assign(now, step, { at: Date.now() });
    return;
  }
  remember(step);
}

// Forget the history: another archive was opened (its views and searches are not this one's).
function navReset() {
  nav.list = [];
  nav.i = -1;
  for (const t of Object.values(TABS)) { t.gen = null; t.changes = null; }
  for (const name of Object.keys(TABS)) {
    const t = TABS[name];
    if (t.shape && !t.into && name !== currentTab()) $(name)?.replaceChildren();
  }
  giveShapes();
}

// Go to a step of the history.
async function arrive(step) {
  nav.busy = true;
  let filling = null;
  try {
    if (step.kind === "view") {
      showTab("view");
      markRail(step.rail);
      if (step.folder != null) folderNow = step.folder;
      if (step.nodes) {
        $("view").replaceChildren(...step.nodes);
        // the view as it was left; read again only when the user changed something since
        if (step.changes !== userChanges) filling = step.build($("view"));
      } else {
        $("view").replaceChildren(viewShape());
        filling = step.build($("view"));
      }
    } else if (step.kind === "search") {
      showTab("search");
      filling = backToSearch(step);
    } else {
      showTab(step.tab);
      if (step.tab === "folders") filling = loadFolders(step.path ?? "");
      else filling = freshen(step.tab);
    }
  } finally {
    nav.busy = false;
  }
  putScroll(step.scroll);
  if (filling) {
    const t = Date.now();
    await Promise.resolve(filling).catch(() => {});
    if (lastInput < t) putScroll(step.scroll);
  }
  // the viewer was open here when the user went on from it: it opens again on the same file
  if (step.viewer && here() === step) {
    const v = step.viewer;
    step.viewer = null;
    const grid = v.grid && v.grid.isConnected ? v.grid : [...document.querySelectorAll(".tab.on .hit")].find((c) => c._hit?.id === v.list[v.i]?.id)?.parentElement || null;
    quickLook(v.list, v.i, grid);
  }
}

// A search gone back to: the field, the chips and the files as they were; the files are read again only
// when the grid shows another search or the archive changed.
async function backToSearch(step) {
  const box = $("hits");
  const same = JSON.stringify(box._query) === JSON.stringify(step.query) && box._changes === userChanges;
  fromQuery(step.query);
  openSlice = step.slice ? { ...step.slice } : null;
  $("slice-name").value = openSlice ? openSlice.name : "";
  $("slice-name").hidden = true;
  markChips();
  if (same) return;
  const top = (step.scroll || []).find((s) => s.id === "hits")?.top || 0;
  await runFilter();
  if (top) await scrollHitsTo(top);
}

// ---------------------------------------------------------------- back and forward

// What is open over the page closes first, one thing per step back: a sheet, «+», a file in Quick Look,
// a «…» menu, the list under the search field, «Ще…», «Тип і дата».
function closeOver() {
  const dlg = [...document.querySelectorAll("dialog[open]")].pop();
  if (dlg) { dlg.close(); return true; }
  if (document.body.classList.contains("fab-open")) { fabOpen(false); return true; }
  if (!$("ql").hidden) { closeQuickLook(); return true; }
  const menu = [...document.querySelectorAll(".omenu-list:not([hidden])")].pop();
  if (menu) { menu.hidden = true; return true; }
  if (currentTab() === "search") {
    if (!$("ff-pop").hidden && ffItems.length) { closeList(); $("ff-input").blur(); return true; }
    if (!$("more").hidden) { closeMore(); return true; }
    const filters = document.querySelector("#search details.filters[open]");
    if (filters) { filters.removeAttribute("open"); return true; }
  }
  return false;
}

let lastStep = 0;
// One press or swipe is one step, whichever way it came (the mouse's button can also arrive as a key).
function oneStep() {
  const now = Date.now();
  if (now - lastStep < 250) return false;
  lastStep = now;
  return true;
}

function navBack() {
  if (!oneStep()) return;
  if (closeOver()) return;
  if (nav.i <= 0) {
    // nothing behind: a view goes to the page it was opened from
    if (currentTab() === "view") goTo(railNow() === "folders-root" ? "search" : railNow());
    return;
  }
  const now = here();
  if (now) leave(now);
  nav.i--;
  arrive(here());
}

function navForward() {
  if (!oneStep()) return;
  if (!$("ql").hidden) return;
  if (nav.i >= nav.list.length - 1) return;
  const now = here();
  if (now) leave(now);
  nav.i++;
  arrive(here());
}

const typing = (t) => t instanceof HTMLElement && !!t.closest("input, textarea, select, [contenteditable=true], [contenteditable=''], dialog");

// the keyboard: Alt+← / Alt+→ (Windows, Linux), ⌘[ / ⌘] (macOS), the Back and Forward keys, and Backspace
// outside a field when nothing is selected (with files selected it puts them in the trash, as before)
addEventListener("keydown", (e) => {
  if (e.defaultPrevented) return;
  let way = 0;
  if (e.key === "BrowserBack" || e.key === "GoBack") way = -1;
  else if (e.key === "BrowserForward" || e.key === "GoForward") way = 1;
  else if (e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) way = e.key === "ArrowLeft" ? -1 : 1;
  else if (e.metaKey && !e.altKey && !e.ctrlKey && (e.key === "[" || e.key === "]")) way = e.key === "[" ? -1 : 1;
  else if (e.key === "Backspace" && !e.altKey && !e.ctrlKey && !e.metaKey && !typing(e.target) && $("ql").hidden) way = e.shiftKey ? 1 : -1;
  if (!way) return;
  e.preventDefault();
  if (way < 0) navBack(); else navForward();
});

// the mouse's side buttons (4 = back, 5 = forward); the webview's own handling of them is stopped, so a
// press is never counted twice
for (const ev of ["mousedown", "pointerdown", "auxclick"]) {
  addEventListener(ev, (e) => { if (e.button === 3 || e.button === 4) e.preventDefault(); }, { capture: true });
}
addEventListener("mouseup", (e) => {
  if (e.button !== 3 && e.button !== 4) return;
  e.preventDefault();
  if (e.button === 3) navBack(); else navForward();
}, { capture: true });

// A two-finger swipe on a touchpad (sideways): back to the right, forward to the left, as in a browser,
// with the arrow at the edge growing until the swipe is far enough. Inside something that scrolls sideways
// (a strip of photos), the swipe scrolls it instead. In a file open over the page, it goes to the
// neighbouring file, as in Photos.
const swipe = { x: 0, timer: null, done: false };
const arrowL = el("div", { class: "swipe-arrow l", "aria-hidden": "true" }, icon("arrow-left"));
const arrowR = el("div", { class: "swipe-arrow r", "aria-hidden": "true" }, icon("arrow-right"));
document.body.append(arrowL, arrowR);
const SWIPE = 150;

function scrollsSideways(target, dx) {
  for (let e = target instanceof Element ? target : null; e && e !== document.body; e = e.parentElement) {
    if (e.scrollWidth <= e.clientWidth + 1) continue;
    const st = getComputedStyle(e).overflowX;
    if (st !== "auto" && st !== "scroll") continue;
    if (dx < 0 ? e.scrollLeft > 0 : e.scrollLeft + e.clientWidth < e.scrollWidth - 1) return true;
  }
  return false;
}

function showArrows() {
  const k = Math.min(1, Math.abs(swipe.x) / SWIPE);
  const a = swipe.x < 0 ? arrowL : arrowR, b = swipe.x < 0 ? arrowR : arrowL;
  a.style.opacity = String(k);
  a.style.setProperty("--k", String(k));
  a.classList.toggle("go", k >= 1);
  b.style.opacity = "0";
}

addEventListener("wheel", (e) => {
  if (e.ctrlKey || Math.abs(e.deltaX) < 1 || Math.abs(e.deltaX) < Math.abs(e.deltaY) * 1.5) return;
  if (scrollsSideways(e.target, e.deltaX)) return;
  clearTimeout(swipe.timer);
  swipe.timer = setTimeout(() => {
    swipe.x = 0;
    swipe.done = false;
    arrowL.style.opacity = arrowR.style.opacity = "0";
  }, 260);
  if (swipe.done) return;
  swipe.x += e.deltaX;
  showArrows();
  if (Math.abs(swipe.x) < SWIPE) return;
  // fingers moved to the right (the page would move right): back
  const way = swipe.x < 0 ? -1 : 1;
  swipe.done = true;
  arrowL.style.opacity = arrowR.style.opacity = "0";
  if (!$("ql").hidden) { showQl(ql.i + way); return; }
  if (way < 0) navBack(); else navForward();
}, { passive: true });

// a swipe from the left or right edge of a touch screen
const touch = { x: 0, y: 0, edge: 0 };
addEventListener("touchstart", (e) => {
  const t = e.touches[0];
  touch.edge = e.touches.length === 1 ? (t.clientX < 24 ? -1 : t.clientX > innerWidth - 24 ? 1 : 0) : 0;
  touch.x = t.clientX;
  touch.y = t.clientY;
}, { passive: true });
addEventListener("touchend", (e) => {
  if (!touch.edge) return;
  const t = e.changedTouches[0], dx = t.clientX - touch.x, dy = t.clientY - touch.y;
  if (Math.abs(dy) < 80 && (touch.edge < 0 ? dx > 90 : dx < -90)) { if (touch.edge < 0) navBack(); else navForward(); }
  touch.edge = 0;
}, { passive: true });

giveShapes();
