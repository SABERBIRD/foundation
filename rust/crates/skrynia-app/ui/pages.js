// The review pages of the old app, now in the window: «Знахідки», «Мітки», «Невпевнено», «Не розібрано»,
// «Журнал», «Папки», «Кошик», and the views opened from them (one finding, one label, one file).
// Every change is the user's: the window shows it at once and the core writes it behind.

const page = (name, args = {}) => invoke("page", { name, args });
const act = (name, args = {}) => invoke("act", { name, args });

function when(t) {
  return t ? t.slice(0, 16).replace("T", " ") : "";
}

// Only the small preview (or a small original, as the core decides), so a long list never makes the
// window decode full photos; `big` shows the original of one file on its own.
function thumbOf(h, big) {
  const src = h.thumb || (big ? h.path : null);
  return src ? el("img", { src: convertFileSrc(src), loading: "lazy", decoding: "async", alt: "" }) : el("span", { text: h.ext || KINDS[h.kind] || "файл" });
}

function note(target, text, cls = "muted") {
  target.replaceChildren(el("p", { class: cls, text }));
}

// ---------------------------------------------------------------- the view with a way back

const back = []; // how to get back: {tab} or {open: fn}

function openView(builder, from) {
  back.push(from);
  showTab("view");
  $("view").replaceChildren(el("p", { class: "muted", text: "Відкриваю…" }));
  builder($("view"));
}

function backLink(text) {
  return el("p", {}, el("a", { class: "back", onclick: goBack }, icon("arrow-left"), text.replace(/^← /, "")));
}

function goBack() {
  const from = back.pop();
  if (!from) return showTab("findings");
  if (from.tab) {
    showTab(from.tab);
    if (window.onPage) window.onPage(from.tab);
  } else if (from.open) {
    showTab("view");
    from.open($("view"));
  }
}

// A gallery of files with a detail pane; `pick` makes tiles tickable.
function gallery(files, pickable) {
  const picked = new Set();
  const detail = el("article", { class: "detail" }, el("p", { class: "muted", text: "Вибери файл." }));
  const id = `d${Math.random().toString(36).slice(2)}`;
  detail.id = id;
  const grid = el("div", { class: "hits" }, files.map((h) => {
    const box = pickable ? el("input", { type: "checkbox", class: "tick", title: "вибрати", onclick: (e) => {
      e.stopPropagation();
      if (e.target.checked) picked.add(h.id); else picked.delete(h.id);
    } }) : null;
    return el("div", { class: "hit", onclick: (e) => openFile(h.id, e.currentTarget, id) },
      el("div", { class: "thumb" }, thumbOf(h)), box,
      el("div", { class: "name", text: h.name, title: h.rel }));
  }));
  const root = el("div", { class: "split gallery" }, grid, detail);
  root.picked = picked;
  root.picking = (on) => root.classList.toggle("picking", on);
  return root;
}

// ---------------------------------------------------------------- «Знахідки»

let findingsSort = "recent";
let findingsPage = 1;

async function loadFindings() {
  const list = $("findings-list");
  if (!list.childElementCount) note(list, "Збираю знахідки…");
  try {
    const r = await page("findings", { sort: findingsSort, page: findingsPage });
    findingsPage = r.page;
    list.replaceChildren(...r.groups.map(findingCard));
    if (!r.groups.length) note(list, "Поки немає видимих міток. Після розбору файлів вони з'являться тут.");
    const pager = $("findings-pager");
    fill(pager, 
      r.page > 1 ? el("button", { class: "quiet", onclick: () => { findingsPage--; loadFindings(); } }, icon("arrow-left"), "Попередні") : null,
      el("span", { class: "muted", text: `Сторінка ${r.page} з ${r.pages} · груп ${r.total}` }),
      r.page < r.pages ? el("button", { class: "quiet", onclick: () => { findingsPage++; loadFindings(); } }, "Наступні", icon("arrow-right")) : null);
  } catch (e) {
    note(list, String(e), "error");
  }
}

function findingCard(g) {
  return el("a", { class: `finding k-${g.kind}`, onclick: () => openView((v) => showFinding(v, g.key), { tab: "findings" }) },
    el("div", { class: "samples" }, g.samples.map((s) => (s.thumb ? el("img", { src: convertFileSrc(s.thumb), loading: "lazy", alt: "" }) : el("span", { text: s.ext || "ФАЙЛ" })))),
    el("small", { text: g.reason }),
    el("strong", { text: g.name }),
    el("div", {}, "Файлів: ", el("b", { text: String(g.count) }), " ", el("time", { text: when(g.updated) })));
}

for (const b of document.querySelectorAll("#findings-sort button")) {
  b.addEventListener("click", () => {
    document.querySelectorAll("#findings-sort button").forEach((x) => x.classList.toggle("on", x === b));
    findingsSort = b.dataset.sort;
    findingsPage = 1;
    loadFindings();
  });
}

async function showFinding(v, key) {
  let g;
  try {
    g = await page("finding", { key });
  } catch (e) {
    v.replaceChildren(backLink("← До знахідок"), el("p", { class: "error", text: String(e) }));
    return;
  }
  const status = el("p", { class: "muted" });
  const files = g.visits.length ? [] : g.files;
  const gal = g.visits.length ? null : gallery(files, g.proposal);
  const done = async (name, args, saying) => {
    status.className = "muted";
    status.textContent = saying;
    v.querySelectorAll(".actions button").forEach((b) => (b.disabled = true));
    try {
      await act(name, args);
      status.textContent = "Записано.";
      $("findings-list").replaceChildren();
      goBack();
    } catch (e) {
      status.className = "error";
      status.textContent = String(e);
      v.querySelectorAll(".actions button").forEach((b) => (b.disabled = false));
    }
  };
  let actions = null;
  if (g.proposal) {
    const chosen = el("button", { class: "when-pick", text: "Підтвердити вибрані", onclick: () => {
      const f = [...gal.picked];
      if (!f.length) { status.className = "error"; status.textContent = "Вибери файли цієї пропозиції."; return; }
      done("review_finding", { key, act: "selected", files: f }, `Ставлю мітку на ${f.length}…`);
    } });
    actions = el("div", { class: "row actions" },
      el("button", { text: "Підтвердити всі", onclick: () => done("review_finding", { key, act: "all", files: [] }, "Ставлю мітку на всі…") }),
      el("button", { class: "quiet", text: "Вибрати файли", onclick: () => { gal.picking(true); chosen.hidden = false; } }),
      chosen,
      el("button", { class: "quiet", text: "Відхилити пропозицію", onclick: () => done("review_finding", { key, act: "reject", files: [] }, "Записую «ні»…") }));
    chosen.hidden = true;
  } else if (g.can_name) {
    const name = el("input", { maxlength: "165", placeholder: "Назва мітки", spellcheck: "false" });
    const put = () => name.value.trim() && done("name_finding", { key, name: name.value }, "Ставлю мітку…");
    name.addEventListener("keydown", (e) => e.key === "Enter" && put());
    actions = el("div", { class: "row actions" }, name, el("button", { text: `Поставити на всі ${g.count} файлів`, onclick: put }));
  } else if (g.label) {
    actions = el("div", { class: "row actions" }, el("button", { class: "quiet", text: "Сторінка мітки", onclick: () => window.openLabel(g.label, { open: (x) => showFinding(x, key) }) }));
  }
  fill(v, 
    backLink("← До знахідок"),
    el("h2", { text: g.name }),
    el("p", { class: "muted", text: `${g.reason} · Файлів: ${g.count}${g.count > g.files.length && !g.visits.length ? ` (показано ${g.files.length})` : ""}` }),
    actions, status,
    gal,
    g.visits.map((vis) => [el("h3", { text: vis.title }), el("p", { class: "muted", text: `Файлів: ${vis.files.length}` }), gallery(vis.files, false)]));
}

// ---------------------------------------------------------------- small pieces shared by the pages

// A file tile with buttons of its own (the buttons do not open the file).
function tile(h, ...extra) {
  return el("div", { class: "hit wide", onclick: (e) => openView((v) => fileView(v, h.id), { tab: currentTab() }) },
    el("div", { class: "thumb" }, thumbOf(h)),
    el("div", { class: "name", text: h.name, title: h.rel }),
    ...extra.map((x) => (x instanceof Node ? (x.addEventListener("click", (e) => e.stopPropagation()), x) : x)));
}

function currentTab() {
  const on = document.querySelector(".tab.on");
  return on ? on.id : "findings";
}

// One file in the view: what the search shows (media, text, speech) and below it the review part of the
// old file page: labels by branch with their «так / ні / ×», the date, the trash and what is near.
function fileView(v, id) {
  const holder = el("article", { class: "detail file-page", id: "view-file" });
  const card = el("div", { class: "file-card" }, el("p", { class: "muted", text: "Збираю мітки файлу…" }));
  v.replaceChildren(backLink("← Назад"), holder, card);
  openFile(id, null, "view-file");
  fileCard(card, id);
}
window.openFileView = (id) => openView((v) => fileView(v, id), { tab: currentTab() });

async function fileCard(box, id, toast) {
  let c;
  try {
    c = await page("file_card", { id });
  } catch (e) {
    note(box, String(e), "error");
    return;
  }
  const line = el("p", { class: "muted" });
  const again = (t) => fileCard(box, id, t);
  const labelLink = (l) => el("a", { text: l.shown, onclick: () => window.openLabel(l.id, { open: (x) => fileView(x, id) }) });
  const drop = async (l, chip) => {
    let r;
    try { r = await change("drop", { files: [id], label: l.id }, line, chip); } catch { return; }
    again({ text: `Прибрано «${l.shown}» з цього файлу.`, undo: { file: id, label: r.label, was: r.was } });
  };
  const yes = async (l, chip, review) => {
    try { await change("mark", { files: [id], label: l.id, sign: 1, review }, line); } catch { return; }
    again();
  };
  const chip = (l) => {
    const c_ = el("span", { class: `lchip${l.doubts.length ? " unsure" : ""}`, title: l.doubts.join("; ") });
    const q = l.ctl === "old" ? "Походження старої мітки невідоме" : l.doubts.length ? l.doubts.join("; ") : null;
    fill(c_,
      q ? el("span", { class: "q-inline", text: "?", title: q }) : null,
      labelLink(l),
      l.ctl === "old" ? [
        el("button", { class: "x yes", title: "Підтвердити стару мітку", "aria-label": "Підтвердити стару мітку", onclick: () => yes(l, c_, true) }, icon("check")),
        el("button", { class: "x no", text: "×", title: "Прибрати стару мітку", onclick: () => drop(l, c_) })] : null,
      l.ctl === "ask" ? [
        el("button", { class: "x yes", title: "так, правильно", "aria-label": "так, правильно", onclick: () => yes(l, c_, false) }, icon("check")),
        el("button", { class: "x no", title: "ні, прибрати з цього файлу", "aria-label": "ні, прибрати з цього файлу", onclick: () => drop(l, c_) }, icon("x"))] : null,
      l.ctl === "drop" ? el("button", { class: "x", text: "×", title: "прибрати з цього файлу", onclick: () => drop(l, c_) }) : null);
    return [c_, l.doubts.length ? el("div", { class: "why", text: l.doubts.join("; ") }) : null];
  };
  const origins = c.origins.map((o) => el("div", { class: "muted small" },
    o.crumbs.map((cr) => [el("a", { class: "muted", text: cr.name, title: "папка: що в ній, забути її",
      onclick: () => { showTab("folders"); loadFolders(cr.path); } }), " / "]),
    o.name));
  const copies = c.copies_in_trash.map((rel) => el("div", { class: "muted small" }, rel, " ", el("span", { class: "badge", text: "дубль, у кошику" })));
  const branches = c.branches.map((b) => {
    const items = b.labels.map(chip);
    const extra = b.name === "Метадані" ? [origins, copies] : [];
    if (b.folded) return el("details", { class: "lcat" }, el("summary", { text: `${b.name} (${b.labels.length})` }), items, extra);
    return el("div", { class: "lcat" }, el("div", { class: "lcat-h", text: b.name }), items, extra);
  });
  if (!c.branches.some((b) => b.name === "Метадані") && (origins.length || copies.length)) {
    branches.push(el("details", { class: "lcat" }, el("summary", { text: "Метадані" }), origins, copies));
  }
  const more = c.more.length ? el("details", {}, el("summary", { text: "Показати ще мітки" }), c.more.map((l) => [labelLink(l), " "])) : null;

  // + мітка
  const name = el("input", { maxlength: "165", placeholder: "почни писати, підкажу наявні", list: "label-names", spellcheck: "false" });
  const add = async () => {
    if (!name.value.trim()) return;
    try { await change("mark", { files: [id], name: name.value, sign: 1 }, line); } catch { return; }
    again();
  };
  name.addEventListener("keydown", (e) => e.key === "Enter" && add());
  const adder = el("details", { class: "addl" }, el("summary", { text: "+ мітка" }), el("div", { class: "row" }, name, el("button", { text: "Додати", onclick: add })));

  // the date: the user's own above EXIF and the name
  const dt = el("input", { type: "datetime-local", value: (c.taken_at || "").slice(0, 16) });
  const setDate = async (use, date = "") => {
    try { await change("set_date", { id, use, date }, line); } catch { return; }
    again({ text: "Дату змінено. Файл перечитується у фоні." });
  };
  const date = el("div", { class: "date-row" },
    el("b", { text: "Дата: " }), c.taken_at ? when(c.taken_at) : "невідома",
    c.date_source ? el("span", { class: "muted", text: ` (з: ${c.date_source})` }) : null,
    c.date_doubt ? el("div", { class: "warn small" }, el("span", { class: "q-inline", text: "?" }), c.date_doubt) : null,
    el("details", {}, el("summary", { class: "muted small", text: "змінити дату" }),
      el("div", { class: "row" },
        c.date_options.map((o) => el("button", { class: "quiet", text: `взяти ${o.label}: ${o.date}`, onclick: () => setDate(o.use) })),
        dt, el("button", { text: "Зберегти свою", onclick: () => dt.value && setDate("custom", dt.value) }),
        c.date_user ? el("button", { class: "quiet", text: "повернути автоматичну", onclick: () => setDate("clear") }) : null)));
  const facts = [
    c.gps ? `GPS: ${c.gps[0]}, ${c.gps[1]}` : null,
    c.duration ? `Тривалість: ${c.duration} с` : null,
    c.title ? `Назва в документі: ${c.title}` : null,
    c.pages ? `Сторінок: ${c.pages}` : null,
    c.unparsed ? "Вміст не розібрано (формат поки не підтримується)" : null,
  ].filter(Boolean).map((t) => el("div", { class: "muted small", text: t }));

  const trash = c.trashed_at
    ? el("div", { class: "warn" }, `У кошику з ${when(c.trashed_at)}.`,
        c.trash_why ? ` Причина: ${c.trash_why}. ` : " ",
        c.trash_kept ? el("a", { text: "файл, що лишився", onclick: () => window.openFileView(c.trash_kept) }) : null, " ",
        el("button", { onclick: async () => { try { await change("restore", { files: [id] }, line); } catch { return; } again(); } }, icon("undo-2"), "Відновити"))
    : el("button", { class: "quiet", title: "файл лишається на диску, можна відновити",
        onclick: async () => { try { await change("trash", { files: [id] }, line); } catch { return; } again({ text: "Файл у кошику." }); } }, icon("trash-2"), "У кошик");

  let toastBox = null;
  if (toast) {
    toastBox = el("div", { class: "toast" }, toast.text, " ",
      toast.undo ? el("button", { onclick: async () => {
        try { await change("undrop", toast.undo, line); } catch { return; }
        again();
      } }, icon("undo-2"), "Повернути") : null);
  }
  const near = c.near.map((n) => {
    const d = el("details", { class: "near" }, el("summary", {}, el("b", { text: n.title }), " ", el("span", { class: "badge", text: String(n.files.length) })), gallery(n.files, false));
    d.open = n.open;
    return d;
  });
  fill(box,
    toastBox,
    el("div", { class: "row" }, trash,
      c.similar ? el("button", { class: "quiet", text: "Знайти схожі за виглядом", onclick: () => openView((v) => showSimilar(v, id), { open: (x) => fileView(x, id) }) }) : null),
    date, facts,
    el("h3", { text: "Мітки" }), branches.length ? branches : el("p", { class: "muted", text: "Міток немає." }), more, adder,
    line,
    el("h3", { text: "Поруч" }), near.length ? near : el("p", { class: "muted", text: "Нічого." }));
  labelNames();
}

// Names of the labels for «+ мітка» (a datalist shared by the window), filled once.
async function labelNames() {
  if ($("label-names")) return;
  const list = el("datalist", { id: "label-names" });
  document.body.append(list);
  try {
    const r = await page("labels");
    const names = new Set();
    for (const b of r.branches) for (const s_ of b.subs) for (const l of s_.labels) names.add(l.name);
    fill(list, [...names].sort().map((n) => el("option", { value: n })));
  } catch {
    list.remove();
  }
}

async function showSimilar(v, id) {
  let r;
  try {
    r = await page("similar", { id });
  } catch (e) {
    fill(v, backLink("← До файлу"), el("p", { class: "error", text: String(e) }));
    return;
  }
  fill(v, backLink("← До файлу"),
    el("h2", { text: `Схожі за виглядом на «${r.file ? r.file.name : ""}»` }),
    r.files.length ? gallery(r.files, false) : el("p", { class: "muted", text: "Немає інших файлів із вектором вигляду." }));
}

function strip(files) {
  return el("div", { class: "strip" }, files.map((h) => el("span", { title: h.name }, thumbOf(h))));
}

// Run a change; `gone` (optional) disappears at once, and comes back if the change was refused.
async function change(name, args, line, gone) {
  if (gone) gone.hidden = true;
  if (line) { line.className = "muted"; line.textContent = "Записую…"; }
  try {
    const r = await act(name, args);
    if (line) line.textContent = "";
    return r;
  } catch (e) {
    if (gone) gone.hidden = false;
    if (line) { line.className = "error"; line.textContent = String(e); }
    throw e;
  }
}

// ---------------------------------------------------------------- «Мітки»

async function loadLabels() {
  const box = $("labels");
  if (!box.childElementCount) note(box, "Збираю мітки…");
  let r;
  try {
    r = await page("labels");
  } catch (e) {
    return note(box, String(e), "error");
  }
  const line = el("p", { class: "muted" });
  const chips = (list) => list.map((l) =>
    el("a", { class: `lchip${l.mine ? " mine" : ""}`, title: l.hidden ? "файли сховано звідусіль" : "", onclick: () => openLabel(l.id, { tab: "labels" }) },
      l.name, el("span", { class: "muted", text: ` ${l.files}${l.hidden ? " 🙈" : ""}` })));
  const branches = r.branches.map((b) => {
    const body = b.subs.map((sub) => el("div", { class: "lsub" }, sub.name ? el("span", { class: "muted", text: `${sub.name}: ` }) : null, chips(sub.labels)));
    return b.folded
      ? el("details", { class: "lcat" }, el("summary", { text: `${b.name} (${b.count})` }), body)
      : el("div", { class: "lcat" }, el("h3", { text: b.name }), body);
  });
  const pairRow = (p, buttons) => {
    const row = el("div", { class: "group" },
      el("a", { text: p.a.name, onclick: () => openLabel(p.a.id, { tab: "labels" }) }), " і ",
      el("a", { text: p.b.name, onclick: () => openLabel(p.b.id, { tab: "labels" }) }), " ");
    row.append(...buttons(row));
    return row;
  };
  const answer = (p, act_, row) => change("label_pair", { a: p.a.id, b: p.b.id, act: act_ }, line, row).then(loadLabels).catch(() => {});
  fill(box, 
    el("h2", { text: "Мітки" }),
    r.branches.length ? branches : el("p", { class: "muted", text: "Ще нема. Виділи файли й постав мітку." }),
    r.same.length ? [el("h3", { text: "Можливо, одне й те саме" }),
      el("p", { class: "muted", text: "Ці мітки стоять майже на тих самих файлах. Після об'єднання лишиться одна мітка зі спільною назвою." }),
      r.same.map((p) => pairRow(p, (row) => [
        el("span", { class: "muted", text: `спільних файлів ${Math.round(p.share * 100)}% ` }),
        el("button", { text: "Об'єднати", onclick: () => answer(p, "merge", row) }), " ",
        el("button", { class: "quiet", text: "Це різні", onclick: () => answer(p, "distinct", row) })]))] : null,
    r.parts.length ? [el("h3", { text: "Можливо, частина іншої" }),
      r.parts.map((p) => pairRow(p, (row) => [
        el("span", { class: "muted", text: `«${p.a.name}» — частина «${p.b.name}»? ` }),
        el("button", { text: "Так, частина", onclick: () => answer(p, "part", row) }), " ",
        el("button", { class: "quiet", text: "Ні", onclick: () => answer(p, "distinct", row) })]))] : null,
    line);
}

// ---------------------------------------------------------------- one label

window.openLabel = (id, from) => openView((v) => showLabelPage(v, id), from);

async function showLabelPage(v, id) {
  let l;
  try {
    l = await page("label", { id });
  } catch (e) {
    return v.replaceChildren(backLink("← Назад"), el("p", { class: "error", text: String(e) }));
  }
  const line = el("p", { class: "muted" });
  const again = () => showLabelPage(v, id);
  const run = (name, args, gone) => change(name, args, line, gone).then(again).catch(() => {});

  const top = [];
  if (l.can_rename) {
    const name = el("input", { value: l.name, maxlength: "165", spellcheck: "false" });
    top.push(el("div", { class: "row" }, name, el("button", { class: "quiet", text: "Перейменувати", onclick: () => name.value.trim() && run("rename", { id, name: name.value }) })));
  }
  if (l.can_kind) {
    const sel = el("select", {}, l.kinds.map((k) => el("option", { value: k, text: k })));
    sel.value = l.kind;
    sel.addEventListener("change", () => run("kind", { id, kind: sel.value }));
    top.push(el("div", { class: "row" }, el("span", { class: "muted", text: "Що це:" }), sel));
  }
  if (l.folder) top.push(el("div", { class: "row" },
    el("button", { text: `Поставити мітку «${l.name}» на всі ${l.count} файлів папки`, onclick: () => run("adopt", { id }) }),
    el("span", { class: "muted small", text: "Це назва папки з диска. Далі мітка сама шукатиме схожі файли; папка лишається, як була." })));
  if (l.project) top.push(el("div", { class: "row" },
    el("span", { class: "muted", text: `Папка «${l.project.root}» — один проєкт${l.project.sure ? "" : " (архів не певен)"}.` }),
    l.project.sure ? null : el("button", { text: "Так, один проєкт", onclick: () => run("project", { id, yes: true }) }),
    el("button", { class: "quiet", text: "Ні, просто папка", onclick: () => run("project", { id, yes: false }) })));
  if (l.period) {
    const from = el("input", { type: "date", class: "mid", value: l.period.from });
    const to = el("input", { type: "date", class: "mid", value: l.period.to });
    top.push(el("div", { class: "row" }, el("span", { text: "Період: з" }), from, el("span", { text: "по" }), to,
      el("button", { class: "quiet", text: "Зберегти", onclick: () => run("period", { id, from: from.value, to: to.value }) }),
      el("span", { class: "muted small", text: "поза періодом мітка сама не поширюється; порожньо — без обмежень" })));
  }
  top.push(el("div", { class: "row" },
    el("button", { class: l.hidden ? "" : "quiet", text: l.hidden ? "Показувати файли всюди" : "Сховати файли звідусіль",
      title: l.hidden ? "файли знову видно всюди" : "файли зникнуть з усіх списків, подій і пошуку; сама мітка лишається",
      onclick: () => run("hide_label", { id }) })));
  if (l.can_merge) {
    const into = el("input", { placeholder: "назва іншої мітки", spellcheck: "false" });
    top.push(el("div", { class: "row" }, el("span", { text: "Це одне й те саме, що" }), into,
      el("button", { class: "quiet", text: "Об'єднати", onclick: () => into.value.trim() && change("merge", { id, into: into.value }, line).then((r) => showLabelPage(v, r.label)).catch(() => {}) })));
  }
  if (l.auto_period) top.push(el("p", { class: "muted small", text: `Приблизні рамки з дат файлів: ${l.auto_period.from} — ${l.auto_period.to}` }));
  if (l.delete) top.push(el("div", { class: "row" }, el("button", { class: "quiet danger", text: l.delete, title: l.delete_hint,
    onclick: () => { if (confirm(`${l.delete}? ${l.delete_hint}.`)) change("delete_label", { id }, line).then(goBack).catch(() => {}); } })));

  // aliases live in the label's note (as on «Зрізи»)
  const aliases = el("div", { class: "chips" });
  const aliasLine = el("span", { class: "muted small" });
  const loadAliases = async () => {
    try {
      const info = await invoke("label_info", { id });
      aliases.replaceChildren(...(info.aliases.length ? info.aliases.map((a) => el("span", { class: "chip" }, a.text,
        a.in === "note" ? el("button", { text: "×", title: "прибрати з нотатки", onclick: () => invoke("label_alias_remove", { id, alias: a.text }).then(loadAliases) }) : null))
        : [el("span", { class: "muted small", text: "Інших назв ще немає." })]));
    } catch (e) {
      aliasLine.textContent = String(e);
    }
  };
  const alias = el("input", { placeholder: "Інша назва (аліас)", spellcheck: "false" });
  const addAlias = () => alias.value.trim() && invoke("label_alias_add", { id, alias: alias.value }).then(() => { alias.value = ""; loadAliases(); }).catch((e) => (aliasLine.textContent = String(e)));
  if (l.can_rename) loadAliases();

  // the files, tickable, with one bar for what to do with the ticked ones
  const galleries = [];
  const gal = (files, title) => {
    const g = gallery(files, true);
    g.picking(true);
    galleries.push(g);
    return [title ? el("h3", { text: `${title} (${files.length})` }) : null, g];
  };
  const picked = () => [...new Set(galleries.flatMap((g) => [...g.picked]))];
  const other = el("input", { placeholder: "мітка для вибраних", spellcheck: "false" });
  const needPick = (f) => { const p = picked(); if (!p.length) { line.className = "error"; line.textContent = "Спершу вибери файли галочками."; return; } f(p); };
  const bar = el("div", { class: "row bar" },
    el("span", { class: "muted", text: "Вибрані:" }),
    el("button", { class: "quiet", text: `Точно не «${l.name}»`, onclick: () => needPick((f) => run("mark", { files: f, label: id, sign: -1 })) }),
    l.near.length ? el("button", { class: "quiet", text: `Додати до «${l.name}»`, onclick: () => needPick((f) => run("mark", { files: f, label: id, sign: 1 })) }) : null,
    other, el("button", { text: "+ мітка", onclick: () => other.value.trim() && needPick((f) => run("mark", { files: f, name: other.value, sign: 1 })) }),
    el("button", { class: "quiet", text: "У кошик", onclick: () => needPick((f) => run("trash", { files: f })) }));

  fill(v, 
    backLink("← Назад"),
    el("h2", { text: l.title }),
    el("p", { class: "muted" }, `${l.count} файлів`, l.hidden_above ? " · сховано разом з вищою міткою" : "", l.doubt ? " · є сумніви" : ""),
    l.hidden ? el("p", { class: "warn", text: "Файли цієї мітки сховано звідусіль (видно лише тут). Сама мітка лишається в списку й пошуку; групування їх і далі враховує." }) : null,
    top,
    l.can_rename ? [el("h3", { text: "Інші назви" }), aliases, el("div", { class: "row" }, alias, el("button", { class: "quiet", text: "Додати", onclick: addAlias }), aliasLine)] : null,
    line, bar,
    l.sections.length
      ? [el("p", { class: "muted", text: "Під-події — частини, розділені паузами між кадрами. Назву кожної можна змінити на її сторінці." }),
        l.sections.map((sec) => [el("h3", {}, sec.id ? el("a", { text: sec.name, onclick: () => openLabel(sec.id, { open: (x) => showLabelPage(x, id) }) }) : sec.name, ` (${sec.files.length})`),
          gal(sec.files)])]
      : gal(l.files),
    l.near.length ? [el("h3", { text: "Поруч у часі, але не в події" }), el("p", { class: "muted", text: "Познач галочками й додай одним рухом." }), gal(l.near)] : null,
    l.vetoed.length ? [el("h3", { text: `Точно ні (${l.vetoed.length})` }),
      el("p", { class: "muted small", text: "Твоє «ні». Щоб рішення знову було за архівом, вибери файли й «Повернути рішення архіву»." }),
      gal(l.vetoed), el("button", { class: "quiet", text: "Повернути рішення архіву", onclick: () => needPick((f) => run("unmark", { files: f, label: id })) })] : null);
}

// ---------------------------------------------------------------- «Невпевнено»

async function loadUnsure() {
  const box = $("unsure");
  if (!box.childElementCount) note(box, "Збираю сумніви…");
  let u;
  try {
    u = await page("unsure");
  } catch (e) {
    return note(box, String(e), "error");
  }
  const line = el("p", { class: "muted" });
  const yesNo = (files, label, yes, no, gone) => [
    el("button", { onclick: () => change("mark", { files, label, sign: yes[1], review: true }, line, gone).catch(() => {}) }, yes[2] ? icon(yes[2]) : null, yes[0]), " ",
    el("button", { class: "quiet", onclick: () => change("mark", { files, label, sign: no[1], review: true }, line, gone).catch(() => {}) }, no[2] ? icon(no[2]) : null, no[0])];

  const questions = u.questions.filter((q) => q.file).map((q) => {
    const add = q.sign > 0;
    const card = el("div", { class: "group" }, el("strong", { text: add ? `Додати «${q.name}»?` : `Прибрати «${q.name}»?` }));
    card.append(tile(q.file),
      el("p", { class: "muted small" }, "Опорні файли з подібними зв'язками: ",
        q.sources.map((x, i) => [i ? ", " : "", icon(x.yes ? "check" : "x"), x.name || "файл недоступний"])),
      el("div", { class: "row" }, ...yesNo([q.file.id], q.label, ["Так", add ? 1 : -1], ["Ні", add ? -1 : 1], card)));
    return card;
  });
  const dups = u.dups.map((d) => {
    const card = el("div", { class: "group" });
    card.append(el("div", { class: "hits" }, d.files.map((h) => {
      const t = tile(h, el("button", { class: "quiet", text: "У кошик лише цей кадр", onclick: () => change("trash", { files: [h.id] }, line, t).catch(() => {}) }));
      return t;
    })),
    el("button", { text: "Це навмисно", onclick: () => change("keep_all", { group: d.group }, line, card).catch(() => {}) }));
    return card;
  });
  const labels = u.labels.map((g) => {
    const card = el("div", { class: "group" });
    card.append(
      el("div", {}, "«", el("a", { text: g.name, onclick: () => openLabel(g.id, { tab: "unsure" }) }), "»",
        el("span", { class: "muted", text: " — у цих файлах архів упевнений:" })),
      g.sure.length ? strip(g.sure) : el("p", { class: "muted small", text: "ще нема" }),
      el("p", { class: "muted", text: "А в цих — ні:" }),
      el("div", { class: "hits" }, g.files.map((h) => {
        const t = tile(h, el("div", { class: "why small", text: h.why || "" }));
        t.append(el("div", { class: "row" }, ...yesNo([h.id], g.id, ["належить", 1, "check"], ["ні", -1, "x"], t).map((b) => (b instanceof Node ? (b.addEventListener("click", (e) => e.stopPropagation()), b) : b))));
        return t;
      })),
      el("div", { class: "row" }, ...yesNo(g.files.map((h) => h.id), g.id, ["усі належать", 1, "check"], ["жоден не належить", -1, "x"], card)));
    return card;
  });
  fill(box, 
    el("h2", { text: `Невпевнено (${u.total})` }),
    el("p", { class: "muted", text: "Тут можна перевірити запропоновані мітки й порівняти схожі кадри. Нічого не вимагає: переглянь, коли буде час." }),
    line,
    questions.length ? [el("h3", { text: "Уточнити мітки" }), questions] : null,
    dups.length ? [el("h3", { text: `Можливі дублікати (${dups.length})` }),
      el("p", { class: "muted small", text: "Можливо, якийсь кадр зайвий? Відкрий фото, щоб порівняти деталі. Можна позначити групу «Це навмисно» або перемістити окремий кадр у кошик." }),
      el("p", {}, el("a", { text: "Усі групи дублікатів і що пішло в кошик", onclick: () => openView((v) => showDups(v, "proposed"), { tab: "unsure" }) })), dups] : null,
    labels,
    u.other.length ? el("div", { class: "group" }, el("strong", { text: "Дати не збігаються" }),
      el("p", { class: "muted small", text: "У файлі кілька різних дат (наприклад, у метаданих і в назві). Архів узяв найнадійнішу. Якщо правильна інша, відкрий файл і зміни дату." }),
      el("div", { class: "hits" }, u.other.map((h) => tile(h, el("div", { class: "why small", text: h.why || "" }))))) : null,
    !questions.length && !dups.length && !labels.length && !u.other.length ? el("p", { class: "muted", text: "Сумнівів немає." }) : null);
}

// ---------------------------------------------------------------- «Вміст не розібрано»

async function loadUnread() {
  const box = $("unread");
  if (!box.childElementCount) note(box, "Збираю файли…");
  let r;
  try {
    r = await page("service", { name: "Вміст не розібрано" });
  } catch (e) {
    return note(box, String(e), "error");
  }
  const g = gallery(r.files, true);
  g.picking(true);
  const line = el("p", { class: "muted" });
  const name = el("input", { placeholder: "мітка для вибраних", spellcheck: "false" });
  const picked = () => { const p = [...g.picked]; if (!p.length) { line.className = "error"; line.textContent = "Спершу вибери файли галочками."; } return p; };
  fill(box,
    el("h2", { text: `${r.name} (${r.total})` }),
    el("p", { class: "muted", text: r.intro }),
    r.files.length ? el("div", { class: "row bar" }, el("span", { class: "muted", text: "Вибрані:" }), name,
      el("button", { text: "+ мітка", onclick: () => { const f = picked(); if (f.length && name.value.trim()) change("mark", { files: f, name: name.value, sign: 1 }, line).then(loadUnread).catch(() => {}); } }),
      el("button", { class: "quiet", text: "У кошик", onclick: () => { const f = picked(); if (f.length) change("trash", { files: f }, line).then(loadUnread).catch(() => {}); } })) : null,
    line,
    r.files.length ? g : el("p", { class: "muted", text: "Таких файлів немає." }));
}

// ---------------------------------------------------------------- «Журнал»

async function loadJournal() {
  const box = $("journal");
  if (!box.childElementCount) note(box, "Читаю журнал…");
  let r;
  try {
    r = await page("journal");
  } catch (e) {
    return note(box, String(e), "error");
  }
  const line = el("p", { class: "muted" });
  const rows = r.rows.map((x) => {
    const cell = el("td", {});
    if (x.undone) fill(cell, el("span", { class: "label", text: "повернуто" }),
      x.skipped ? el("span", { class: "muted small", text: ` ${x.skipped} файлів ти вже змінював після, їх не чіпав` }) : null);
    else if (x.can_undo) cell.append(el("button", { class: "quiet", onclick: (e) => {
      const b = e.currentTarget;
      b.disabled = true;
      change("undo", { id: x.id }, line).then(loadJournal).catch(() => (b.disabled = false));
    } }, icon("undo-2"), "Повернути"));
    return el("tr", {},
      el("td", { class: "muted small nowrap", text: x.at }),
      el("td", { class: "nowrap", text: x.action }),
      el("td", { class: "small", text: x.what_of }),
      el("td", { class: "small", title: x.raw || "" }, x.label ? el("a", { text: x.text, onclick: () => openLabel(x.label, { tab: "journal" }) }) : x.text),
      cell);
  });
  fill(box,
    el("h2", { text: "Журнал змін" }),
    el("p", { class: "muted", text: "«Повернути» відкочує лише саму цю дію. Те, що ти змінював пізніше на тих самих файлах, лишається, як ти вирішив." }),
    line,
    el("table", { class: "journal" },
      el("tr", {}, ["Коли", "Дія", "Що", "Подробиці", ""].map((h) => el("th", { text: h }))), rows));
}

// ---------------------------------------------------------------- «Папки»

let folderPath = "";

async function loadFolders(path = folderPath) {
  folderPath = path;
  const box = $("folders");
  let r;
  try {
    r = await page("folder", { path });
  } catch (e) {
    return note(box, String(e), "error");
  }
  const line = el("p", { class: "muted" });
  const go = (p) => el("a", { onclick: () => loadFolders(p) });
  const crumbs = r.path ? el("p", {}, go(""), r.crumbs.map((c) => [" / ", Object.assign(go(c.path), { textContent: c.name })])) : null;
  if (crumbs) crumbs.firstChild.textContent = "Усі папки";
  let forget = null;
  if (r.summary) {
    const sure = el("input", { type: "checkbox", class: "tick-inline" });
    const btn = el("button", { class: "quiet danger", text: `Забути «${r.name}»`, onclick: () => {
      if (!sure.checked) { line.className = "error"; line.textContent = "Постав галочку, що це тестова чи зайва папка."; return; }
      btn.disabled = true;
      change("forget_folder", { path: r.path }, line).then(() => loadFolders(r.path)).catch(() => (btn.disabled = false));
    } });
    forget = el("details", { class: "lcat", open: "" }, el("summary", { text: "Забути цю папку" }),
      el("p", { class: "small", text: `Архів прибере лише те, що ці файли лежали в цій папці (і в її підпапках): папка перестане впливати на події, дати й мітки. Самі файли й інші їхні місця лишаються. ${r.summary.only_here} файлів, які лежали лише тут, підуть у кошик, як завжди. Скасувати можна в журналі («Повернути»).` }),
      el("label", { class: "row" }, sure, el("span", { text: "так, це тестова чи зайва папка" })), btn);
  }
  fill(box,
    crumbs,
    el("h2", { text: r.path ? r.name : "Папки, звідки взято файли" }),
    r.summary && !r.summary.placements ? el("p", { class: "muted", text: "У цій папці архів не має жодного файлу (можливо, її вже забуто)." }) : null,
    r.summary && r.summary.placements ? [
      el("p", {}, `Файлів у цій папці й нижче: ${r.summary.files} (місць: ${r.summary.placements}). З них лежать ще й деінде: ${r.summary.keep}, лише тут: ${r.summary.only_here}.`),
      forget, line,
      r.only_here.length ? [el("h3", { text: `Лежать лише тут (${r.summary.only_here})` }), strip(r.only_here)] : null] : null,
    r.subs.length ? [el("h3", { text: `Підпапки (${r.subs.length})` }),
      el("table", {}, el("tr", {}, el("th", { text: "Папка" }), el("th", { text: "Місць файлів" })),
        r.subs.map((x) => el("tr", {}, el("td", {}, Object.assign(go(x.path), { textContent: x.name })), el("td", { text: String(x.count) }))))] : null);
}

// ---------------------------------------------------------------- «Кошик» and duplicates

let trashSource = "";

async function loadTrash(source = trashSource) {
  trashSource = source;
  const box = $("trash");
  let r;
  try {
    r = await page("trash", { source });
  } catch (e) {
    return note(box, String(e), "error");
  }
  const line = el("p", { class: "muted" });
  const g = gallery(r.files, true);
  g.picking(true);
  for (const [i, t] of [...g.querySelectorAll(".hit")].entries()) {
    const f = r.files[i];
    t.append(el("div", { class: "why small", text: f.why }));
    if (f.was) t.append(el("div", { class: "muted small", text: `було: ${f.was}` }));
  }
  const tab = (text, src) => el("button", { class: src === source ? "on" : "", text, onclick: () => loadTrash(src) });
  fill(box,
    el("h2", { text: `Кошик (${r.total})` }),
    el("nav", { class: "sub" }, tab("Усі файли", ""), tab("Раніше прибрані автоматично", "auto"),
      el("button", { text: "Дублікати", onclick: () => openView((v) => showDups(v, "deleted"), { tab: "trash" }) })),
    el("p", { class: "muted", text: `Файли лежать у схованій папці ${r.folder} в архіві; відновлений файл повертається туди, де був. Архів кошик сам не очищує.` }),
    r.files.length ? el("div", { class: "row bar" }, el("button", { text: "Відновити вибрані", onclick: () => {
      const f = [...g.picked];
      if (!f.length) { line.className = "error"; line.textContent = "Спершу вибери файли галочками."; return; }
      change("restore", { files: f }, line).then(() => loadTrash()).catch(() => {});
    } })) : null,
    line,
    r.files.length ? g : el("p", { class: "muted", text: "Кошик порожній." }));
}

// Room on disk in words: 2,4 ГБ, 310 МБ, 12 КБ.
function bytesText(n) {
  const units = [["ГБ", 1073741824], ["МБ", 1048576], ["КБ", 1024]];
  for (const [u, k] of units) if (n >= k) return `${(n / k).toLocaleString("uk-UA", { maximumFractionDigits: 1 })} ${u}`;
  return `${n} Б`;
}

// One group per set of copies or similar shots, in three tabs. A group moves between them only by what
// the user does: «Це навмисно» → «Погоджені»; a new file in the group brings it back to «Пропозиції»;
// files in the bin show under «Видалені» with where they were. No badges, no warnings.
let dupsTab = "proposed";
async function showDups(v, tab = dupsTab) {
  dupsTab = tab;
  let r;
  try {
    r = await page("dups");
  } catch (e) {
    return fill(v, backLink("← Назад"), el("p", { class: "error", text: String(e) }));
  }
  const line = el("p", { class: "muted" });
  const again = () => showDups(v, dupsTab);
  const fileTile = (h) => {
    const facts = [h.how, h.width ? `${h.width}×${h.height}` : "", bytesText(h.size)].filter(Boolean).join(" · ");
    const where = h.trashed ? `у кошику: ${h.lies}${h.was ? ` · було: ${h.was}` : ""}` : (h.lies || "");
    const added = h.added_at ? `додано ${new Date(h.added_at).toLocaleDateString("uk-UA")}` : "";
    const t = tile(h,
      el("div", { class: "why small", text: facts }),
      el("div", { class: "muted small", text: where, title: where }),
      added ? el("div", { class: "muted small", text: added }) : null,
      h.trashed ? el("button", { class: "quiet", onclick: () => change("restore", { files: [h.id] }, line).then(again).catch(() => {}) }, icon("undo-2"), "Відновити")
        : el("button", { class: "quiet", text: "У кошик", onclick: () => change("trash", { files: [h.id] }, line).then(again).catch(() => {}) }));
    if (h.trashed) t.classList.add("gone");
    return t;
  };
  const card = (g, canAgree) => el("div", { class: "group" },
    el("p", { class: "muted small", text: [g.extra_bytes ? `зайве місце: ${bytesText(g.extra_bytes)}` : "", g.one_folder ? "в одній папці" : ""].filter(Boolean).join(" · ") }),
    el("div", { class: "hits" }, g.files.map(fileTile)),
    canAgree ? el("button", { class: "quiet", text: "Це навмисно", onclick: () => change("keep_all", { group: g.group }, line).then(again).catch(() => {}) }) : null);
  const t = r.totals;
  const tabBtn = (id, text, n) => el("button", { class: id === tab ? "on" : "", text: `${text} (${n})`, onclick: () => showDups(v, id) });
  const lists = {
    proposed: [r.proposed.map((g) => card(g, true)),
      r.places.length ? el("details", {}, el("summary", { class: "muted small", text: `Ще ${r.places.length} файлів прийшли з кількох місць, але зберігаються один раз і місця не займають` }),
        r.places.map((p) => el("div", { class: "group placed" }, tile(p.file), el("pre", { class: "muted small", text: p.places.join("\n") })))) : null],
    agreed: r.agreed.map((g) => card(g, false)),
    deleted: r.deleted.map((g) => card(g, false)),
  };
  const empty = { proposed: "Пропозицій немає.", agreed: "Тут будуть групи, які ти позначиш «Це навмисно».", deleted: "У кошику немає файлів із дублікатів." };
  const room = r.bytes ? `Дублі займають ${bytesText(r.bytes)}${r.agreed_bytes ? `, з них навмисних ${bytesText(r.agreed_bytes)}` : ""}.` : "Дублі зайвого місця не займають.";
  const bin = r.bin_bytes ? ` У кошику з них лежить ще ${bytesText(r.bin_bytes)}.` : "";
  const shown = lists[tab];
  fill(v,
    backLink("← Назад"),
    el("h2", { text: "Дублікати" }),
    el("p", { class: "muted", text: room + bin }),
    el("nav", { class: "sub" }, tabBtn("proposed", "Пропозиції", t.proposed), tabBtn("agreed", "Погоджені", t.agreed), tabBtn("deleted", "Видалені", t.deleted)),
    line,
    (Array.isArray(shown) ? shown.flat().filter(Boolean).length : shown) ? shown : el("p", { class: "muted", text: empty[tab] }));
}

// ---------------------------------------------------------------- which page to fill when its tab opens

// ---------------------------------------------------------------- «Налаштування»: tools and models

// The one place that puts tools and models in: the user downloads them and points at the files here.
// Nothing is fetched when the program starts.
async function loadSetup() {
  const box = $("setup-models");
  if (!box.childElementCount) note(box, "Дивлюся, що встановлено…");
  let r;
  try {
    r = await page("setup");
  } catch (e) {
    if (String(e).includes("відкрий архів")) note(box, "Моделі й інструменти кладуться в папку архіву, тож спершу відкрий архів вище.");
    else note(box, String(e), "error");
    return;
  }
  const part = (p) => {
    const inputs = {};
    const line = el("p", { class: "muted" });
    const fields = p.fields.map((f) => {
      inputs[f.key] = el("input", { placeholder: f.folder ? "C:\\шлях\\до\\папки" : f.optional ? "" : "C:\\шлях\\до\\файлу", spellcheck: "false" });
      return el("label", { class: "field" }, el("span", { class: "muted small", text: f.label }), inputs[f.key]);
    });
    const go = el("button", { text: p.installed ? "Замінити" : "Встановити", onclick: async () => {
      const values = Object.fromEntries(Object.entries(inputs).map(([k, i]) => [k, i.value]));
      go.disabled = true;
      line.className = "muted";
      line.textContent = "Копіюю файли…";
      try {
        line.textContent = await invoke("setup_install", { part: p.key, values });
        loadSetup();
      } catch (e) {
        line.className = "error";
        line.textContent = String(e);
        go.disabled = false;
      }
    } });
    return el("div", { class: "setup-part" },
      el("h3", {}, p.name, " ", el("span", { class: p.installed ? "badge" : "badge off", text: p.installed ? "встановлено" : "не встановлено" })),
      el("p", { class: "muted", text: p.gives }),
      p.installed ? el("p", { class: "small", text: p.installed }) : null,
      el("details", { open: p.installed ? null : "" }, el("summary", { text: p.installed ? "Замінити іншим файлом" : "Встановити з завантажених файлів" }), fields, go, line));
  };
  fill(box,
    el("h2", { text: "Інструменти й моделі" }),
    el("p", { class: "muted", text: "Скриня нічого не завантажує сама. Завантаж файли, вкажи тут, де вони лежать, і вона скопіює їх у папку даних. Після встановлення фонова робота сама візьметься за вже додані файли." }),
    r.parts.map(part));
}

// ---------------------------------------------------------------- «Огляд»: statistics, graph votes, the map

let overviewPart = "stats";

function overviewNav(part) {
  const b = (text, key) => el("button", { class: key === part ? "on" : "", text, onclick: () => loadOverview(key) });
  const head = document.createDocumentFragment();
  head.append(el("h2", { text: "Огляд" }),
    el("nav", { class: "sub" }, b("Статистика та імпорти", "stats"), b("Голоси графів", "votes"), b("Карта зв'язків", "map")));
  return head;
}

async function loadOverview(part = overviewPart) {
  overviewPart = part;
  const box = $("overview");
  if (part === "votes") return loadVotes(box);
  if (part === "map") return window.loadGraphMap ? window.loadGraphMap(box, overviewNav("map")) : null;
  let r;
  try {
    r = await page("stats");
  } catch (e) {
    return fill(box, overviewNav(part), el("p", { class: "error", text: String(e) }));
  }
  const go = { search: () => showTab("search"), unsure: () => { showTab("unsure"); window.onPage("unsure"); },
    unread: () => { showTab("unread"); window.onPage("unread"); }, dups: () => openView((v) => showDups(v, "proposed"), { tab: "overview" }) };
  fill(box, overviewNav(part),
    el("div", { class: "cards" }, r.cards.map((c) => el("div", { class: "stat" }, el("b", { text: String(c.value) }),
      c.go ? el("a", { text: c.name, onclick: go[c.go] }) : el("span", { text: c.name })))),
    el("p", { class: "muted", text: r.kinds.map((k) => `${k.kind}: ${k.count}`).join(" · ") }),
    el("h3", { text: "Імпорти" }),
    r.batches.length ? el("table", {},
      el("tr", {}, ["#", "Папка", "Коли", "Результат"].map((t) => el("th", { text: t }))),
      r.batches.map((b) => el("tr", {}, el("td", { text: String(b.id) }), el("td", { text: b.root || "" }),
        el("td", { text: when(b.started) }), el("td", { text: b.summary }))))
      : el("p", { class: "muted", text: "Імпортів ще не було." }));
}

function voteBar(v) {
  return el("span", { class: `vbar ${v > 0 ? "for" : "against"}`, style: `width:${Math.min(120, Math.abs(v) * 17).toFixed(0)}px` });
}

function voteWord(v) {
  return v > 0.3 ? "за" : v < -0.3 ? "проти" : "не важить";
}

async function loadVotes(box, all = false) {
  if (!box.childElementCount) note(box, "Збираю голоси графів…");
  let r;
  try {
    r = await page("votes", { all });
  } catch (e) {
    return fill(box, overviewNav("votes"), el("p", { class: "error", text: String(e) }));
  }
  const line = el("span", { class: "muted" });
  const again = el("button", { class: "quiet", text: "Перерахувати", onclick: async () => {
    again.disabled = true;
    try { await change("regroup", {}, line); line.textContent = "Фонове групування перерахує події, коли дійде черга."; } catch { again.disabled = false; }
  } });
  if (r.empty) {
    return fill(box, overviewNav("votes"), el("p", { class: "muted", text: r.asked ? "Події ще будуються у фоні." : "Подій із графів ще немає." }), el("div", { class: "row" }, again, line));
  }
  const pause = r.pause ? (r.pause >= 3600 ? `${(r.pause / 3600).toFixed(1)} год` : `${Math.round(r.pause / 60)} хв`) : "—";
  let last = null;
  const weights = r.weights.map((w) => {
    const name = w.graph === last ? "" : w.graph + (w.graph === "вигляд" || w.graph === "що це" ? " (CLIP)" : "");
    last = w.graph;
    return el("tr", {}, el("td", {}, el("b", { text: name })), el("td", { text: w.level }),
      el("td", { class: "num", text: `${voteWord(w.vote)} ${w.vote > 0 ? "+" : ""}${w.vote.toFixed(1)}` }), el("td", {}, voteBar(w.vote)));
  });
  const cmp = r.compare || {};
  const partRow = (p, from) => el("div", { class: "sub-part" },
    el("a", { text: `частина · ${p.count} файлів`, onclick: () => openView((v) => showVotesPart(v, p.index), { tab: "overview" }) }),
    " ", el("span", { class: "muted small", text: p.span }),
    strip(p.sample));
  fill(box, overviewNav("votes"),
    el("p", { class: "muted", text: "Так фонове групування будує «Події». Зйомка: усе, що знято за один вихід; кадри з годинником ідуть підряд без паузи, довшої за " + pause + " (цю паузу система вивчила з твого архіву). Частини всередині: що саме знято; кожен граф голосує за пару файлів, а вагу голосу система теж вивчила сама. Жоден голос не певний на всі сто." }),
    el("div", { class: "row" }, again, el("span", { class: "muted small", text: `пораховано ${when(r.computed)}` }), line),
    el("p", { text: `Файлів: ${r.files ?? "?"}. Пар для порівняння: ${r.pairs ?? "?"}. Зйомок: ${r.total}, частин у них: ${r.parts}.` }),
    cmp.pairs_new ? el("p", { class: "muted small", text: `З пар у зйомках ${cmp.pairs_both} з ${cmp.pairs_new} разом і в попередніх подіях; з попередніх пар нові події зберегли ${cmp.pairs_both} з ${cmp.pairs_old}.` }) : null,
    el("details", { class: "lcat" }, el("summary", { text: "Чого навчилась система: голос кожного графа" }),
      el("table", {}, el("tr", {}, ["Граф", "Що він бачить у парі", "Голос", ""].map((t) => el("th", { text: t }))), weights)),
    el("h3", { text: `Зйомки (${r.total})` }),
    r.sessions.map((s_) => el("div", { class: "event" },
      el("b", { text: s_.span }), " ", el("span", { class: "badge", text: `${s_.count} файлів` }),
      s_.parts.length > 1 ? [" ", el("span", { class: "badge", text: `частин: ${s_.parts.length}` })] : null,
      s_.parts.map(partRow))),
    r.sessions.length < r.total ? el("button", { class: "quiet", text: `Показати всі ${r.total}`, onclick: () => loadVotes(box, true) }) : null);
}

function whyTable(ex, apart) {
  if (!ex.pairs) return el("p", { class: "muted", text: "Нема пар для порівняння." });
  const rows = [...ex.graphs].sort((a, b) => (apart ? a.vote - b.vote : b.vote - a.vote)).map((g) => {
    let seen = g.known ? `найчастіше «${g.level}» (${Math.round(g.share * 100)} % пар)` : "не знає";
    if (g.known && g.known < 0.95) seen += `, знає для ${Math.round(g.known * 100)} % пар`;
    const kinds = (k) => k.map(([n, c]) => `${n} ${c}`).join(", ");
    const extra = g.graph === "що це" && ex.kinds_a.length ? el("div", { class: "muted small", text: `тут: ${kinds(ex.kinds_a)}${ex.kinds_b ? `; там: ${kinds(ex.kinds_b)}` : ""}` }) : null;
    return el("tr", {}, el("td", { text: g.graph + (g.graph === "вигляд" || g.graph === "що це" ? " (CLIP)" : "") }),
      el("td", {}, seen, extra),
      el("td", { class: `num ${g.vote > 0.3 ? "for" : g.vote < -0.3 ? "against" : "muted"}`, text: `${g.vote > 0 ? "+" : ""}${g.vote.toFixed(1)}` }));
  });
  return [
    el("p", {}, `Пар: ${ex.pairs}. У середньому ці пари «з однієї зйомки» на `, el("b", { text: `${Math.round(ex.p_avg * 100)} %` }),
      ` (щоб бути однією подією, треба в середньому ≥ 50 %) → `, el("b", { text: ex.p_avg >= 0.5 ? "разом" : "окремо" }),
      `. Найсильніша пара: ${Math.round(ex.p_max * 100)} %.`),
    el("table", {}, el("tr", {}, ["Граф", "Що бачить між ними", "Голос у середньому"].map((t) => el("th", { text: t }))),
      el("tr", {}, el("td", {}, el("b", { text: "будь-які два файли" })), el("td", { class: "muted", text: "вихідна точка: два випадкові файли архіву майже ніколи не з однієї зйомки" }), el("td", { class: "num", text: `${ex.start > 0 ? "+" : ""}${ex.start.toFixed(1)}` })),
      rows),
  ];
}

async function showVotesPart(v, index) {
  note(v, "Рахую, чому ці файли разом…");
  let r;
  try {
    r = await page("votes_part", { index });
  } catch (e) {
    return fill(v, backLink("← Голоси графів"), el("p", { class: "error", text: String(e) }));
  }
  fill(v, backLink("← Голоси графів"),
    el("h2", {}, r.span, " ", el("span", { class: "badge", text: `${r.count} файлів` })),
    r.siblings > 1 ? el("p", { class: "muted", text: `Частина зйомки, де всього ${r.siblings} частин(и).` }) : null,
    gallery(r.files, false),
    el("h3", { text: "Чому ці файли разом" }), whyTable(r.why, false),
    el("h3", { text: "Сусідні частини (до доби від цієї): чому окремо" }),
    r.near.length ? r.near.map((n_) => el("div", { class: "event" },
      el("a", { text: n_.span, onclick: () => openView((x) => showVotesPart(x, n_.index), { open: (x) => showVotesPart(x, index) }) }),
      " ", el("span", { class: "badge", text: `${n_.count} файлів` }), strip(n_.sample),
      el("details", {}, el("summary", { text: "Чому окремо від цієї частини" }), whyTable(n_.why, true))))
      : el("p", { class: "muted", text: "Поруч у часі інших частин нема." }));
}

const loaders = { overview: () => loadOverview(), setup: loadSetup, findings: loadFindings, labels: loadLabels, unsure: loadUnsure, unread: loadUnread, journal: loadJournal, folders: () => loadFolders(), trash: () => loadTrash() };

window.onPage = (tab) => {
  if (loaders[tab]) loaders[tab]();
};
