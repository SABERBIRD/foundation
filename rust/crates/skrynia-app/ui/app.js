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

function facts(target, pairs) {
  target.replaceChildren(...pairs.flatMap(([k, v]) => [el("span", { text: k }), el("span", { text: String(v) })]));
}

const KINDS = { image: "фото", video: "відео", audio: "звук", document: "документ", archive: "архів", other: "інше" };
const STEPS = { parse: "Читання файлів", ocr: "Текст на фото", faces: "Обличчя", speech: "Мовлення", playback: "Копії відео" };

function clock(s) {
  s = Math.floor(s || 0);
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), x = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${x}` : `${m}:${x}`;
}

function showError(e) {
  $("archive-error").textContent = String(e);
}

// ---------------------------------------------------------------- tabs

for (const b of document.querySelectorAll("nav button")) {
  b.addEventListener("click", () => {
    document.querySelectorAll("nav button").forEach((x) => x.classList.toggle("on", x === b));
    document.querySelectorAll(".tab").forEach((t) => t.classList.toggle("on", t.id === b.dataset.tab));
    if (b.dataset.tab === "search" && !$("hits").childElementCount) find();
    if (b.dataset.tab === "people") loadPeople();
    if (b.dataset.tab === "slices") loadSlices();
  });
}

// ---------------------------------------------------------------- archive

async function openArchive(create) {
  $("archive-error").textContent = "";
  try {
    const o = await invoke("open_archive", { data: $("data").value, create });
    showOverview(o);
    $("hits").replaceChildren();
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

function showOverview(o) {
  $("overview").hidden = false;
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
}

function showWaiting(left) {
  const rows = Object.entries(STEPS).map(([k, name]) => [name, `чекає ${left[k] || 0}`]);
  facts($("work"), rows);
}

let paused = false;
listen("work", ({ payload: w }) => {
  paused = w.paused;
  $("pause").textContent = paused ? "Продовжити" : "Призупинити";
  const left = w.left || {};
  const waiting = Object.values(left).reduce((a, b) => a + b, 0);
  let line;
  if (w.paused) line = "Робота призупинена";
  else if (w.idle) line = waiting ? `Чекають ${waiting} (потрібні моделі або ffmpeg)` : "Усе прочитано";
  else line = `${w.step_ua}… ще ${waiting}`;
  $("work-line").textContent = line;
  showWaiting(left);
  const notes = Object.entries(w.notes || {}).map(([k, v]) => `${STEPS[k] || "Голоси"}: ${v}`);
  if (notes.length) $("work-line").title = notes.join("\n");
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
  if (p.error) $("import-line").textContent = `Не вдалося: ${p.error}`;
  else if (p.finished) {
    const r = p.finished;
    $("import-line").textContent =
      `Готово: файлів ${r.files}, нових ${r.new}, уже наявних ${r.copies}, без змін ${r.unchanged}, помилок ${r.errors}.`;
    invoke("overview").then(showOverview).catch(() => {});
  } else $("import-line").textContent = `Імпорт: ${p.done} з ${p.total}`;
});

// ---------------------------------------------------------------- search and one file

let current = null;

async function find() {
  try {
    const hits = await invoke("search", { words: $("words").value, limit: 300 });
    $("hits").replaceChildren(...hits.map((h) => hitCard(h, "detail")));
    if (!hits.length) $("hits").append(el("p", { class: "muted", text: "Нічого не знайдено." }));
  } catch (e) {
    $("hits").replaceChildren(el("p", { class: "error", text: String(e) }));
  }
}

function hitCard(h, target) {
  return el("div", { class: "hit", onclick: (e) => openFile(h.id, e.currentTarget, target) },
    el("div", { class: "thumb" },
      h.path ? el("img", { src: convertFileSrc(h.path), loading: "lazy", alt: "" }) : KINDS[h.kind] || h.kind),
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
      f.labels.length ? el("p", {}, f.labels.map((l) => el("span", { class: "label", text: l.name }))) : null,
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

// The labels picked into the three groups: «і» (all), «або» (any), «без» (not). Each is {id, name, hint}.
// Labels have no types, so none is shown; `hint` (the label it is most linked to) tells same-name labels apart.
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
  $("slice-formula").textContent = complex ? "" : formula();
  const names = { all: "g-all", any: "g-any", not: "g-not" };
  for (const [g, id] of Object.entries(names)) {
    $(id).replaceChildren(...pick[g].map((l, i) =>
      el("span", { class: "chip", title: l.hint || "", onclick: () => showLabel(l.id) },
        l.hint ? `${l.name} (${l.hint})` : l.name,
        el("button", { text: "×", title: "прибрати", onclick: (e) => { e.stopPropagation(); pick[g].splice(i, 1); changed(); } }))));
  }
  if (complex) $("g-all").replaceChildren(el("span", { class: "muted", text: "Цей зріз складніший, ніж показують три групи: він працює як є, а змінити його можна в його файлі або почати новий фільтр." }));
}

// The filter as one line with brackets: «Вектор» і («Я» або «Оля») без («Київ»).
function formula() {
  const q = (l) => `«${l.name}»`;
  const parts = [];
  if (pick.all.length) parts.push(pick.all.map(q).join(" і "));
  if (pick.any.length) parts.push(`(${pick.any.map(q).join(" або ")})`);
  let line = parts.join(" і ");
  if (pick.not.length) line += `${line ? " " : ""}без (${pick.not.map(q).join(", ")})`;
  return line;
}

const plural = (n, one, few, many) => {
  const m10 = n % 10, m100 = n % 100;
  return m10 === 1 && m100 !== 11 ? one : m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14) ? few : many;
};
const filesText = (n) => `${n} ${plural(n, "файл", "файли", "файлів")}`;
const countText = (h) => filesText(h.files) + (h.proposed ? `, ще ${h.proposed} лише в пропозиціях` : "");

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
    if (!r.total && r.parts && r.parts.length) {
      // say why: each label's own files, and whether only proposals would match
      const each = r.parts.map((p) => `«${p.name}»${p.hint ? ` (${p.hint})` : ""}: ${countText(p)}`).join("; ");
      const several = pick.all.length + (pick.any.length ? 1 : 0) + (pick.not.length ? 1 : 0) > 1;
      const why = several ? "Жоден файл не підходить під усю формулу разом." : "У цієї мітки немає файлів.";
      const tip = !query.proposals && r.parts.some((p) => p.proposed) ? " Щоб врахувати пропозиції, постав галочку «рахувати й пропозиції» під «Тип, дата, місце на мапі»." : "";
      $("slice-count").textContent = `Знайдено 0. ${why} ${each}.${tip}`;
    }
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
      if (![...pick.all, ...pick.any, ...pick.not].some((l) => l.id === h.id)) pick[g].push({ id: h.id, name: h.name, hint: h.hint });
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
          h.hint ? el("span", { class: "muted", text: ` ${h.hint}` }) : null,
          el("span", { class: "muted", text: ` · ${countText(h)}` }),
          h.twins ? el("span", { class: "muted", text: " · є ще мітка з такою назвою" }) : null),
        el("button", { text: "і", title: "мають бути всі ці мітки", onclick: () => add("all", h) }),
        el("button", { text: "або", title: "хоч одна з цих міток", onclick: () => add("any", h) }),
        el("button", { text: "без", title: "файли без цієї мітки", onclick: () => add("not", h) })))
      : [el("p", { class: "muted", text: "Такої мітки немає." })]));
  } catch (e) {
    sliceError(e);
  }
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
      showHints();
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
    showTwins();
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
    $("people-line").textContent = g.groups.length
      ? `Облич: ${g.faces}, замалих: ${g.small}, груп: ${g.groups.length}.`
      : "Груп облич ще немає: їх складає фонова робота, коли встановлено модель облич.";
    $("groups").replaceChildren(...g.groups.slice(0, 100).map(groupCard));
  } catch (e) {
    $("people-line").textContent = String(e);
  }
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

let dictating = false;
$("mic").addEventListener("click", async () => {
  $("mic").disabled = true;
  try {
    if (!dictating) {
      $("phrases").replaceChildren();
      $("saved").textContent = "";
      $("dictate-line").textContent = "Завантажую модель…";
      await invoke("dictate_start", { language: $("language").value.trim() || null });
      dictating = true;
      $("mic").textContent = "Зупинити";
    } else {
      $("dictate-line").textContent = "Дочитую останню фразу…";
      const r = await invoke("dictate_stop");
      dictating = false;
      $("mic").textContent = "Почати диктування";
      $("draft").textContent = "";
      $("dictate-line").textContent = `Записано ${clock(r.seconds)}${r.full ? " (досягнуто межі в годину)" : ""}.`;
      $("saved").textContent = r.wav ? `Збережено: ${r.txt}` : "Нічого не сказано, нічого не збережено.";
    }
  } catch (e) {
    $("dictate-line").textContent = String(e);
  }
  $("mic").disabled = false;
});

listen("dictation", ({ payload: d }) => {
  if (d.event === "listening") $("dictate-line").textContent = `Слухаю: ${d.device || "мікрофон"}`;
  else if (d.event === "draft") $("draft").textContent = d.text;
  else if (d.event === "final") {
    $("draft").textContent = "";
    $("phrases").append(el("p", {}, el("a", { class: "time", text: clock(d.phrase.start) }), d.phrase.text));
  } else if (d.event === "error") $("dictate-line").textContent = `Помилка моделі: ${d.error}`;
});

// ---------------------------------------------------------------- start

(async () => {
  const s = await invoke("settings");
  if (s.data) $("data").value = s.data;
  $("recent").replaceChildren(
    ...(s.recent || []).map((r) => el("button", { text: r, onclick: () => { $("data").value = r; openArchive(false); } }))
  );
  if (s.data) openArchive(false);
})();
