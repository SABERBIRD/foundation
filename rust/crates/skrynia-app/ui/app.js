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
  document.querySelectorAll("header nav button").forEach((x) => x.classList.toggle("on", x.dataset.tab === name));
  document.querySelectorAll(".tab").forEach((t) => t.classList.toggle("on", t.id === name));
}

for (const b of document.querySelectorAll("header nav button")) {
  b.addEventListener("click", () => {
    showTab(b.dataset.tab);
    if (b.dataset.tab === "search" && !$("hits").childElementCount) find();
    if (b.dataset.tab === "people") loadPeople();
    if (b.dataset.tab === "slices") loadSlices();
    if (window.onPage) window.onPage(b.dataset.tab);
    if (b.dataset.tab === "story") loadBatches();
  });
}

// «Налаштування» from anywhere (a shortcut button where a missing setting is the reason)
function openSettings() {
  document.querySelector('header nav button[data-tab="setup"]').click();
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
    const tell = () => (r.batch ? el("button", { text: "🎙 Розкажи, що це за подія", onclick: () => { $("toast").hidden = true; tellAbout(r.batch); } }) : null);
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
let findSerial = 0;

async function find() {
  const mine = ++findSerial;
  const words = $("words").value;
  $("hits").replaceChildren(el("p", { class: "muted", text: "Шукаю…" }));
  try {
    const page = await invoke("search_page", { words, offset: 0, limit: HITS_PAGE });
    if (mine !== findSerial) return;
    $("hits").replaceChildren();
    if (!page.total) return $("hits").append(el("p", { class: "muted", text: "Нічого не знайдено." }));
    $("hits").append(el("p", { class: "muted count", text: `${words.trim() ? "Знайдено" : "Усього файлів"}: ${page.total}` }));
    showHits(page, words, mine);
  } catch (e) {
    if (mine === findSerial) $("hits").replaceChildren(el("p", { class: "error", text: String(e) }));
  }
}

// Shows one page from the core, then a button (and a scroll watcher) that asks the core for the next.
function showHits(page, words, mine) {
  if (mine !== findSerial) return;
  const box = $("hits");
  box.querySelector(".more")?.remove();
  box.append(...page.hits.map((h) => hitCard(h, "detail")));
  const next = page.offset + page.hits.length;
  if (next >= page.total || !page.hits.length) return;
  let asked = false;
  const load = async () => {
    if (asked) return;
    asked = true;
    more.disabled = true;
    try {
      showHits(await invoke("search_page", { words, offset: next, limit: HITS_PAGE }), words, mine);
    } catch (e) {
      more.replaceWith(el("p", { class: "error", text: String(e) }));
    }
  };
  const more = el("button", { class: "quiet more", text: `Показати ще (${page.total - next})`, onclick: load });
  box.append(more);
  new IntersectionObserver((seen, obs) => {
    if (seen.some((s) => s.isIntersecting)) { obs.disconnect(); load(); }
  }, { root: box }).observe(more);
}

function picture(h) {
  return h.thumb ? el("img", { src: convertFileSrc(h.thumb), loading: "lazy", decoding: "async", alt: "" }) : KINDS[h.kind] || h.kind;
}

function hitCard(h, target) {
  return el("div", { class: "hit", onclick: (e) => openFile(h.id, e.currentTarget, target) },
    el("div", { class: "thumb" }, picture(h)),
    el("div", { class: "name", text: h.name, title: h.rel }));
}

$("find").addEventListener("click", find);
$("words").addEventListener("keydown", (e) => e.key === "Enter" && find());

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
      target !== "view-file" && window.openFileView ? el("p", {}, el("a", { text: "Усе про файл: мітки, дата, поруч →", onclick: () => window.openFileView(id) })) : null,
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

// The labels picked into the three groups: «і» (all), «або» (any), «без» (not). Each is {id, name, branch}.
const pick = { all: [], any: [], not: [] };
let openSlice = null; // {file, name} of the slice shown, when one is open
let complex = null; // a saved filter too nested for the three groups: run as it is, changed in its file
let runSeq = 0;
let runTimer = null;
let hintTimer = null;

function later(fn, ms, timer) {
  clearTimeout(timer);
  return setTimeout(fn, ms);
}

function sliceError(e) {
  $("slice-error").textContent = e ? String(e) : "";
}

function leafOf(l) {
  return { label: l.name, id: l.id };
}

// The query the core runs and a slice keeps.
function buildQuery() {
  const proposals = $("proposals").checked;
  const sort = $("sort").value;
  if (complex) return { filter: complex, proposals, sort };
  const all = pick.all.map(leafOf);
  if (pick.any.length) all.push({ any: pick.any.map(leafOf) });
  if (pick.not.length) all.push({ not: { any: pick.not.map(leafOf) } });
  const kinds = [...document.querySelectorAll("#kinds input:checked")].map((i) => i.value);
  if (kinds.length) all.push({ kind: kinds });
  const from = $("date-from").value.trim(), to = $("date-to").value.trim();
  if (from || to) all.push({ date: { from: from || null, to: to || null } });
  const lat = $("near-lat").value.trim(), lon = $("near-lon").value.trim(), km = $("near-km").value.trim();
  if (lat || lon || km) all.push({ near: { lat, lon, km: km || "1" } });
  return { filter: { all }, proposals, sort };
}

function resetFilter() {
  pick.all = []; pick.any = []; pick.not = [];
  complex = null;
  document.querySelectorAll("#kinds input").forEach((i) => (i.checked = false));
  for (const id of ["date-from", "date-to", "near-lat", "near-lon", "near-km", "label-word"]) $(id).value = "";
  $("proposals").checked = false;
  $("sort").value = "newest";
  $("label-hints").replaceChildren();
  $("label-panel").hidden = true;
}

// Put a saved query back into the three groups and the fields; a filter nested deeper is kept whole.
function fromQuery(q) {
  resetFilter();
  $("proposals").checked = !!q.proposals;
  $("sort").value = q.sort === "oldest" ? "oldest" : "newest";
  const isLeaf = (c) => c && c.id && (c.label || c.person || c.place);
  const item = (c) => ({ id: c.id, name: c.label || c.person || c.place });
  const top = q.filter && q.filter.all ? q.filter.all : [q.filter];
  let ok = true;
  for (const c of top) {
    if (isLeaf(c)) pick.all.push(item(c));
    else if (c && c.any && c.any.every(isLeaf) && !pick.any.length) pick.any = c.any.map(item);
    else if (c && c.not && isLeaf(c.not)) pick.not.push(item(c.not));
    else if (c && c.not && c.not.any && c.not.any.every(isLeaf)) pick.not.push(...c.not.any.map(item));
    else if (c && c.kind) document.querySelectorAll("#kinds input").forEach((i) => (i.checked = c.kind.includes(i.value)));
    else if (c && c.date) { $("date-from").value = c.date.from || ""; $("date-to").value = c.date.to || ""; }
    else if (c && c.near) { $("near-lat").value = c.near.lat; $("near-lon").value = c.near.lon; $("near-km").value = c.near.km; }
    else ok = false;
  }
  if (!ok) {
    resetFilter();
    complex = q.filter;
    $("proposals").checked = !!q.proposals;
    $("sort").value = q.sort === "oldest" ? "oldest" : "newest";
  }
  showGroups();
}

function showGroups() {
  const names = { all: "g-all", any: "g-any", not: "g-not" };
  for (const [g, id] of Object.entries(names)) {
    $(id).replaceChildren(...pick[g].map((l, i) =>
      el("span", { class: "chip", title: l.branch || "", onclick: () => showLabel(l.id) },
        l.name,
        el("button", { text: "×", title: "прибрати", onclick: (e) => { e.stopPropagation(); pick[g].splice(i, 1); changed(); } }))));
  }
  if (complex) $("g-all").replaceChildren(el("span", { class: "muted", text: "Цей зріз складніший, ніж показують три групи: він працює як є, а змінити його можна в його файлі або почати новий фільтр." }));
}

function changed() {
  showGroups();
  runTimer = later(runFilter, 200, runTimer);
}

async function runFilter() {
  const seq = ++runSeq;
  const query = buildQuery();
  if (query.filter.all && !query.filter.all.length) {
    sliceError(null);
    $("slice-count").textContent = "Напиши мітку, людину чи місце й додай через «і», «або» чи «без».";
    $("slice-hits").replaceChildren();
    return;
  }
  try {
    const r = await invoke("filter_run", { query, limit: 300 });
    if (seq !== runSeq) return;
    sliceError(null);
    $("slice-count").textContent = r.total > r.files.length ? `Знайдено ${r.total}, показано ${r.files.length}` : `Знайдено ${r.total}`;
    $("slice-hits").replaceChildren(...r.files.map((h) => hitCard(h, "slice-detail")));
  } catch (e) {
    if (seq !== runSeq) return;
    sliceError(e);
    $("slice-count").textContent = "";
  }
}

async function showHints() {
  const text = $("label-word").value;
  if (!text.trim()) return $("label-hints").replaceChildren();
  try {
    const hints = await invoke("label_suggest", { text, limit: 8 });
    if ($("label-word").value !== text) return;
    const add = (g, h) => {
      if (![...pick.all, ...pick.any, ...pick.not].some((l) => l.id === h.id)) pick[g].push({ id: h.id, name: h.name, branch: h.branch });
      $("label-word").value = "";
      $("label-hints").replaceChildren();
      complex = null;
      changed();
    };
    $("label-hints").replaceChildren(...(hints.length ? hints.map((h) =>
      el("div", { class: "label-hint" },
        el("span", { class: "what" },
          el("strong", { text: h.name }),
          h.alias ? el("span", { class: "muted", text: ` (${h.alias})` }) : null,
          el("span", { class: "muted", text: `  ${h.branch || ""} · файлів ${h.files}` })),
        el("button", { text: "і", title: "мають бути всі ці мітки", onclick: () => add("all", h) }),
        el("button", { text: "або", title: "хоч одна з цих міток", onclick: () => add("any", h) }),
        el("button", { text: "без", title: "файли без цієї мітки", onclick: () => add("not", h) })))
      : [el("p", { class: "muted", text: "Такої мітки немає." })]));
  } catch (e) {
    sliceError(e);
  }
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
        el("span", { class: "muted", text: `${l.branch || ""} · файлів ${l.files}` }),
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

async function loadSlices() {
  if (!$("kinds").childElementCount) {
    $("kinds").replaceChildren(...Object.entries(KINDS).map(([k, name]) =>
      el("label", { class: "muted" }, el("input", { type: "checkbox", value: k, onchange: changed }), ` ${name}`)));
  }
  try {
    const list = await invoke("slices_list");
    $("slice-list").replaceChildren(...(list.length ? list.map((s) => s.error
      ? el("p", { class: "error small", text: s.error })
      : el("button", { text: s.name, title: s.description || "", class: openSlice && openSlice.file === s.file ? "on" : "", onclick: () => loadSlice(s.file) }))
      : [el("p", { class: "muted small", text: "Ще жодного. Збери фільтр і збережи його під назвою." })]));
    const w = await invoke("slices_warnings");
    $("slice-notes").textContent = w.warnings.length ? `Нотатки міток, які не вдалося застосувати: ${w.warnings.join("; ")}` : "";
    $("slice-notes").title = `Нотатки міток: ${w.notes}\nЗрізи: ${w.slices}`;
  } catch (e) {
    sliceError(e);
  }
  await runFilter();
}

async function loadSlice(file) {
  try {
    const s = await invoke("slice_open", { file });
    openSlice = { file: s.file, name: s.name };
    fromQuery(s);
    $("slice-name").value = s.name;
    loadSlices();
    if (s.error) sliceError(s.error);
  } catch (e) {
    sliceError(e);
  }
}

$("slice-new").addEventListener("click", () => {
  openSlice = null;
  resetFilter();
  $("slice-name").value = "";
  loadSlices();
  showGroups();
});

$("slice-save").addEventListener("click", async () => {
  const name = $("slice-name").value.trim();
  if (!name) return sliceError("Дай зрізу назву.");
  // the slice shown is saved over only under its own name; any other name makes a new slice
  const over = openSlice && openSlice.name.toLowerCase() === name.toLowerCase() ? openSlice.file : null;
  try {
    const s = await invoke("slice_save", { name, query: buildQuery(), over });
    openSlice = s;
    sliceError(null);
    await loadSlices();
    $("slice-count").textContent += ` · збережено як «${s.name}»`;
  } catch (e) {
    sliceError(e);
  }
});

$("label-word").addEventListener("input", () => (hintTimer = later(showHints, 150, hintTimer)));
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
    text: `${b.folder || "Імпорт"} · ${(b.started || "").slice(0, 10)} · ${b.files} файлів${b.stories.length ? " · 🎙" : ""}`,
  })));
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
      mic.textContent = "⏹ Готово";
    } else {
      $("story-line").textContent = "Дочитую останню фразу й зберігаю…";
      const s = await invoke("story_stop", { batch: story.batch });
      storyRecording = false;
      mic.classList.remove("on");
      mic.textContent = "🎙 Розкажи, що це за подія";
      $("story-draft").textContent = "";
      $("story-live").hidden = true;
      $("story-line").textContent = "";
      await loadBatches();
      openStory(s.name);
    }
  } catch (e) {
    storyRecording = false;
    mic.classList.remove("on");
    mic.textContent = "🎙 Розкажи, що це за подія";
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

function heard(cues) {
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
    r.waiting ? null : el("p", { class: "muted story-heard", text: heard(r.cues || {}) }),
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
      fill(v, backLink("← Назад"), el("h2", { text: path.split("/").pop() || "Архів" }),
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
  } catch (e) {
    $("settings-place").hidden = true;
  }
}
$("new-place").addEventListener("change", async () => {
  try {
    const kept = await invoke("new_files_folder", { folder: $("new-place").value });
    $("new-place").value = kept;
    $("new-place-line").textContent = kept ? `Нові файли лягатимуть у «${kept}».` : "Нові файли лягатимуть у корінь архіву.";
  } catch (e) {
    $("new-place-line").textContent = String(e);
  }
});

// «Перекласти все в корінь»: a preview first; the files move only on the confirmation under it
$("to-root-look").addEventListener("click", async () => {
  const box = $("to-root-preview");
  fill(box, el("p", { class: "muted", text: "Дивлюся…" }));
  let r;
  try {
    r = await invoke("to_root_preview");
  } catch (e) {
    return fill(box, el("p", { class: "error", text: String(e) }));
  }
  if (!r.files) return fill(box, el("p", { class: "muted", text: "У папках «рік/місяць» файлів немає: перекладати нічого." }));
  const line = el("p", { class: "muted" });
  const go = el("button", { text: `Перекласти ${r.files} файлів у корінь`, onclick: async () => {
    go.disabled = true;
    line.textContent = "Перекладаю… Фонова робота тим часом чекає.";
    try {
      const done = await invoke("to_root_apply", { expected: r.files });
      fill(box, el("p", { text: `Готово: перекладено ${done.moved} файлів, прибрано порожніх папок: ${done.folders_removed}.` }));
      loadTree();
    } catch (e) {
      go.disabled = false;
      line.className = "error";
      line.textContent = String(e);
    }
  } });
  const renamed = r.renamed || [];
  fill(box,
    el("p", { text: `Переїдуть ${r.files} файлів із ${r.folders.length} папок.` }),
    el("details", {}, el("summary", { text: "З яких папок" }),
      el("p", { class: "small" }, r.folders.map((f) => `${f.folder}: ${f.files}`).join(", "))),
    renamed.length ? el("details", {}, el("summary", { text: `Ім'я вже зайняте, тож отримають номер: ${renamed.length}` }),
      el("pre", { class: "small", text: renamed.slice(0, 200).map((x) => `${x.from} → ${x.to}`).join("\n") + (renamed.length > 200 ? `\n… і ще ${renamed.length - 200}` : "") })) : null,
    el("details", {}, el("summary", { text: "Приклади" }),
      el("pre", { class: "small", text: r.sample.map((x) => `${x.from} → ${x.to}`).join("\n") })),
    el("p", { class: "muted small", text: "Нічого не перезаписується. Якщо щось не вдасться, усі файли повернуться на місця, а архів лишиться як був. Порожні старі папки приберуться." }),
    el("div", { class: "row" }, go), line);
});
