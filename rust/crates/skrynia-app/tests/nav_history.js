// The history of nav.js (back and forward) checked in a small stand-in for the window: run by
// tests/nav_history.rs with node. Each check prints what failed and the run ends with code 1.
"use strict";
const fs = require("fs");
const path = require("path");
const vm = require("vm");

// ---------------------------------------------------------------- a small window

class Node_ {
  constructor(tag) {
    this.tagName = tag.toUpperCase();
    this.childNodes = [];
    this.parentElement = null;
    this.attrs = {};
    this.hidden = false;
    this.id = "";
    this.scrollTop = 0;
    this.scrollLeft = 0;
    this.listeners = {};
    const cls = new Set();
    this.classList = {
      add: (c) => cls.add(c),
      remove: (c) => cls.delete(c),
      contains: (c) => cls.has(c),
      toggle: (c, on) => ((on ?? !cls.has(c)) ? cls.add(c) : cls.delete(c)),
    };
    this._cls = cls;
  }
  set className(v) { this._cls.clear(); for (const c of String(v).split(/\s+/).filter(Boolean)) this._cls.add(c); }
  get className() { return [...this._cls].join(" "); }
  get childElementCount() { return this.childNodes.length; }
  get isConnected() { let e = this; while (e.parentElement) e = e.parentElement; return e === doc.body; }
  setAttribute(k, v) { this.attrs[k] = String(v); if (k === "id") this.id = v; }
  removeAttribute(k) { delete this.attrs[k]; }
  getAttribute(k) { return this.attrs[k] ?? null; }
  append(...kids) { for (const k of kids) { const n = typeof k === "string" ? new Node_("#text") : k; n.parentElement = this; this.childNodes.push(n); } }
  replaceChildren(...kids) { this.childNodes = []; this.append(...kids); }
  addEventListener(t, f) { (this.listeners[t] ||= []).push(f); }
  closest() { return null; }
  querySelectorAll() { return []; }
  querySelector() { return null; }
  close() { this.attrs.open = undefined; this.open = false; }
}

const byId = {};
const doc = {
  body: new Node_("body"),
  hidden: false,
  createElement: (t) => new Node_(t),
  querySelector: (s) => {
    if (s === ".tab.on" || s === "main > .tab.on") return Object.values(byId).find((e) => e._tab && e.classList.contains("on")) || null;
    if (s === "nav.pages button.on") return rail.on ? { dataset: { tab: rail.on } } : null;
    if (s === "#search details.filters[open]") return null;
    return null;
  },
  querySelectorAll: (s) => (s === "dialog[open]" ? dialogs.filter((d) => d.open) : []),
};
doc.body.classList.add("x");
doc.body.classList.remove("x");
const dialogs = [];
const rail = { on: "search" };
function section(id, tab = true) { const e = new Node_(tab ? "section" : "div"); e.id = id; e._tab = tab; byId[id] = e; doc.body.append(e); return e; }
for (const t of ["search", "findings", "people", "dictate", "story", "labels", "unsure", "unread", "dups", "trash", "setup", "overview", "journal", "folders", "device", "view"]) section(t);
for (const id of ["findings-list", "groups", "batch-list", "hits", "ff-pop", "more", "label-panel", "slice-name"]) section(id, false);
const ql = section("ql", false);
for (const id of ["ql", "ff-pop", "more", "label-panel", "slice-name"]) byId[id].hidden = true;
byId.search.classList.add("on");

const winListeners = {};
let now = 1_000_000;
const loads = [];
const builds = [];

const ctx = {
  console, structuredClone, Promise, JSON, Math, Object, Array, Set, Map, String, Number, Element: Node_, HTMLElement: Node_,
  document: doc, innerWidth: 1200,
  addEventListener: (t, f) => (winListeners[t] ||= []).push(f),
  setInterval: () => 0, setTimeout: () => 0, clearTimeout: () => {},
  getComputedStyle: () => ({ overflowX: "visible" }),
  Date: { now: () => now },
  $: (id) => byId[id],
  el: (tag, props = {}, ...kids) => { const e = new Node_(tag); for (const [k, v] of Object.entries(props)) if (k === "class") e.className = v; e.append(...kids.flat().filter((x) => x != null)); return e; },
  icon: () => new Node_("i"),
  archive: { open: true },
  knownGen: 1,
  userChanges: 0,
  openSlice: null,
  folderNow: null,
  deviceTesting: false,
  ffItems: [],
  ql: { i: 0 },
  currentTab: () => Object.values(byId).find((e) => e._tab && e.classList.contains("on"))?.id || "search",
  markRail: (n) => { rail.on = n; },
  // as app.js: the step goes into the history first, then the page shows
  showTab: (n) => { if (n !== "view") { ctx.navTab(n); rail.on = n; } for (const e of Object.values(byId)) if (e._tab) e.classList.toggle("on", e.id === n); ctx.closeQuickLook(); },
  closeQuickLook: () => { ql.hidden = true; },
  showQl: () => {},
  fabOpen: () => {},
  closeList: () => {},
  closeMore: () => {},
  fromQuery: () => {},
  markChips: () => {},
  runFilter: async () => { loads.push("search"); },
  scrollHitsTo: async () => {},
  loadSlices: async () => {},
  loadFolders: async (p) => { loads.push(`folders:${p}`); },
  invoke: async () => ({}),
  refreshGen: async () => {},
};
for (const name of ["loadFindings", "loadPeople", "loadBatches", "loadLabels", "loadUnsure", "loadUnread", "showDups", "loadTrash", "loadSettings", "loadOverview", "loadJournal", "loadDevice"]) {
  ctx[name] = async () => { loads.push(name); };
}
ctx.goTo = (n) => { ctx.showTab(n); return ctx.freshen(n); };
ctx.window = ctx;
vm.createContext(ctx);
// `let` names (knownGen, userChanges …) live in the script's own scope in the window; here they are the
// context's properties, which nav.js reads the same way
vm.runInContext(fs.readFileSync(path.join(__dirname, "..", "ui", "nav.js"), "utf8"), ctx, { filename: "nav.js" });

// ---------------------------------------------------------------- what the user does

const goTo = (n) => { ctx.showTab(n); return ctx.freshen(n); };
function openView(name, key) {
  ctx.navView((v) => { builds.push(name); v.replaceChildren(ctx.el("p", {}, name)); }, key);
  ctx.showTab("view");
  builds.push(name);
  byId.view.replaceChildren(ctx.el("p", {}, name));
}
const key = (k, extra = {}) => { for (const f of winListeners.keydown) f({ key: k, altKey: false, ctrlKey: false, metaKey: false, shiftKey: false, target: doc.body, defaultPrevented: false, preventDefault() {}, ...extra }); };
const mouse = (button) => { for (const t of ["mousedown", "mouseup"]) for (const f of winListeners[t] || []) f({ button, preventDefault() {} }); };
const tick = (ms = 300) => { now += ms; };
const settle = () => new Promise((r) => setImmediate(r));

let failed = 0;
function check(what, got, want) {
  if (JSON.stringify(got) !== JSON.stringify(want)) {
    failed++;
    console.log(`FAIL ${what}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
  } else console.log(`ok   ${what}`);
}

(async () => {
  // the first page is «Усі файли»
  ctx.navTab("search");
  tick(); await goTo("findings");
  tick(); await goTo("labels");
  tick(); openView("label 7", "label:7");
  const labelNodes = byId.view.childNodes[0];
  byId.view.scrollTop = 420;
  tick(); openView("file 3", "file:3");

  tick(); key("ArrowLeft", { altKey: true }); await settle();
  check("Alt+← from a file goes to the label it was opened from", ctx.currentTab(), "view");
  check("the label comes back as it was left, not built again", byId.view.childNodes[0] === labelNodes, true);
  check("the label's place on the page comes back", byId.view.scrollTop, 420);
  check("the label's view keeps the rail on «Мітки»", rail.on, "labels");

  tick(); mouse(3); await settle();
  check("the mouse's back button goes to «Мітки»", ctx.currentTab(), "labels");

  tick(); mouse(3); await settle();
  check("and again to «Знахідки»", ctx.currentTab(), "findings");

  tick(); mouse(4); await settle();
  check("the forward button goes to «Мітки»", ctx.currentTab(), "labels");
  tick(); key("ArrowRight", { altKey: true }); await settle();
  check("Alt+→ goes on to the label", ctx.currentTab() === "view" && byId.view.childNodes[0] === labelNodes, true);

  // one press that arrives twice (the mouse's button also sent as a key) is one step
  tick(); mouse(3); key("BrowserBack"); await settle();
  check("a press counted twice is one step back", ctx.currentTab(), "labels");

  // a new page after going back drops the steps ahead
  tick(); await goTo("trash");
  tick(); mouse(4); await settle();
  check("after a new page there is nothing ahead", ctx.currentTab(), "trash");
  tick(); mouse(3); await settle();
  check("back from «Кошик» is «Мітки»", ctx.currentTab(), "labels");

  // the same page again is not a new step
  tick(); await goTo("labels");
  tick(); await goTo("labels");
  tick(); mouse(3); await settle();
  check("a page opened twice is one step", ctx.currentTab(), "findings");

  // something open over the page closes first, and the page stays
  tick(); await goTo("people");
  const dlg = new Node_("dialog"); dlg.open = true; dialogs.push(dlg);
  tick(); key("ArrowLeft", { altKey: true }); await settle();
  check("back first closes the open sheet", [dlg.open, ctx.currentTab()], [false, "people"]);
  ql.hidden = false;
  tick(); key("Backspace"); await settle();
  check("Backspace does nothing while a file is open over the page", [ql.hidden, ctx.currentTab()], [false, "people"]);
  tick(); mouse(3); await settle();
  check("back closes the file open over the page", [ql.hidden, ctx.currentTab()], [true, "people"]);

  // Backspace in a field types, it does not go back
  tick(); key("Backspace", { target: Object.assign(new Node_("input"), { closest: () => true }) }); await settle();
  check("Backspace in a field stays on the page", ctx.currentTab(), "people");
  tick(); key("Backspace"); await settle();
  check("Backspace outside a field goes back", ctx.currentTab(), "findings");

  // a page prepared before is not read again unless the archive changed
  loads.length = 0;
  tick(); await goTo("labels");
  check("an unchanged page shows at once without reading again", loads, []);
  ctx.userChanges = 1;
  tick(); await goTo("findings");
  check("after the user's change the page is read again", loads, ["loadFindings"]);
  tick(); await goTo("labels");
  loads.length = 0;
  ctx.knownGen = 2;
  tick(); await goTo("findings");
  check("the background's change is not read at once on a page just shown", loads, []);
  tick(20000); await goTo("labels");
  check("but after a while it is", loads, ["loadLabels"]);

  // a view gone back to is built again when the user changed something since
  tick(); openView("label 9", "label:9");
  tick(); openView("file 5", "file:5");
  ctx.userChanges = 2;
  builds.length = 0;
  tick(); mouse(3); await settle();
  check("a view whose files changed meanwhile is read again", builds, ["label 9"]);

  // searches: chips picked one after another are one step, a search after a pause is another
  tick(); await goTo("search");
  ctx.navSearch({ all: ["a"] });
  now += 400; ctx.navSearch({ all: ["a", "b"] });
  now += 4000; ctx.navSearch({ all: ["a", "b", "c"] });
  tick(); key("ArrowLeft", { altKey: true }); await settle();
  check("back from a search goes to the search before it", [ctx.currentTab(), vm.runInContext("here().query", ctx)], ["search", { all: ["a", "b"] }]);
  tick(); key("ArrowLeft", { altKey: true }); await settle();
  check("and then to the page before «Усі файли»", ctx.currentTab(), "view");

  // a new archive starts a new history
  ctx.navReset();
  tick(); key("ArrowLeft", { altKey: true }); await settle();
  check("after another archive is opened, back from a view goes to its page", ctx.currentTab(), "labels");

  console.log(failed ? `${failed} failed` : "all passed");
  process.exit(failed ? 1 : 0);
})();
