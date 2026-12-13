// The Скриня window. All data comes from the Rust core through commands; nothing here writes by itself.
const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);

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

const KINDS = { image: "фото", video: "відео", audio: "звук", document: "документ", archive: "архів", other: "інше" };
const STEPS = { parse: "Читання файлів", ocr: "Текст на фото", faces: "Обличчя", speech: "Мовлення", playback: "Копії відео" };
const NOTES = { ...STEPS, story: "Розповіді", voice: "Голосові нотатки", voices: "Голоси", battery: "Живлення", groups: "Групування" };

function clock(s) {
  s = Math.floor(s || 0);
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), x = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${x}` : `${m}:${x}`;
}

function showError(e) {
  $("archive-error").textContent = String(e);
}

// ---------------------------------------------------------------- tabs

// Show a tab (also the «view» tab, which has no button of its own).
function showTab(name) {
  // leaving a note writes it (and a note left empty goes at once)
  if (name !== "dictate" && $("dictate").classList.contains("on") && typeof leaveNote === "function") leaveNote();
  document.querySelectorAll("nav.pages button").forEach((x) => {
    x.classList.toggle("on", x.dataset.tab === name);
    if (x.dataset.tab === name) x.setAttribute("aria-current", "page"); else x.removeAttribute("aria-current");
  });
  document.querySelectorAll(".tab").forEach((t) => t.classList.toggle("on", t.id === name));
}

for (const b of document.querySelectorAll("nav.pages button")) {
  b.addEventListener("click", () => {
    showTab(b.dataset.tab);
    treeShown(false);
    if (b.dataset.tab === "search") loadSlices();
    if (b.dataset.tab === "people") loadPeople();
    if (window.onPage) window.onPage(b.dataset.tab);
    if (b.dataset.tab === "story") loadBatches();
  });
}

// chips and other spans that act as buttons answer Enter and Space from the keyboard, like buttons
document.addEventListener("keydown", (e) => {
  const t = e.target;
  if ((e.key === "Enter" || e.key === " ") && t instanceof HTMLElement && t.getAttribute("role") === "button" && t.tagName !== "BUTTON") {
    e.preventDefault();
    t.click();
  }
});

// «Налаштування» from anywhere (a shortcut button where a missing setting is the reason)
function openSettings() {
  document.querySelector('nav.pages button[data-tab="setup"]').click();
}
document.addEventListener("click", (e) => {
  if (e.target.closest(".go-setup")) openSettings();
});

// ---------------------------------------------------------------- archive

async function openArchive(create) {
  $("archive-error").textContent = "";
  try {
    const o = await invoke("open_archive", { data: $("data").value, create });
    showOverview(o);
    showWorkGate(o);
    // device.js: a new or changed device gets its speed test (a proposal only), once the archive may be written to
    if (typeof deviceOpened === "function") deviceOpened(o);
    $("hits").replaceChildren();
    treeOpen.clear();
    loadTree();
    loadPlace();
    // the models' part of «Налаштування» belongs to this archive's folder
    if ($("setup").classList.contains("on") && window.onPage) window.onPage("setup");
  } catch (e) {
    showError(e);
    // an archive of the previous schema: offered, never done on its own
    if (String(e).includes("«Оновити архів»")) {
      $("archive-error").append(" ", el("button", { text: "Оновити архів", onclick: upgradeArchive }));
    }
  }
}

async function upgradeArchive(ev) {
  ev.target.disabled = true;
  ev.target.textContent = "Роблю копію бази й оновлюю…";
  try {
    const r = await invoke("upgrade_archive", { data: $("data").value });
    await openArchive(false);
    if (r.backup) $("archive-error").replaceChildren(el("span", { class: "muted", text: `Архів оновлено зі схеми ${r.from} до ${r.to}. Копія бази до оновлення: ${r.backup}` }));
  } catch (e) {
    showError(e);
  }
}

// An archive this window has not worked on: say what was found and wait for the user's go before the
// background work writes anything to it.
function showWorkGate(o) {
  const gate = $("work-gate");
  fill($("summary-gate"));
  if (o.work_ok !== false) return fill(gate);
  fill($("summary-gate"), `Фонова робота чекає на твій дозвіл: поки що архів тільки читається. `, el("button", { class: "go-setup", text: "До налаштувань" }));
  fill(gate,
    el("p", { text: `Знайдено архів: схема ${o.schema}, файлів ${o.files}. Поки що Скриня його тільки читає: фонова робота не почнеться, доки ти її не дозволиш, бо вона дописує в архів те, що прочитала з файлів.` }),
    el("button", { text: "Почати фонову роботу", onclick: async () => {
      try {
        paused = await invoke("work_pause", { pause: false });
        $("pause").textContent = paused ? "Продовжити" : "Призупинити";
        fill(gate);
        fill($("summary-gate"));
      } catch (e) { showError(e); }
    } }));
}

function showOverview(o) {
  $("summary").hidden = false;
  $("no-archive").hidden = true;
  $("settings-work").hidden = false;
  const kinds = Object.entries(o.kinds || {}).map(([k, n]) => `${KINDS[k] || k} ${n}`).join(", ");
  facts($("counts"), [
    ["Папка", o.data],
    ["Файлів", o.files],
    ["За видом", kinds || "—"],
    ["У кошику", o.trashed],
    ["Пропозицій міток", o.suggestions],
  ]);
  const i = o.installed || {};
  const yes = (v) => (v ? (v === true ? "так" : v) : "ні");
  facts($("installed"), [
    ["ffmpeg (відео, звук)", yes(i.ffmpeg)],
    ["onnxruntime", yes(i.onnxruntime)],
    ["Текст на фото", yes(i.text)],
    ["Обличчя", yes(i.faces)],
    ["Мовлення", yes(i.speech)],
    ["Голоси (мовці)", yes(i.voices)],
  ]);
  showWaiting(o.waiting || {});
  showPower();
}

async function showPower() {
  try {
    const p = await invoke("power_state");
    $("on-battery").checked = p.on_battery;
    $("power-line").textContent = p.battery
      ? (p.heavy ? "Зараз на батареї: фонова робота йде, бо так увімкнено." : "Зараз на батареї: фонова робота чекає на мережу, голосові нотатки розбираються.")
      : "";
  } catch (e) {
    $("power-line").textContent = String(e);
  }
}

$("on-battery").addEventListener("change", async (e) => {
  try {
    await invoke("power_set", { onBattery: e.target.checked });
  } catch (err) {
    showError(err);
  }
  showPower();
});

function showWaiting(left) {
  const rows = Object.entries(STEPS).map(([k, name]) => [name, `чекає ${left[k] || 0}`]);
  facts($("work"), rows);
}

let paused = false;
let lastWork = {};
listen("work", ({ payload: w }) => {
  paused = w.paused;
  lastWork = w;
  // the people tab follows the faces as they are found and grouped
  if ((w.step === "faces" || w.step === "groups" || w.idle) && $("people").classList.contains("on")) loadPeoplePaced();
  $("pause").textContent = paused ? "Продовжити" : "Призупинити";
  const left = w.left || {};
  const waiting = Object.values(left).reduce((a, b) => a + b, 0);
  let line;
  if (w.paused) line = "Робота призупинена";
  else if (w.idle) line = waiting ? `Чекають ${waiting} (потрібні моделі або ffmpeg: вкладка «Налаштування»)` : "Усе прочитано";
  else line = `${w.step_ua}… ще ${waiting}`;
  $("work-line").textContent = line;
  showWaiting(left);
  const notes = Object.entries(w.notes || {}).map(([k, v]) => `${NOTES[k] || k}: ${v}`);
  $("work-line").title = notes.join("\n");
  if (w.notes && w.notes.battery && !w.paused) line = w.idle && waiting ? `На батареї: ${waiting} чекають на мережу` : `${line} · на батареї`;
  $("work-line").textContent = line;
  // a story's text is ready: show it and its cards
  if (w.step === "story" && story.name) openStory(story.name);
});

$("pause").addEventListener("click", async () => {
  try {
    paused = await invoke("work_pause", { pause: !paused });
    $("pause").textContent = paused ? "Продовжити" : "Призупинити";
  } catch (e) {
    showError(e);
  }
});

$("open").addEventListener("click", () => openArchive(false));
$("create").addEventListener("click", () => openArchive(true));
$("data").addEventListener("keydown", (e) => e.key === "Enter" && openArchive(false));

$("import").addEventListener("click", async () => {
  $("import-line").textContent = "Імпорт…";
  try {
    await invoke("import_folder", { folder: $("import-folder").value });
  } catch (e) {
    $("import-line").textContent = String(e);
  }
});

listen("import", ({ payload: p }) => {
  if (p.error) {
    $("import-line").textContent = `Не вдалося: ${p.error}`;
    toast(`Не вдалося додати: ${p.error}`);
  } else if (p.finished) {
    const r = p.finished;
    const done = `Готово: файлів ${r.files}, нових ${r.new}, уже наявних ${r.copies}, без змін ${r.unchanged}, помилок ${r.errors}. `;
    const tell = () => (r.batch ? el("button", { onclick: () => { $("toast").hidden = true; tellAbout(r.batch); } }, icon("mic"), "Розкажи, що це за подія") : null);
    fill($("import-line"), done, tell());
    toast(done, tell());
    invoke("overview").then(showOverview).catch(() => {});
    loadTree();
  } else {
    $("import-line").textContent = `Імпорт: ${p.done} з ${p.total}`;
    toast(`Додаю в архів: ${p.done} з ${p.total}`);
  }
});

// ---------------------------------------------------------------- search and one file

let current = null;

// Results are shown a page at a time (more as the list is scrolled), each picture by its small preview,
// so a search never makes the window lay out and decode hundreds of photos at once.
const HITS_PAGE = 60;

function picture(h) {
  return h.thumb ? el("img", { src: convertFileSrc(h.thumb), loading: "lazy", decoding: "async", alt: "" }) : KINDS[h.kind] || h.kind;
}

function hitCard(h, target) {
  return el("div", { class: "hit", onclick: (e) => openFile(h.id, e.currentTarget, target) },
    el("div", { class: "thumb" }, picture(h)),
    el("div", { class: "name", text: h.name, title: h.rel }));
}


function player(f) {
  if (f.kind === "image" && f.path) return el("img", { class: "preview", src: convertFileSrc(f.path), alt: "" });
  if (f.play && f.play.path) return el("video", { controls: "", src: convertFileSrc(f.play.path) });
  if (f.play && f.play.waiting) return el("p", { class: "muted", text: "Копію цього відео для перегляду ще роблять: файл уже першим у черзі." });
  if (f.play && f.play.failed) return el("p", { class: "error", text: `Відео не відкривається: ${f.play.failed}` });
  if (f.kind === "audio" && f.path) return el("audio", { controls: "", src: convertFileSrc(f.path) });
  return null;
}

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
  return el("div", {},
    el("h3", { text: `Сказане${s.language ? ` (${s.language})` : ""}` }),
    speakers.length > 1 ? el("p", { class: "muted", text: `Мовців: ${speakers.length}` }) : null,
    paras);
}

async function openFile(id, card, target = "detail") {
  card?.parentElement?.querySelectorAll(".hit.on").forEach((x) => x.classList.remove("on"));
  card?.classList.add("on");
  current = id;
  try {
    const f = await invoke("file", { id });
    if (current !== id) return;
    const media = player(f);
    const date = f.taken_at ? `${f.taken_at.replace("T", " ")}${f.date_source ? ` (${f.date_source})` : ""}` : "невідома";
    const facesN = f.faces && f.faces.length;
    $(target).replaceChildren(...[
      el("h2", { text: f.name || f.id }),
      media,
      el("div", { class: "facts" },
        el("span", { text: "Вид" }), el("span", { text: `${KINDS[f.kind] || f.kind}${f.ext ? `, ${f.ext}` : ""}` }),
        el("span", { text: "Дата" }), el("span", { text: date }),
        el("span", { text: "Розмір" }), el("span", { text: `${(f.size / 1048576).toFixed(2)} МБ` }),
        f.width ? [el("span", { text: "Пікселі" }), el("span", { text: `${f.width} × ${f.height}` })] : null,
        facesN ? [el("span", { text: "Облич" }), el("span", { text: String(facesN) })] : null,
        f.sensitive ? [el("span", { text: "Чутливе" }), el("span", { text: "так" })] : null),
      f.labels.length && target !== "view-file" ? el("p", {}, f.labels.map((l) => el("span", { class: "label", text: l.name }))) : null,
      target !== "view-file" && window.openFileView ? el("p", {}, el("a", { text: "Усе про файл: мітки, дата, поруч", onclick: () => window.openFileView(id) })) : null,
      el("h3", { text: "Звідки" }),
      el("pre", { class: "muted", text: f.origins.join("\n") }),
      f.text ? [el("h3", { text: "Текст" }), el("pre", { text: f.text.slice(0, 20000) })] : null,
      f.ocr ? [el("h3", { text: "Текст на зображенні" }), el("pre", { text: String(f.ocr).slice(0, 20000) })] : null,
      speechBlock(f.speech, media && media.tagName !== "IMG" && media.tagName !== "P" ? media : null),
    ].flat(Infinity).filter((x) => x != null));
  } catch (e) {
    $(target).replaceChildren(el("p", { class: "error", text: String(e) }));
  }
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
  $("slice-error").textContent = e ? String(e) : "";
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

// The query the core runs and a slice keeps: the formula and, beside it, the type, dates and place.
function buildQuery() {
  const proposals = $("proposals").checked;
  const sort = $("sort").value;
  if (complex) return { filter: complex, proposals, sort };
  const all = [];
  const { tree, err } = parseToks();
  if (tree && !err) all.push(condOf(tree));
  const kinds = [...document.querySelectorAll("#kinds input:checked")].map((i) => i.value);
  if (kinds.length) all.push({ kind: kinds });
  const from = $("date-from").value.trim(), to = $("date-to").value.trim();
  if (from || to) all.push({ date: { from: from || null, to: to || null } });
  const lat = $("near-lat").value.trim(), lon = $("near-lon").value.trim(), km = $("near-km").value.trim();
  if (lat || lon || km) all.push({ near: { lat, lon, km: km || "1" } });
  return { filter: all.length === 1 ? all[0] : { all }, proposals, sort };
}

function resetFilter() {
  toks = [];
  complex = null;
  document.querySelectorAll("#kinds input").forEach((i) => (i.checked = false));
  for (const id of ["date-from", "date-to", "near-lat", "near-lon", "near-km", "ff-input"]) $(id).value = "";
  $("proposals").checked = false;
  $("sort").value = "newest";
  closeList();
  $("label-panel").hidden = true;
  markFilters();
}

// Put a saved query back into the field and the fields beside it.
function fromQuery(q) {
  resetFilter();
  $("proposals").checked = !!q.proposals;
  $("sort").value = q.sort === "oldest" ? "oldest" : "newest";
  const f = q.filter || { all: [] };
  const top = f.all ? f.all : [f];
  const rest = [];
  for (const c of top) {
    if (c && c.kind) document.querySelectorAll("#kinds input").forEach((i) => (i.checked = c.kind.includes(i.value)));
    else if (c && c.date) { $("date-from").value = c.date.from || ""; $("date-to").value = c.date.to || ""; }
    else if (c && c.near) { $("near-lat").value = c.near.lat; $("near-lon").value = c.near.lon; $("near-km").value = c.near.km; }
    else if (c) rest.push(c);
  }
  try {
    toks = rest.length ? toksOf(rest.length === 1 ? rest[0] : { all: rest }, 0) : [];
  } catch (e) {
    resetFilter();
    complex = q.filter;
    $("proposals").checked = !!q.proposals;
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
  const warn = $("ff-warn");
  if (complex) {
    warn.textContent = "Цей зріз складніший, ніж показує поле (тип, дата чи місце стоять у дужках): він працює як є, а змінити його можна в його файлі або почати новий фільтр.";
    return;
  }
  const { err } = parseToks();
  const unknown = toks.filter((t) => t.t === "unknown").map((t) => `«${t.v}»`);
  warn.textContent = err || (unknown.length
    ? `${unknown.length > 1 ? "Міток" : "Мітки"} ${unknown.join(", ")} немає. Може, вона пишеться інакше?`
    : "");
}

function tokEl(tk, i) {
  const s = el("span", { class: `tok ${tk.t}`, text: tokText(tk) });
  s.dataset.i = i;
  if (tk.t === "op" && tk.v !== "не") s.title = "Клацни, щоб змінити на «" + (tk.v === "і" ? "або" : "і") + "»";
  if (tk.t === "unknown") s.title = "Такої мітки немає";
  if (tk.t === "text") s.title = "Слово всередині файлів";
  s.append(el("span", { class: "x", text: "×", title: "прибрати" }));
  return s;
}

function changed() {
  render();
  runTimer = later(runFilter, 200, runTimer);
}

function tokClick(i, target) {
  const tk = toks[i];
  if (target.classList.contains("x")) { toks.splice(i, 1); return changed(); }
  if (tk.t === "op" && tk.v !== "не") { tk.v = tk.v === "і" ? "або" : "і"; return changed(); }
  if (tk.t === "label" && tk.id) showLabel(tk.id);
}

// ---- the list under the field

function closeList() {
  ffItems = [];
  ffHl = -1;
  $("ff-list").hidden = true;
}

// The choices for the text typed. Labels come from the core; the rest is known at once.
function listFor(text, labels) {
  const q = text.trim().replace(/^#/, "");
  const ql = q.toLowerCase();
  const items = [];
  const ops = OPS.filter(([v]) => v.startsWith(ql));
  const opItems = ops.length ? [{ sec: "Для формули" }, ...ops.map(([v, note]) => ({ tok: { t: v === "(" || v === ")" ? "paren" : "op", v }, note }))] : [];
  const labItems = labels && labels.length ? [{ sec: "Мітки" }, ...labels.map((h) => ({
    tok: { t: "label", id: h.id, name: h.name, hint: h.hint },
    note: countText(h) + (h.twins && !h.hint ? " · є ще мітка з такою назвою" : ""),
  }))] : [];
  if (ops.some(([v]) => v === ql)) items.push(...opItems, ...labItems);
  else items.push(...labItems, ...opItems);
  const exact = (labels || []).some((h) => h.name.toLowerCase() === ql);
  items.push({ sec: "Інше" }, { tok: { t: "text", v: q }, note: "слово всередині файлів" });
  if (!exact) items.push({ tok: { t: "unknown", v: q }, note: "залишити як є (такої мітки немає)" });
  return items;
}

function drawList() {
  const box = $("ff-list");
  if (!ffItems.length) return closeList();
  box.replaceChildren(...ffItems.map((x, i) => {
    if (x.sec) return el("div", { class: "sec", text: x.sec });
    const row = el("div", { class: "it" + (i === ffHl ? " hl" : "") },
      el("span", { class: `tok ${x.tok.t}`, text: tokText(x.tok) }),
      el("span", { class: "n", text: x.note || "" }));
    row.addEventListener("mousedown", (e) => { e.preventDefault(); accept(i); });
    row.addEventListener("mousemove", () => { if (ffHl !== i) { ffHl = i; drawList(); } });
    return row;
  }));
  box.hidden = false;
  const hl = box.querySelector(".hl");
  if (hl) hl.scrollIntoView({ block: "nearest" });
}

const firstChoice = () => ffItems.findIndex((x) => !x.sec);

async function suggest() {
  const text = $("ff-input").value;
  if (!text.trim()) return closeList();
  // what needs no core shows at once; labels join when the core answers
  ffItems = listFor(text, null);
  ffHl = firstChoice();
  drawList();
  const ask = invoke("label_suggest", { text: text.trim().replace(/^#/, ""), limit: 8 }).catch(() => []);
  ffAsk = ask;
  const labels = await ask;
  if (ffAsk !== ask || $("ff-input").value !== text) return;
  ffAsk = null;
  const kept = ffItems[ffHl] && ffItems[ffHl].tok;
  const moved = kept && ffHl !== firstChoice();
  ffItems = listFor(text, labels);
  ffHl = moved ? ffItems.findIndex((x) => x.tok && x.tok.t === kept.t && x.tok.v === kept.v) : firstChoice();
  if (ffHl < 0) ffHl = firstChoice();
  drawList();
}

async function accept(i) {
  const x = ffItems[i];
  if (!x || x.sec) return;
  toks.push({ ...x.tok });
  if (x.tok.t === "label") bump(`l:${x.tok.id}`);
  $("ff-input").value = "";
  $("ff-input").placeholder = "почни писати мітку або «і», «або», «не»…";
  closeList();
  complex = null;
  changed();
  $("ff-input").focus();
}

function moveHl(d) {
  if (!ffItems.length) return;
  let i = ffHl;
  do { i = (i + d + ffItems.length) % ffItems.length; } while (ffItems[i].sec);
  ffHl = i;
  drawList();
}

$("ff-input").addEventListener("input", () => (hintTimer = later(suggest, 120, hintTimer)));
$("ff-input").addEventListener("focus", () => $("ff").classList.add("focus"));
$("ff-input").addEventListener("blur", () => { $("ff").classList.remove("focus"); closeList(); });
$("ff-input").addEventListener("keydown", async (e) => {
  const input = $("ff-input");
  const open = !$("ff-list").hidden;
  if (e.key === "ArrowDown" && open) { e.preventDefault(); moveHl(1); }
  else if (e.key === "ArrowUp" && open) { e.preventDefault(); moveHl(-1); }
  else if ((e.key === "Enter" || e.key === "Tab") && input.value.trim()) {
    e.preventDefault();
    // a label typed and accepted at once: wait for the core's answer so the first choice is the label
    clearTimeout(hintTimer);
    if (!open || ffAsk) await suggest();
    accept(ffHl);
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
$("ff").addEventListener("click", (e) => { if (!e.target.closest(".tok")) $("ff-input").focus(); });
document.querySelectorAll("#ff-pal .tok[data-t]").forEach((p) =>
  p.addEventListener("pointerdown", (e) => { e.preventDefault(); startPress(e, null, { t: p.dataset.t, v: p.dataset.v }, p); }));
document.querySelector("#ff-pal [data-add]").addEventListener("click", () => {
  $("ff-input").value = "";
  $("ff-input").placeholder = "назва мітки…";
  $("ff-input").focus();
});

const plural = (n, one, few, many) => {
  const m10 = n % 10, m100 = n % 100;
  return m10 === 1 && m100 !== 11 ? one : m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14) ? few : many;
};
const filesText = (n) => `${n} ${plural(n, "файл", "файли", "файлів")}`;
const countText = (h) => filesText(h.files) + (h.proposed ? `, ще ${h.proposed} лише в пропозиціях` : "");

async function runFilter() {
  const seq = ++runSeq;
  if (!complex && parseToks().err) {
    // the hint under the field says what is wrong; the files wait for a whole formula
    $("slice-count").textContent = "";
    $("hits").replaceChildren();
    return;
  }
  const query = buildQuery();
  try {
    const r = await invoke("filter_run", { query, limit: HITS_PAGE, offset: 0 });
    if (seq !== runSeq) return;
    sliceError(null);
    const everything = !toks.length && !complex && query.filter.all && !query.filter.all.length;
    $("slice-count").textContent = !r.total ? "Нічого не знайдено" : everything ? `Усього файлів: ${r.total}` : `Знайдено ${r.total}`;
    $("hits").replaceChildren();
    showPage(r, 0, query, seq);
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
  box.append(...r.files.map((h) => hitCard(h, "detail")));
  const next = offset + r.files.length;
  if (next >= r.total || !r.files.length) return;
  let asked = false;
  const load = async () => {
    if (asked) return;
    asked = true;
    more.disabled = true;
    try {
      showPage(await invoke("filter_run", { query, limit: HITS_PAGE, offset: next }), next, query, seq);
    } catch (e) {
      more.replaceWith(el("p", { class: "error", text: String(e) }));
    }
  };
  const more = el("button", { class: "quiet more", text: `Показати ще (${r.total - next})`, onclick: load });
  box.append(more);
  new IntersectionObserver((seen, obs) => {
    if (seen.some((x) => x.isIntersecting)) { obs.disconnect(); load(); }
  }, { root: box }).observe(more);
}

// Labels with one name (left from the old typed labels): merged only when the user presses «Об'єднати».
async function showTwins(done) {
  const box = $("twins");
  const note = done ? [el("p", { class: "muted", text: done })] : [];
  let groups;
  try {
    groups = await invoke("label_twins");
  } catch (e) {
    box.replaceChildren(el("p", { class: "error", text: String(e) }));
    return;
  }
  if (!groups.length) return box.replaceChildren(...note);
  const act = async (cmd, ids, done) => {
    try {
      await invoke(cmd, { ids });
      await showTwins(done);
      runTimer = later(runFilter, 200, runTimer);
    } catch (e) {
      box.append(el("p", { class: "error", text: String(e) }));
    }
  };
  box.replaceChildren(...note,
    el("p", {}, el("strong", { text: "Мітки з однаковою назвою" }),
      el("span", { class: "muted", text: " — лишилися від старих типів. Об'єднати чи ні, вирішуєш ти: сама Скриня нічого не зливає." })),
    ...groups.map((g) => el("div", { class: "twin" },
      el("span", {}, el("strong", { text: g.name }), el("span", { class: "muted", text: ": " + g.labels.map((l) =>
        (l.hint ? `${l.hint}, ` : "") + countText(l)).join("  |  ") })),
      el("button", { text: "Об'єднати", title: "лишиться мітка з найбільшою кількістю файлів, решта файлів і аліасів перейде до неї",
        onclick: () => act("label_merge", g.labels.map((l) => l.id), `«${g.name}»: об'єднано в одну мітку.`) }),
      el("button", { class: "quiet", text: "Це різні", onclick: () => act("label_distinct", g.labels.map((l) => l.id), `«${g.name}»: лишаються різними, більше не пропоную.`) }))));
}

// One label: its words (aliases) and description; aliases are kept in the label's note.
async function showLabel(id) {
  const panel = $("label-panel");
  panel.hidden = false;
  try {
    const l = await invoke("label_info", { id });
    const line = el("p", { class: "error" });
    const input = el("input", { placeholder: "Ще одне слово для цієї мітки (аліас)", spellcheck: "false" });
    const act = async (cmd, args) => {
      try {
        const r = await invoke(cmd, { id, ...args });
        await showLabel(id);
        if (r.still) $("label-panel").append(el("p", { class: "muted", text: "Це слово записане ще й в архіві, тож воно й далі знаходить мітку." }));
        runTimer = later(runFilter, 200, runTimer);
      } catch (e) {
        line.textContent = String(e);
      }
    };
    const addAlias = () => input.value.trim() && act("label_alias_add", { alias: input.value });
    input.addEventListener("keydown", (e) => e.key === "Enter" && addAlias());
    panel.replaceChildren(
      el("div", { class: "row" },
        el("strong", { text: l.name }),
        el("span", { class: "muted", text: `${l.hint ? `${l.hint} · ` : ""}${countText(l)}` }),
        el("button", { class: "quiet", text: "Закрити", onclick: () => (panel.hidden = true) })),
      el("div", { class: "chips" },
        l.aliases.length ? l.aliases.map((a) =>
          el("span", { class: "chip", title: a.in === "note" ? "у нотатці мітки" : "записано в архіві" },
            a.text,
            a.in === "note" ? el("button", { text: "×", title: "прибрати з нотатки", onclick: () => act("label_alias_remove", { alias: a.text }) }) : null))
          : el("span", { class: "muted", text: "Аліасів ще немає." })),
      el("div", { class: "row" }, input, el("button", { text: "Додати аліас", onclick: addAlias })),
      ...(l.description ? [el("p", { class: "muted", text: l.description.slice(0, 400) })] : []),
      line);
  } catch (e) {
    panel.replaceChildren(el("p", { class: "error", text: String(e) }));
  }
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
const TOP_ROWS = 2;

async function loadSlices() {
  if (!$("kinds").childElementCount) {
    $("kinds").replaceChildren(...Object.entries(KINDS).map(([k, name]) =>
      el("label", { class: "muted" }, el("input", { type: "checkbox", value: k, onchange: changed }), ` ${name}`)));
  }
  try {
    const [list, labels] = await Promise.all([invoke("slices_list"), invoke("labels_all").catch(() => allLabels)]);
    allSlices = list;
    allLabels = labels;
    drawTop();
    if (!$("more").hidden) drawMore();
    showTwins();
    const w = await invoke("slices_warnings");
    const bad = list.filter((s) => s.error).map((s) => s.error);
    $("slice-notes").textContent = [
      ...bad,
      w.warnings.length ? `Нотатки міток, які не вдалося застосувати: ${w.warnings.join("; ")}` : "",
    ].filter(Boolean).join(" · ");
    $("slice-notes").title = `Нотатки міток: ${w.notes}\nЗрізи: ${w.slices}`;
  } catch (e) {
    sliceError(e);
  }
  await runFilter();
}

// The row above the field: «Усі файли», then the most used slices and labels, as many as fit in two lines,
// and «Ще…» at the end, which opens all of them.
function drawTop() {
  const items = [
    ...allSlices.filter((s) => !s.error).map((s, i) => ({ use: used[`s:${s.file}`] || 0, kind: 0, i, make: () => sliceChip(s) })),
    ...allLabels.filter((l) => l.files || l.proposed).map((l, i) => ({ use: used[`l:${l.id}`] || 0, kind: 1, i, make: () => labelPick(l) })),
  ].sort((a, b) => b.use - a.use || a.i - b.i || a.kind - b.kind);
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
}
window.addEventListener("resize", () => (fitTimer = later(fitTop, 100, fitTimer)));
let fitTimer = null;

// A label chip above the field or in «Ще…»: a press puts the label into the formula.
function labelPick(l) {
  const chip = el("span", {
    class: "tok label pick", role: "button", tabindex: "0", text: l.hint ? `${l.name} (${l.hint})` : l.name,
    title: countText(l) + (l.twins && !l.hint ? " · є ще мітка з такою назвою" : ""),
  });
  chip.dataset.label = l.id;
  chip.addEventListener("click", () => addLabel(l));
  return chip;
}

function addLabel(l) {
  closeMore();
  if (toks.some((t) => t.t === "label" && t.id === l.id)) return;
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
  const q = $("more-q").value.trim().replace(/^#/, "").toLowerCase();
  const fits = (name) => !q || name.toLowerCase().includes(q);
  const slices = allSlices.filter((s) => !s.error && fits(s.name));
  const labels = allLabels.filter((l) => fits(l.name) || (l.hint && fits(l.hint)));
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
    c.classList.toggle("on", toks.some((t) => t.t === "label" && t.id === c.dataset.label));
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
    $("slice-name").value = s.name;
    $("slice-name").hidden = true;
    markChips();
    runFilter();
    if (s.error) sliceError(s.error);
  } catch (e) {
    sliceError(e);
  }
}

function allFiles() {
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
    openSlice = s;
    sliceError(null);
    $("slice-name").hidden = true;
    await loadSlices();
    $("slice-count").textContent += ` · збережено як «${s.name}»`;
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

function sliceChip(s) {
  const chip = el("span", { class: "slice-chip", role: "button", tabindex: "0", text: s.name, title: s.description || "" });
  chip.dataset.file = s.file;
  // in «Ще…» the panel closes a moment later, so a double-click can still rename
  let closing = null;
  chip.addEventListener("click", () => {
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

for (const id of ["date-from", "date-to", "near-lat", "near-lon", "near-km"]) $(id).addEventListener("input", changed);
$("proposals").addEventListener("change", changed);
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
  } else box.textContent = KINDS[f.kind] || "";
  return box;
}

async function loadPeople() {
  try {
    const g = await invoke("people_groups", { faces: 12 });
    if (g.groups.length) {
      $("people-line").replaceChildren(`Облич: ${g.faces}, замалих: ${g.small}, груп: ${g.groups.length}.`);
    } else {
      $("people-line").replaceChildren(...whyNoPeople(g));
    }
    $("groups").replaceChildren(...g.groups.slice(0, 100).map(groupCard));
  } catch (e) {
    $("people-line").textContent = String(e);
  }
}

// No groups yet: say what is missing and what to press, from what the core and the work last said.
let peopleTimer = null;
function loadPeoplePaced() {
  if (peopleTimer) return;
  peopleTimer = setTimeout(() => { peopleTimer = null; loadPeople(); }, 3000);
}

function whyNoPeople(g) {
  const note = (lastWork.notes || {}).faces;
  if (!g.pictures) return [el("p", { text: "В архіві ще немає фото, тож і облич шукати ніде." })];
  if (!g.model)
    return [
      el("p", { text: `Груп облич ще немає, бо не встановлено модель облич. Без неї Скриня не бачить облич на ${g.pictures} фото.` }),
      el("button", { text: "Встановити в «Налаштуваннях»", onclick: openSettings }),
    ];
  if (note) return [el("p", { class: "error", text: `Модель облич не спрацювала: ${note}` })];
  if (paused)
    return [
      el("p", { text: `Модель облич є, але фонова робота на паузі, тож обличчя ще не шукаються (чекають ${g.waiting} фото).` }),
      el("button", { text: "Почати фонову роботу", onclick: async () => {
        try {
          paused = await invoke("work_pause", { pause: false });
          $("pause").textContent = paused ? "Продовжити" : "Призупинити";
          fill($("work-gate"));
          fill($("summary-gate"));
          loadPeople();
        } catch (e) { $("people-line").textContent = String(e); }
      } }),
    ];
  if ((lastWork.notes || {}).battery && g.waiting)
    return [el("p", { text: `Шукати обличчя почну, коли комп'ютер буде від мережі (чекають ${g.waiting} фото). Або дозволь роботу від батареї в «Налаштуваннях».` })];
  if (g.waiting)
    return [el("p", { text: `Шукаю обличчя: лишилось ${g.waiting} фото. Групи з'являться тут самі, щойно перші обличчя знайдуться.` })];
  if (g.faces) return [el("p", { text: `Облич знайдено ${g.faces}, групи складаються. Вкладка оновиться сама.` })];
  return [el("p", { text: `На ${g.pictures} фото облич не знайшлося.` })];
}

function groupCard(grp) {
  const input = el("input", { placeholder: grp.person ? "Інше ім'я для всієї групи" : "Хто це?", spellcheck: "false" });
  const name = async () => {
    if (!input.value.trim()) return;
    try {
      await invoke("name_group", { number: grp.number, name: input.value });
      loadPeople();
    } catch (e) {
      $("people-line").textContent = String(e);
    }
  };
  input.addEventListener("keydown", (e) => e.key === "Enter" && name());
  const hints = grp.hints.map((h) => `можливо, ${h.name}`).join("; ");
  return el("div", { class: "group" },
    el("strong", { text: grp.person || `Група ${grp.number}` }),
    el("span", { class: "muted", text: `  облич ${grp.count}${grp.proposals ? `, нових пропозицій ${grp.proposals}` : ""}${hints ? `; ${hints}` : ""}` }),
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
                    loadPeople();
                  } catch (e) {
                    $("people-line").textContent = String(e);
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
// nothing the model hears afterwards overwrites it, and the accurate reading is only offered beside it
// («Взяти»). A phrase he has clicked into is not changed under the cursor.

let dictating = false;
let savedTxt = null;
let tail = null;

function phraseRow(start, end, text, cls) {
  const row = el("div", { class: "seg-row" });
  const p = el("p", { class: `seg ${cls || ""}`, contenteditable: "true", spellcheck: "false", text });
  p.dataset.start = start;
  p.dataset.end = end ?? start;
  p.addEventListener("input", () => {
    if (!noteMode) {
      p.classList.add("mine");
      p.classList.remove("tail");
      p.title = "Виправлено тобою: модель цю фразу не змінює";
    }
    edited();
  });
  // a phrase being clicked into keeps still; what was heard meanwhile is put in when the cursor leaves
  p.addEventListener("blur", () => {
    if (p.dataset.heard !== undefined && !p.classList.contains("mine")) p.textContent = p.dataset.heard;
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
  else p.textContent = text;
  return true;
}

function offer(p, text) {
  if (p.textContent.trim() === text.trim()) return;
  const row = p.parentElement;
  row.querySelector(".suggest")?.remove();
  const box = el("div", { class: "suggest muted small" }, "Модель почула: «", text, "» ",
    el("button", { class: "quiet", text: "Взяти", onclick: () => {
      p.textContent = text;
      p.classList.remove("mine");
      p.title = "";
      box.remove();
      edited();
    } }),
    el("button", { class: "quiet", text: "Лишити моє", onclick: () => box.remove() }));
  row.append(box);
}

// the text as it stands, with the user's edits: phrases more than 3 s apart start a new paragraph
function dictationText() {
  let out = "";
  let last = null;
  for (const p of $("phrases").querySelectorAll(".seg")) {
    const t = p.textContent.trim();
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
  try {
    if (noteMode) {
      if (!savedTxt) {
        if (!text.trim()) return;
        savedTxt = await invoke("note_save", { text });
        $("saved").textContent = `Збережено: ${savedTxt}`;
      } else {
        const there = await invoke("note_put", { txt: savedTxt, text });
        $("saved").textContent = there ? `Збережено: ${savedTxt}` : "Нотатка порожня, тож її файлу немає.";
      }
    } else if (savedTxt) {
      await invoke("dictate_rewrite", { txt: savedTxt, text });
      $("saved").textContent = `Збережено: ${savedTxt}`;
    }
  } catch (e) {
    $("saved").textContent = String(e);
  }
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
  savedTxt = null;
  $("saved").textContent = "";
}

async function startVoice() {
  await leaveNote();
  noteMode = false;
  clearNote();
  $("dictate-line").textContent = "Завантажую модель…";
  await invoke("dictate_start", { language: $("language").value.trim() || null });
  dictating = true;
  $("mic").textContent = "Зупинити";
}

async function stopVoice() {
  $("dictate-line").textContent = "Дочитую останню фразу…";
  const r = await invoke("dictate_stop");
  dictating = false;
  $("mic").textContent = "Почати диктування";
  $("dictate-line").textContent = `Записано ${clock(r.seconds)}${r.full ? " (досягнуто межі в годину)" : ""}. Текст і далі можна правити, він зберігається сам.`;
  if (r.wav) {
    savedTxt = r.txt;
    $("saved").textContent = `Збережено: ${r.txt}`;
    // the last phrase's event may come just after: then keep the user's edits in the saved text
    setTimeout(() => { if ($("phrases").querySelector(".seg.mine")) keep(); }, 500);
  } else $("saved").textContent = "Нічого не сказано, нічого не збережено.";
}

$("mic").addEventListener("click", async () => {
  $("mic").disabled = true;
  try {
    if (!dictating) await startVoice();
    else await stopVoice();
  } catch (e) {
    $("dictate-line").textContent = String(e);
  }
  $("mic").disabled = false;
});

listen("dictation", ({ payload: d }) => {
  if (storyRecording) return storyDictation(d);
  if (d.event === "listening") $("dictate-line").textContent = `Слухаю: ${d.device || "мікрофон"}`;
  else if (d.event === "draft") {
    if (!tail) tail = phraseRow(d.start, d.start, d.text, "tail");
    else heard(tail, d.text);
  } else if (d.event === "final") {
    const ph = d.phrase;
    if (tail) {
      // the accurate reading of the tail's phrase: in its place, or offered beside the user's own words
      tail.dataset.start = ph.start;
      tail.dataset.end = ph.end;
      tail.classList.remove("tail");
      if (!heard(tail, ph.text)) offer(tail, ph.text);
      tail = null;
    } else phraseRow(ph.start, ph.end, ph.text);
  } else if (d.event === "error") $("dictate-line").textContent = `Помилка моделі: ${d.error}`;
});

// ---------------------------------------------------------------- stories about an import batch

// The story shown: {batch, name}. Its cards change nothing until «Так»; «Ні» is remembered.
const story = { batch: null, name: null };
let storyRecording = false;

function storyError(e) {
  $("story-error").textContent = e ? String(e) : "";
}

async function tellAbout(batch) {
  showTab("story");
  await loadBatches();
  selectBatch(batch);
}

let batches = [];
async function loadBatches() {
  try {
    batches = (await invoke("story_batches")).batches || [];
  } catch (e) {
    storyError(e);
    return;
  }
  $("batch-list").replaceChildren(...batches.map((b) => el("button", {
    class: b.id === story.batch ? "on" : "",
    onclick: () => selectBatch(b.id),
    title: b.stories.length ? "є розповідь" : null,
  }, `${b.folder || "Імпорт"} · ${(b.started || "").slice(0, 10)} · ${b.files} файлів`, b.stories.length ? icon("mic") : null)));
  if (!batches.length) $("batch-list").append(el("p", { class: "muted", text: "Імпортів ще не було." }));
  else if (story.batch == null) selectBatch(batches[0].id);
}

function selectBatch(id) {
  story.batch = id;
  story.name = null;
  storyError();
  const b = batches.find((x) => x.id === id);
  document.querySelectorAll("#batch-list button").forEach((x, i) => x.classList.toggle("on", batches[i]?.id === id));
  $("story-batch").textContent = b ? `Пачка «${b.folder || "Імпорт"}» від ${(b.started || "").slice(0, 16).replace("T", " ")}: ${b.files} файлів.` : "";
  $("story-tell").hidden = false;
  $("story-note").hidden = true;
  fill($("story-cards"),);
  $("story-others").replaceChildren(...(b?.stories || []).map((n) => el("button", { text: n, onclick: () => openStory(n) })));
  if (b && b.stories.length) openStory(b.stories[0]);
}

$("story-mic").addEventListener("click", async () => {
  const mic = $("story-mic");
  mic.disabled = true;
  storyError();
  try {
    if (!storyRecording) {
      $("story-live").replaceChildren();
      $("story-live").hidden = false;
      $("story-line").textContent = "Завантажую модель…";
      storyRecording = true;
      await invoke("dictate_start", { language: null });
      mic.classList.add("on");
      mic.replaceChildren(icon("square"), "Готово");
    } else {
      $("story-line").textContent = "Дочитую останню фразу й зберігаю…";
      const s = await invoke("story_stop", { batch: story.batch });
      storyRecording = false;
      mic.classList.remove("on");
      mic.replaceChildren(icon("mic"), "Розкажи, що це за подія");
      $("story-draft").textContent = "";
      $("story-live").hidden = true;
      $("story-line").textContent = "";
      await loadBatches();
      openStory(s.name);
    }
  } catch (e) {
    storyRecording = false;
    mic.classList.remove("on");
    mic.replaceChildren(icon("mic"), "Розкажи, що це за подія");
    $("story-line").textContent = "";
    storyError(e);
  }
  mic.disabled = false;
});

function storyDictation(d) {
  if (d.event === "listening") $("story-line").textContent = `Слухаю: ${d.device || "мікрофон"}`;
  else if (d.event === "draft") $("story-draft").textContent = d.text;
  else if (d.event === "final") {
    $("story-draft").textContent = "";
    $("story-live").append(el("p", { text: d.phrase.text }));
  } else if (d.event === "error") $("story-line").textContent = `Помилка моделі: ${d.error}`;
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
            await invoke("story_edit", { name: s.name, body: area.value });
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
    s.events.length ? el("p", {}, "Події: ", s.events.map((n) => el("span", { class: "label", text: n }))) : null,
    s.waiting ? null : el("button", { class: "quiet", text: "Редагувати", onclick: () => storyView(s, true) }));
}

function heardInStory(cues) {
  const parts = [];
  for (const d of cues.days || []) parts.push(d.heard);
  for (const n of cues.named || []) parts.push(n.names.join(" / "));
  return parts.length ? `Почула в розповіді: ${parts.join("; ")}.` : "У розповіді не знайшлося дат, місць чи міток, які вже є в архіві: картки лише з графів.";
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
  if (p.kind === "together") title = p.told ? `Ці ${n} фото, про які ти розповідав, схожі на одну подію` : `Ці ${n} фото схожі на одну подію`;
  else if (named) title = `${n} фото пасують до події «${ev.name}»`;
  else title = `${n} фото пасують до давнішого виходу${ev.from ? ` ${ev.from}${ev.to && ev.to !== ev.from ? `–${ev.to}` : ""}` : ""} (${ev.files} фото, ще без назви)`;
  const nameInput = named ? null : el("input", { placeholder: "Назва події", spellcheck: "false" });
  if (nameInput && p.name) nameInput.value = p.name;
  const line = el("p", { class: "muted small" });
  const node = el("div", { class: "card" },
    el("h4", { text: title }),
    p.why.length ? el("ul", {}, p.why.map((w) => el("li", { text: w }))) : null,
    el("div", { class: "photos" }, (p.photos || []).map((h) => photoTile(h, ticked))),
    n > (p.photos || []).length ? el("p", { class: "muted small", text: `і ще ${n - p.photos.length} (вони теж відмічені)` }) : null,
    ev.photos && ev.photos.length ? el("div", { class: "old" }, el("p", { class: "muted small", text: named ? "Подія зараз:" : "Давніший вихід:" }),
      el("div", { class: "photos" }, ev.photos.map((h) => el("div", { class: "ph" },
        picture(h))))) : null,
    el("div", { class: "row" },
      nameInput,
      el("button", { text: "Так", onclick: async (e) => {
        e.target.disabled = true;
        try {
          const r = await invoke("story_accept", { name: story.name, key: p.key, files: [...ticked], eventName: nameInput ? nameInput.value : "" });
          storyView(r.story, false);
          showCards(r, `Додано ${r.accepted.files} фото до події «${r.accepted.name}».`);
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
    r.waiting ? null : el("p", { class: "muted story-heard", text: heardInStory(r.cues || {}) }),
    r.waiting ? null : el("p", { class: "muted small", text: "Нічого не зміниться, доки ти не скажеш «Так». Зніми галочки з фото, які не підходять." }),
    list.map(card),
    !r.waiting && !list.length ? el("p", { class: "muted", text: "Пропозицій немає." }) : null);
}

// ---------------------------------------------------------------- start

(async () => {
  const s = await invoke("settings");
  if (s.data) $("data").value = s.data;
  $("recent").replaceChildren(
    ...(s.recent || []).map((r) => el("button", { text: r, onclick: () => { $("data").value = r; openArchive(false); } }))
  );
  if (s.data) openArchive(false);
  // no archive yet: the folder is chosen in «Налаштування»
  else openSettings();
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
  toastTimer = setTimeout(() => ($("toast").hidden = true), 15000);
}

async function addPaths(paths) {
  if (!paths || !paths.length) return;
  toast("Додаю в архів…");
  try {
    await invoke("import_paths", { paths });
  } catch (e) {
    toast(String(e));
  }
}

// a typed note: opens at once, empty, with the cursor in it; it keeps itself as it is typed
async function newTextNote() {
  await leaveNote(true);
  showTab("dictate");
  noteMode = true;
  clearNote();
  $("dictate-line").textContent = "Нова нотатка. Пиши: вона зберігається сама в папку «Нотатки» архіву, а порожня не лишається.";
  const p = phraseRow(0, 0, "", "");
  p.previousSibling.remove(); // a typed note has no time in a recording
  p.dataset.placeholder = "Пиши тут…";
  p.focus();
}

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
      $("dictate-line").textContent = String(e);
    }
    $("mic").disabled = false;
  },
  text: newTextNote,
  space: () => toast("Простори будуть пізніше: поки що все лежить в одному архіві."),
};
for (const b of document.querySelectorAll(".fab-action")) {
  b.addEventListener("click", async () => {
    fabOpen(false);
    try {
      await fabActions[b.dataset.act]();
    } catch (e) {
      toast(String(e));
    }
  });
}

// files and folders dropped anywhere on the window are added the same way
try {
  window.__TAURI__.webview.getCurrentWebview().onDragDropEvent(({ payload: d }) => {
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
    toast(`Не вдалося перейти на весь екран: ${e}`);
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

// Folders open in place (their files and folders under them); a folder's files also show at the right.
const treeOpen = new Set();

function treeShown(open) {
  document.body.classList.toggle("tree-open", open);
}
$("tree-toggle").addEventListener("click", () => treeShown(!document.body.classList.contains("tree-open")));
$("tree-backdrop").addEventListener("click", () => treeShown(false));

async function treeList(dir, box) {
  let r;
  try {
    r = await invoke("folder_list", { dir });
  } catch (e) {
    return fill(box, el("p", { class: "error small", text: String(e) }));
  }
  const rows = [];
  for (const f of r.folders) {
    const kids = el("div", { class: "tree-kids" });
    kids.hidden = !treeOpen.has(f.path);
    const row = el("div", { class: `tree-item folder${treeOpen.has(f.path) ? " open" : ""}`, title: f.path },
      el("span", { class: "arrow", text: "▸" }), el("span", { class: "nm", text: f.name }), el("span", { class: "count", text: String(f.files) }));
    row.addEventListener("click", () => {
      const open = !treeOpen.has(f.path);
      if (open) treeOpen.add(f.path); else treeOpen.delete(f.path);
      row.classList.toggle("open", open);
      kids.hidden = !open;
      if (open) treeList(f.path, kids);
      openFolder(f.path);
    });
    if (treeOpen.has(f.path)) treeList(f.path, kids);
    rows.push(row, kids);
  }
  for (const h of r.files) {
    rows.push(el("div", { class: "tree-item file", title: h.disk_name, onclick: () => {
      treeShown(false);
      window.openFileView(h.id);
    } }, el("span", { class: "arrow" }), el("span", { class: "nm", text: h.disk_name })));
  }
  if (!rows.length && !dir) rows.push(el("p", { class: "muted small", text: "В архіві ще немає файлів. Додай їх через «+» або перетягни у вікно." }));
  fill(box, ...rows);
}

function loadTree() {
  treeList("", $("tree-root"));
}

// a folder's own files at the right, as a gallery
function openFolder(path) {
  openView(async (v) => {
    try {
      const r = await invoke("folder_list", { dir: path });
      const files = r.files.map((h) => ({ ...h, name: h.disk_name }));
      fill(v, backLink("Назад"), el("h2", { text: path.split("/").pop() || "Архів" }),
        el("p", { class: "muted", text: `${path} · файлів тут: ${files.length}, папок: ${r.folders.length}` }),
        files.length ? gallery(files, false) : null);
    } catch (e) {
      fill(v, el("p", { class: "error", text: String(e) }));
    }
  }, { tab: currentTab() === "view" ? "archive" : currentTab() });
}

// «Куди класти нові файли»: kept as soon as it is typed or picked
async function loadPlace() {
  try {
    $("new-place").value = await invoke("new_files_folder", { folder: null });
    const r = await invoke("folder_list", { dir: "" });
    fill($("new-place-list"), ...r.folders.map((f) => el("option", { value: f.path })));
    $("settings-place").hidden = false;
    $("settings-bin").hidden = false;
  } catch (e) {
    $("settings-place").hidden = true;
    $("settings-bin").hidden = true;
  }
}
// the bin is a tab of its own; Settings only leads there
$("open-bin").addEventListener("click", () => { showTab("trash"); window.onPage("trash"); });
$("new-place").addEventListener("change", async () => {
  try {
    const kept = await invoke("new_files_folder", { folder: $("new-place").value });
    $("new-place").value = kept;
    $("new-place-line").textContent = kept ? `Нові файли лягатимуть у «${kept}».` : "Нові файли лягатимуть у корінь архіву.";
  } catch (e) {
    $("new-place-line").textContent = String(e);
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
  const set = [...d.querySelectorAll("input")].some((i) => (i.type === "checkbox" ? i.checked && i.id !== "proposals" : i.value.trim()));
  d.classList.toggle("set", set);
}
document.querySelector("details.filters")?.addEventListener("input", markFilters);
document.querySelector("details.filters")?.addEventListener("change", markFilters);
