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
    $("hits").replaceChildren(
      ...hits.map((h) =>
        el("div", { class: "hit", onclick: (e) => openFile(h.id, e.currentTarget) },
          el("div", { class: "thumb" },
            h.path ? el("img", { src: convertFileSrc(h.path), loading: "lazy", alt: "" }) : KINDS[h.kind] || h.kind),
          el("div", { class: "name", text: h.name, title: h.rel })))
    );
    if (!hits.length) $("hits").append(el("p", { class: "muted", text: "Нічого не знайдено." }));
  } catch (e) {
    $("hits").replaceChildren(el("p", { class: "error", text: String(e) }));
  }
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

async function openFile(id, card) {
  document.querySelectorAll(".hit.on").forEach((x) => x.classList.remove("on"));
  card?.classList.add("on");
  current = id;
  try {
    const f = await invoke("file", { id });
    if (current !== id) return;
    const media = player(f);
    const date = f.taken_at ? `${f.taken_at.replace("T", " ")}${f.date_source ? ` (${f.date_source})` : ""}` : "невідома";
    const facesN = f.faces && f.faces.length;
    $("detail").replaceChildren(...[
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
    $("detail").replaceChildren(el("p", { class: "error", text: String(e) }));
  }
}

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
