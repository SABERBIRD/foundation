// The review pages of the old app, now in the window: «Знахідки», «Мітки», «Невпевнено», «Не розібрано»,
// «Журнал», «Папки», «Кошик», and the views opened from them (one finding, one label, one file).
// Every change is the user's: the window shows it at once and the core writes it behind.

const page = (name, args = {}) => invoke("page", { name, args });
const act = (name, args = {}) => invoke("act", { name, args });

function when(t) {
  return humanDate(t);
}

// Only the small preview (or a small original, as the core decides), so a long list never makes the
// window decode full photos; `big` shows the original of one file on its own.
function thumbOf(h, big) {
  const src = h.thumb || (big ? h.path : null);
  return src ? el("img", { src: convertFileSrc(src), loading: "lazy", decoding: "async", alt: "" }) : picture(h);
}

function note(target, text, cls = "muted") {
  target.replaceChildren(el("p", { class: cls, text }));
}

// ---------------------------------------------------------------- the view with a way back

const back = []; // kept for old callers; the way back is nav.js's history

// Open a view (one finding, one label, one file, one folder). nav.js keeps it in the history, so back and
// forward bring it back as it was left; `key` names what it shows, so opening the same again is no new step.
// While the core answers, the page already shows its shape, never an empty page.
function openView(builder, from, key) {
  navView(builder, key);
  showTab("view");
  $("view").replaceChildren(viewShape());
  return builder($("view"));
}

function backLink(text) {
  return el("p", {}, el("a", { class: "back", onclick: goBack }, icon("arrow-left"), text.replace(/^← /, "")));
}

// «Назад» on a page is the same step back as the mouse's side button, Alt+← or a swipe (nav.js).
function goBack() {
  navBack();
}

// A grid of files like «Усі файли» (a double-click opens Quick Look); `pickable` gives tiles a tick box.
function gallery(files, pickable) {
  const picked = new Set();
  const grid = el("div", { class: "hits gallery jgrid" }, files.map((h) => {
    const card = hitCard(h, files);
    if (pickable) {
      const box = el("input", { type: "checkbox", class: "tick", "aria-label": "Вибрати", onclick: (e) => {
        e.stopPropagation();
        if (e.target.checked) picked.add(h.id); else picked.delete(h.id);
        card.classList.toggle("ticked", e.target.checked);
      } });
      card.append(box);
    }
    return card;
  }));
  grid.picked = picked;
  grid.picking = (on) => grid.classList.toggle("picking", on);
  return grid;
}

// ---------------------------------------------------------------- «Знахідки»

let findingsPage = 1;

async function loadFindings() {
  const list = $("findings-list");
  if (!list.childElementCount) note(list, "");
  try {
    const r = await page("findings", { sort: "date", page: findingsPage });
    findingsPage = r.page;
    list.replaceChildren(...r.groups.map(findingCard));
    const sub = $("findings-sub");
    if (sub) sub.textContent = r.total ? `Скриня помітила ${r.total} ${plural(r.total, "річ", "речі", "речей")}. Нічого не зміниться, поки ти не скажеш «Так».` : "";
    if (!r.groups.length) list.replaceChildren(el("div", { class: "empty" }, icon("sparkles"), el("p", { class: "empty-title", text: "Знахідок поки немає" }), el("p", { class: "muted", text: "Коли Скриня помітить події й схожі файли, вони з'являться тут." })));
    const n = $("n-findings");
    if (n) n.textContent = r.total ? String(r.total) : "";
    fill($("findings-pager"),
      r.page > 1 ? el("button", { class: "quiet", onclick: () => { findingsPage--; loadFindings(); } }, icon("chevron-left"), "Новіші") : null,
      r.page < r.pages ? el("button", { class: "quiet", onclick: () => { findingsPage++; loadFindings(); } }, "Давніші", icon("chevron-right")) : null);
  } catch (e) {
    note(list, plain(e), "error");
  }
}

// One finding: its pictures, what it is, when, how many files; a proposal is answered right on the card.
function findingCard(g) {
  const open = () => openView((v) => showFinding(v, g.key), { tab: "findings" }, `finding:${g.key}`);
  const answer = async (how, ev) => {
    ev.stopPropagation();
    card.classList.add("gone");
    try {
      await act("review_finding", { key: g.key, act: how, files: [] });
      card.remove();
      loadSideCounts();
    } catch (e) {
      card.classList.remove("gone");
      toast(plain(e));
    }
  };
  const away = async (name, args, ev) => {
    ev.stopPropagation();
    card.classList.add("gone");
    try {
      await act(name, args);
      card.remove();
      loadSideCounts();
    } catch (e) {
      card.classList.remove("gone");
      toast(plain(e));
    }
  };
  const named = (ev) => away("name_finding", { key: g.key, name: g.hint }, ev);
  const dismiss = (ev) => away("dismiss_finding", { key: g.key }, ev);
  const card = el("div", { class: `finding k-${g.kind}`, "data-key": g.key, tabindex: "0", onclick: open, onkeydown: (e) => e.key === "Enter" && e.target === card && open() },
    el("div", { class: "samples n" + Math.min(3, g.samples.length) }, g.samples.slice(0, 3).map((s) => el("span", {}, thumbOf(s)))),
    el("div", { class: "finding-text" },
      el("h3", { text: g.name || dayRange(g.from, g.to) || "Подія" }),
      el("p", { class: "muted" }, filesText(g.count), g.name && dayRange(g.from, g.to) ? el("span", { class: "nw", text: dayRange(g.from, g.to) }) : null),
      el("p", { class: "finding-q", text: findingQuestion(g) }),
      // every card is answered right here: a proposal by itself; the same thing by its label, or on its
      // page, where it gets a name; «Ні» puts it away until its files change
      el("div", { class: "finding-actions" },
        el("button", { class: "yes", text: "Так", onclick: (e) => (g.proposal ? answer("all", e) : g.hint ? named(e) : (e.stopPropagation(), openView((v) => showFinding(v, g.key, { name: true }), { tab: "findings" }))) }),
        el("button", { class: "no", text: "Ні", onclick: (e) => (g.proposal ? answer("reject", e) : dismiss(e)) }))));
  return card;
}

// What Скриня asks about a finding, the same words on its card and on its page.
function findingQuestion(g) {
  return g.proposal
    ? (g.kind === "event" ? "Це одна подія?" : g.label ? `Поставити мітку «${g.label}»?` : "Зібрати їх під однією міткою?")
    : g.hint ? `Поставити мітку «${g.hint}» на всі?`
    : g.kind === "same" ? "Це та сама річ на різних зйомках?" : g.kind === "series" ? "Це одна серія відвідувань?" : g.reason || "Подивитися, що знайдено?";
}

async function showFinding(v, key, opts = {}) {
  let g;
  try {
    g = await page("finding", { key });
  } catch (e) {
    v.replaceChildren(backLink("← До знахідок"), el("p", { class: "error", text: plain(e) }));
    return;
  }
  const status = el("p", { class: "muted" });
  const files = g.visits.length ? [] : g.files;
  const body = el("div", { "data-selscope": "" });
  const done = async (name, args, saying) => {
    status.className = "muted";
    status.textContent = saying;
    v.querySelectorAll(".actions button, .selbar button").forEach((b) => (b.disabled = true));
    try {
      await act(name, args);
      status.textContent = "";
      // the list stays where it was: only the answered finding leaves it
      for (const c of $("findings-list").querySelectorAll(".finding")) if (c.dataset.key === key) c.remove();
      loadSideCounts();
      goBack();
    } catch (e) {
      status.className = "error";
      status.textContent = plain(e);
      v.querySelectorAll(".actions button, .selbar button").forEach((b) => (b.disabled = false));
    }
  };
  let actions = null;
  let bar = null;
  if (g.proposal) {
    actions = el("div", { class: "row actions" },
      el("button", { text: g.kind === "event" ? "Так, це подія" : "Так", onclick: () => done("review_finding", { key, act: "all", files: [] }, "") }),
      el("button", { class: "quiet", text: "Ні", onclick: () => done("review_finding", { key, act: "reject", files: [] }, "") }));
    // part of it: select the files, as anywhere else, and answer for them only
    bar = selectionBar(body, (ids) => [
      el("button", { text: "Так, лише вибрані", onclick: () => done("review_finding", { key, act: "selected", files: ids }, "Записую…") }),
    ], { changed: () => showFinding(v, key, opts) });
  } else if (g.can_name) {
    const name = el("input", { maxlength: "165", placeholder: "Як це назвати?", spellcheck: "false" });
    if (opts.name) setTimeout(() => name.focus(), 0);
    const put = () => name.value.trim() && done("name_finding", { key, name: name.value }, "Ставлю мітку…");
    name.addEventListener("keydown", (e) => e.key === "Enter" && put());
    actions = el("div", { class: "row actions" }, name, el("button", { text: `Поставити на ${filesText(g.count)}`, onclick: put }),
      el("button", { class: "quiet", text: "Ні", title: "Прибрати цю знахідку, поки її файли не зміняться", onclick: () => done("dismiss_finding", { key }, "") }));
    // only some of them: select the files and give the label to those
    bar = selectionBar(body, (ids) => [
      labelPicker(ids, (n) => done("mark", { files: ids, name: n, sign: 1 }, "Ставлю мітку…")),
    ], { changed: () => showFinding(v, key, opts) });
  } else if (g.label) {
    actions = el("div", { class: "row actions" }, el("button", { class: "quiet", text: "Сторінка мітки", onclick: () => window.openLabel(g.label, { open: (x) => showFinding(x, key) }) }));
  }
  fill(body,
    g.visits.length ? null : gallery(files, false),
    g.visits.map((vis) => [el("h3", { text: vis.title }), el("p", { class: "muted", text: filesText(vis.files.length) }), gallery(vis.files, false)]));
  fill(v,
    backLink("← До знахідок"),
    el("h2", { text: g.name || dayRange(g.from, g.to) || "Подія" }),
    el("p", { class: "muted", text: [g.name ? dayRange(g.from, g.to) : "", filesText(g.count)].filter(Boolean).join(" · ") }),
    g.proposal || g.can_name ? el("p", { class: "finding-q", text: findingQuestion(g) }) : null,
    actions, status, bar, body);
}

// ---------------------------------------------------------------- small pieces shared by the pages

// A file tile with buttons of its own (the buttons do not open the file).
function tile(h, ...extra) {
  return el("div", { class: "hit wide", onclick: (e) => openView((v) => fileView(v, h.id), { tab: currentTab() }, `file:${h.id}`) },
    el("div", { class: "thumb" }, thumbOf(h)),
    el("div", { class: "name", text: h.name }),
    ...extra.map((x) => (x instanceof Node ? (x.addEventListener("click", (e) => e.stopPropagation()), x) : x)));
}

// One file in the view: what the search shows (media, text, speech) and below it the review part of the
// old file page: the file's labels in one list with their «так / ні / ×», the date, the trash and what is near.
function fileView(v, id) {
  const holder = el("article", { class: "detail file-page", id: "view-file" });
  const card = el("div", { class: "file-card" });
  v.replaceChildren(backLink("← Назад"), holder, card);
  openFile(id, null, "view-file");
  fileCard(card, id);
}
window.openFileView = (id) => openView((v) => fileView(v, id), { tab: currentTab() }, `file:${id}`);

async function fileCard(box, id, toast) {
  let c;
  try {
    c = await page("file_card", { id });
  } catch (e) {
    note(box, plain(e), "error");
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

  // one list of the file's labels, alphabetically: labels have no types, so no groups
  const seenF = new Set();
  const fileLabels = c.branches.flatMap((b) => b.labels)
    .filter((l) => l.kind !== "facet" && l.kind !== "date" && !seenF.has(l.id) && seenF.add(l.id))
    .sort((a, b) => a.shown.localeCompare(b.shown, "uk"));
  const labelList = fileLabels.length ? el("div", { class: "chips file-labels" }, fileLabels.map(chip)) : null;
  const more = c.more.length ? el("details", {}, el("summary", { text: "Ще мітки" }), c.more.map((l) => [labelLink(l), " "])) : null;

  // + мітка
  const name = el("input", { maxlength: "165", placeholder: "Назва мітки", list: "label-names", spellcheck: "false" });
  const add = async () => {
    if (!name.value.trim()) return;
    try { await change("mark", { files: [id], name: name.value, sign: 1 }, line); } catch { return; }
    again();
  };
  name.addEventListener("keydown", (e) => e.key === "Enter" && add());
  const adder = el("div", { class: "row addl" }, name, el("button", { class: "quiet", text: "Додати мітку", onclick: add }));

  // the date: the user's own above EXIF and the name
  const dt = el("input", { type: "datetime-local", value: (c.taken_at || "").slice(0, 16) });
  const setDate = async (use, date = "") => {
    try { await change("set_date", { id, use, date }, line); } catch { return; }
    again({ text: "Дату змінено." });
  };
  const dateBox = el("div", { class: "row wrap date-edit", hidden: "" },
    c.date_options.map((o) => el("button", { class: "quiet", text: `${o.label}: ${humanDate(o.date)}`, onclick: () => setDate(o.use) })),
    dt, el("button", { text: "Зберегти", onclick: () => dt.value && setDate("custom", dt.value) }),
    c.date_user ? el("button", { class: "quiet", text: "Як було", onclick: () => setDate("clear") }) : null);
  const date = el("div", { class: "date-row" },
    c.date_doubt ? el("p", { class: "warn small", text: c.date_doubt }) : null,
    el("a", { class: "more-link", text: "Змінити дату…", onclick: () => { dateBox.hidden = !dateBox.hidden; } }),
    dateBox);
  const facts = [
    c.duration ? `Тривалість: ${clock(c.duration)}` : null,
    c.pages ? `Сторінок: ${c.pages}` : null,
  ].filter(Boolean).map((t) => el("div", { class: "muted small", text: t }));

  const trash = c.trashed_at
    ? el("div", { class: "warn" }, `У кошику з ${when(c.trashed_at)}. `,
        c.trash_kept ? el("a", { text: "файл, що лишився", onclick: () => window.openFileView(c.trash_kept) }) : null, " ",
        el("button", { onclick: async () => { try { await change("restore", { files: [id] }, line); } catch { return; } again(); } }, icon("undo-2"), "Відновити"))
    : el("button", { class: "quiet",
        onclick: async () => { try { await change("trash", { files: [id], how: "button" }, line); } catch { return; } again({ text: "Файл у кошику." }); } }, icon("trash-2"), "У кошик");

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
    el("h3", { text: "Мітки" }), labelList, more, adder,
    line,
    near.length ? [el("h3", { text: "Поруч" }), near] : null);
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
    fill(v, backLink("← До файлу"), el("p", { class: "error", text: plain(e) }));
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
    if (line) { line.className = "error"; line.textContent = plain(e); }
    throw e;
  }
}

// ---------------------------------------------------------------- «Мітки»

async function loadLabels() {
  const box = $("labels");
  let r, a;
  try {
    [r, a] = await Promise.all([page("labels"), page("albums")]);
  } catch (e) {
    return note(box, plain(e), "error");
  }
  const line = el("p", { class: "muted" });
  const albums = a.labels.map((l) => el("div", { class: "album", tabindex: "0", onclick: () => openLabel(l.id, { tab: "labels" }),
    onkeydown: (e) => e.key === "Enter" && openLabel(l.id, { tab: "labels" }) },
    el("div", { class: "cover" }, l.thumb ? el("img", { src: convertFileSrc(l.thumb), loading: "lazy", decoding: "async", alt: "" }) : icon("tag")),
    el("div", { class: "name", text: l.name }),
    el("div", { class: "sub", text: filesText(l.files) })));
  const pairRow = (p, buttons) => {
    const row = el("div", { class: "twin" },
      el("span", {}, el("a", { text: p.a.name, onclick: () => openLabel(p.a.id, { tab: "labels" }) }), " і ",
        el("a", { text: p.b.name, onclick: () => openLabel(p.b.id, { tab: "labels" }) })));
    row.append(...buttons(row));
    return row;
  };
  const answer = (p, act_, row) => change("label_pair", { a: p.a.id, b: p.b.id, act: act_ }, line, row).then(loadLabels).catch(() => {});
  const twins = el("div", { class: "twins" });
  fill(box,
    el("h2", { text: "Мітки" }),
    albums.length ? el("div", { class: "albums" }, albums)
      : el("div", { class: "empty" }, icon("tag"), el("p", { class: "empty-title", text: "Міток ще немає" }), el("p", { class: "muted", text: "Мітки з'являться, коли ти підтвердиш знахідки або назвеш людей." })),
    twins,
    r.same.length ? [el("h3", { text: "Можливо, одне й те саме" }),
      r.same.map((p) => pairRow(p, (row) => [
        el("button", { text: "Об'єднати", onclick: () => answer(p, "merge", row) }),
        el("button", { class: "quiet", text: "Це різні", onclick: () => answer(p, "distinct", row) })]))] : null,
    r.parts.length ? [el("h3", { text: "Можливо, частина іншої" }),
      r.parts.map((p) => pairRow(p, (row) => [
        el("button", { text: "Так, частина", onclick: () => answer(p, "part", row) }),
        el("button", { class: "quiet", text: "Ні", onclick: () => answer(p, "distinct", row) })]))] : null,
    line);
  showTwins(twins);
}

// ---------------------------------------------------------------- one label

window.openLabel = (id, from) => openView((v) => showLabelPage(v, id), from, `label:${id}`);

async function showLabelPage(v, id) {
  let l;
  try {
    l = await page("label", { id });
  } catch (e) {
    return v.replaceChildren(backLink("← Назад"), el("p", { class: "error", text: plain(e) }));
  }
  const line = el("p", { class: "muted" });
  const again = () => showLabelPage(v, id);
  const run = (name, args, gone) => change(name, args, line, gone).then(again).catch(() => {});

  // the name: a double click renames it in place, as an album in Photos
  const title = el("h2", { class: "album-title", text: l.title, title: l.can_rename ? "Двічі клацни, щоб перейменувати" : "" });
  const rename = () => {
    if (!l.can_rename) return;
    const input = el("input", { class: "album-title-edit", value: l.name, maxlength: "165", spellcheck: "false" });
    const done = (save) => {
      const name = input.value.trim();
      if (save && name && name !== l.name) run("rename", { id, name });
      else input.replaceWith(title);
    };
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") done(true);
      if (e.key === "Escape") { e.stopPropagation(); done(false); }
    });
    input.addEventListener("blur", () => done(true));
    title.replaceWith(input);
    input.focus();
    input.select();
  };
  title.addEventListener("dblclick", rename);

  // other names live in the label's note; they are shown and changed in a small sheet
  const otherNames = () => {
    const chips = el("div", { class: "chips" });
    const err = el("p", { class: "error small" });
    const load = async () => {
      try {
        const info = await invoke("label_info", { id });
        chips.replaceChildren(...(info.aliases.length ? info.aliases.map((a) => el("span", { class: "chip" }, a.text,
          a.in === "note" ? el("button", { text: "×", title: "Прибрати", onclick: () => invoke("label_alias_remove", { id, alias: a.text }).then(load) }) : null))
          : [el("span", { class: "muted small", text: "Інших назв ще немає." })]));
      } catch (e) {
        err.textContent = plain(e);
      }
    };
    const input = el("input", { placeholder: "Інша назва", spellcheck: "false" });
    const add = () => input.value.trim() && invoke("label_alias_add", { id, alias: input.value }).then(() => { input.value = ""; load(); }).catch((e) => (err.textContent = plain(e)));
    input.addEventListener("keydown", (e) => e.key === "Enter" && add());
    sheet(`Інші назви «${l.name}»`,
      [el("p", { class: "muted small", text: "Пошук знайде мітку й за цими назвами." }), chips, el("div", { class: "row" }, input, el("button", { class: "quiet", text: "Додати", onclick: add })), err]);
    load();
    input.focus();
  };
  // merge: only into a label that already exists, picked from the list; typing only filters it
  const mergeWith = () => {
    const input = el("input", { placeholder: "Знайти мітку", spellcheck: "false", role: "combobox", "aria-expanded": "true" });
    const list = el("div", { class: "merge-list", role: "listbox" });
    const err = el("p", { class: "error small" });
    const ask = el("p", { class: "small", hidden: true });
    const go = el("button", { text: "Об'єднати", disabled: true });
    let rows = [], at = 0, picked = null, seq = 0, d;
    const mark = () => rows.forEach((r, i) => { r.classList.toggle("on", i === at); r.setAttribute("aria-selected", i === at); if (i === at) r.scrollIntoView({ block: "nearest" }); });
    const pick = (t) => {
      picked = t;
      ask.hidden = false;
      const n = l.count ?? 0;
      const goes = n % 10 === 1 && n % 100 !== 11 ? "перейде" : "перейдуть";
      ask.textContent = `${filesText(n)} мітки «${l.name}» ${goes} у «${t.name}» (зараз ${filesText(t.files)}). Мітки «${l.name}» більше не буде.`;
      go.disabled = false;
      go.focus();
    };
    const load = async () => {
      const my = ++seq;
      const text = input.value.trim();
      let found;
      try {
        found = text ? await invoke("label_suggest", { text, limit: 12 }) : (await invoke("labels_all")).slice(0, 40);
      } catch (e) { err.textContent = plain(e); return; }
      if (my !== seq) return;
      const seen = new Set();
      found = found.filter((t) => t.id && t.id !== id && !seen.has(t.id) && seen.add(t.id));
      picked = null; go.disabled = true; ask.hidden = true; at = 0;
      rows = found.map((t, i) => el("div", { class: "merge-row", role: "option", onclick: () => { at = i; mark(); pick(t); } },
        el("span", { class: "name", text: t.name }), el("span", { class: "muted small", text: filesText(t.files) })));
      list.replaceChildren(...(rows.length ? rows : [el("p", { class: "muted small", text: text ? "Такої мітки немає. Щоб змінити назву, є «Перейменувати»." : "Інших міток ще немає." })]));
      rows._data = found;
      mark();
    };
    input.addEventListener("input", load);
    input.addEventListener("keydown", (e) => {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); at = Math.max(0, Math.min(rows.length - 1, at + (e.key === "ArrowDown" ? 1 : -1))); mark(); }
      if ((e.key === "Enter" || e.key === "Tab") && rows.length) { e.preventDefault(); pick(rows._data[at]); }
    });
    go.onclick = () => picked && change("merge", { id, into_id: picked.id }, err)
      .then((r) => { d.close(); showLabelPage(v, r.label); toast(`«${l.name}» тепер у «${picked.name}».`); }).catch(() => {});
    d = sheet(`Об'єднати «${l.name}» з іншою міткою`, [el("p", { class: "muted small", text: "Вибери мітку, у яку перейдуть усі файли цієї." }), input, list, ask, err], [go], { cancel: "Скасувати" });
    input.focus();
    load();
  };
  const period = () => {
    const from = el("input", { type: "date", value: l.period?.from || "" });
    const to = el("input", { type: "date", value: l.period?.to || "" });
    let d;
    d = sheet("Період мітки", [el("p", { class: "muted small", text: "Поза цими датами мітка сама на файли не ставиться." }),
      el("div", { class: "row" }, el("span", { text: "з" }), from, el("span", { text: "по" }), to)],
      [el("button", { text: "Зберегти", onclick: () => { d.close(); run("period", { id, from: from.value, to: to.value }); } })]);
  };
  const menu = moreMenu([
    l.can_rename ? ["Перейменувати", rename] : null,
    l.can_rename ? ["Інші назви…", otherNames] : null,
    l.can_merge ? ["Об'єднати з іншою міткою…", mergeWith] : null,
    l.period ? ["Період…", period] : null,
    l.folder ? [`Поставити на всі файли папки`, () => run("adopt", { id })] : null,
    l.project && !l.project.sure ? ["Це один проєкт", () => run("project", { id, yes: true })] : null,
    l.project ? ["Це просто папка", () => run("project", { id, yes: false })] : null,
    [l.hidden ? "Показувати файли всюди" : "Сховати з усіх файлів", () => run("hide_label", { id })],
    l.delete ? "-" : null,
    l.delete ? [l.delete, () => { if (confirm(`${l.delete}? ${l.delete_hint}.`)) change("delete_label", { id }, line).then(goBack).catch(() => {}); }, { danger: true }] : null,
  ]);

  // the files; what to do with them shows only once some are selected
  const body = el("div", { "data-selscope": "" });
  const bar = selectionBar(body, (ids, clear, changed) => {
    const after = () => { clear(); again(); };
    const nearIds = new Set(l.near.map((h) => h.id));
    const vetoIds = new Set(l.vetoed.map((h) => h.id));
    const inNear = ids.every((i) => nearIds.has(i));
    const inVeto = ids.every((i) => vetoIds.has(i));
    return [
      inNear ? el("button", { text: `Додати до «${l.name}»`, onclick: () => change("mark", { files: ids, label: id, sign: 1 }, line).then(after).catch(() => {}) }) : null,
      inVeto ? el("button", { text: `Повернути в «${l.name}»`, onclick: () => change("unmark", { files: ids, label: id }, line).then(after).catch(() => {}) }) : null,
      // «Прибрати» this label, or any other the files carry: the label chips in the bar
      labelPicker(ids, (name) => change("mark", { files: ids, name, sign: 1 }, line).then(changed).catch(() => {})),
      el("button", { class: "quiet", text: "У кошик", onclick: () => change("trash", { files: ids, how: "button" }, line).then(after).catch(() => {}) }),
    ];
  }, { changed: again });
  const grid = (files) => gallery(files, false);
  fill(body,
    l.sections.length
      ? l.sections.map((sec) => [el("h3", {}, sec.id ? el("a", { text: sec.name, onclick: () => openLabel(sec.id, { open: (x) => showLabelPage(x, id) }) }) : sec.name, ` · ${filesText(sec.files.length)}`),
          grid(sec.files)])
      : grid(l.files),
    l.near.length ? [el("h3", { text: "Поруч у часі" }), el("p", { class: "muted small", text: "Ці файли зроблено в той самий час, але мітки на них немає." }), grid(l.near)] : null,
    l.vetoed.length ? [el("h3", { text: `Позначено: не «${l.name}»` }), grid(l.vetoed)] : null);

  // the top: the first picture as a big cover, the name over it, how many files and over which days
  const all = l.sections.length ? l.sections.flatMap((s) => s.files) : l.files;
  const days = all.map((h) => h.taken_at).filter(Boolean).sort();
  const meta = [filesText(l.count), days.length ? dayRange(days[0], days[days.length - 1]) : "",
    l.hidden || l.hidden_above ? "сховано з інших місць" : ""].filter(Boolean).join(" · ");
  fill(v,
    el("div", { class: "hero" + (all.some((h) => h.thumb) ? "" : " bare") },
      cover(all),
      el("button", { class: "hero-btn back", "aria-label": "Назад", title: "Назад", onclick: goBack }, icon("arrow-left")),
      el("div", { class: "hero-more" }, menu),
      el("div", { class: "hero-text" }, title, el("p", { class: "hero-meta", text: meta }))),
    line, bar, body);
}

// a label's cover: the first picture, at its own size where the window can show it, else its preview
function cover(files) {
  const h = files.find((f) => f.thumb);
  if (!h) return null;
  const img = el("img", { class: "hero-img", alt: "", decoding: "async" });
  const own = h.path && /\.(jpe?g|png|webp|gif|avif)$/i.test(h.path);
  img.src = convertFileSrc(own ? h.path : h.thumb);
  if (own) img.onerror = () => { img.onerror = null; img.src = convertFileSrc(h.thumb); };
  // a picture smaller than the header is not stretched into blocks: it shows whole and sharp in the
  // middle, over a blurred copy of itself
  img.addEventListener("load", () => {
    const w = img.clientWidth, hh = img.clientHeight;
    if (!w || img.naturalWidth >= w * 0.9 && img.naturalHeight >= hh * 0.9) return;
    if (img.nextElementSibling?.classList.contains("hero-sharp")) return;
    img.classList.add("soft");
    img.after(el("img", { class: "hero-sharp", alt: "", src: img.src }));
  });
  return img;
}

// ---------------------------------------------------------------- «Невпевнено»

async function loadUnsure() {
  const box = $("unsure");
  if (!box.childElementCount) note(box, "Збираю сумніви…");
  let u;
  try {
    u = await page("unsure");
  } catch (e) {
    return note(box, plain(e), "error");
  }
  const line = el("p", { class: "muted" });
  const yesNo = (files, label, yes, no, gone) => [
    el("button", { onclick: () => change("mark", { files, label, sign: yes[1], review: true }, line, gone).catch(() => {}) }, yes[2] ? icon(yes[2]) : null, yes[0]), " ",
    el("button", { class: "quiet", onclick: () => change("mark", { files, label, sign: no[1], review: true }, line, gone).catch(() => {}) }, no[2] ? icon(no[2]) : null, no[0])];

  // the same yes/no cards as «Знахідки»: the file at the left, the question and Так/Ні at the right
  const questions = u.questions.filter((q) => q.file).map((q) => {
    const add = q.sign > 0;
    const sign = (s) => (e) => { e.stopPropagation(); change("mark", { files: [q.file.id], label: q.label, sign: s, review: true }, line, card).catch(() => {}); };
    const card = el("div", { class: "finding k-q", tabindex: "0", onclick: () => openView((v) => fileView(v, q.file.id), { tab: "unsure" }) },
      el("div", { class: "samples n1" }, el("span", {}, thumbOf(q.file))),
      el("div", { class: "finding-text" },
        el("h3", { text: q.file.name }),
        q.sources.length ? el("p", { class: "muted src" }, "Схожі файли: ",
          q.sources.slice(0, 3).map((x, i) => [i ? ", " : "", icon(x.yes ? "check" : "x"), x.name || "файл недоступний"])) : null,
        el("p", { class: "finding-q", text: add ? `Додати «${q.name}»?` : `Прибрати «${q.name}»?` }),
        el("div", { class: "finding-actions" },
          el("button", { class: "yes", text: "Так", onclick: sign(add ? 1 : -1) }),
          el("button", { class: "no", text: "Ні", onclick: sign(add ? -1 : 1) }))));
    return card;
  });
  // the same card as on «Дублікати»
  const dups = u.dups.map((d) => {
    let card;
    const sizes = d.files.map((h) => h.size || 0);
    d.extra_bytes = sizes.reduce((a, b) => a + b, 0) - Math.max(0, ...sizes);
    card = dupCard(d, {
      acts: [
        el("button", { class: "quiet", text: d.exact ? "Зберегти дублікати" : "Зберегти всі", onclick: () => change("keep_all", { group: d.group }, line, card).catch(() => {}) }),
        d.exact ? null : el("button", { class: "quiet", text: "Це різні файли", onclick: () => change("not_dups", { group: d.group }, line, card).catch(() => {}) }),
      ].filter(Boolean),
      fileButton: (h, t) => el("button", { class: "quiet", text: "У кошик", onclick: () => change("trash", { files: [h.id], dup_group: d.group, how: "dups" }, line, t).catch(() => {}) }),
    });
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
    el("h2", { text: "Невпевнено" }),

    line,
    questions.length ? [el("h3", { text: "Уточнити мітки" }), el("div", { class: "findings" }, questions)] : null,
    dups.length ? [el("h3", { text: `Дублікати і схожі файли (${dups.length})` }),

      el("p", {}, el("a", { text: "Усі групи й що пішло в кошик", onclick: () => openView((v) => showDups(v, "proposed"), { tab: "unsure" }) })), dups] : null,
    labels,
    u.other.length ? el("div", { class: "group" }, el("strong", { text: "Дати не збігаються" }),

      el("div", { class: "hits" }, u.other.map((h) => tile(h, el("div", { class: "why small", text: h.why || "" }))))) : null,
    !questions.length && !dups.length && !labels.length && !u.other.length ? el("p", { class: "muted", text: "Сумнівів немає." }) : null);
}

// ---------------------------------------------------------------- «Вміст не розібрано»

async function loadUnread() {
  const box = $("unread");
  if (!box.childElementCount) note(box, "");
  let r;
  try {
    r = await page("service", { name: "Вміст не розібрано" });
  } catch (e) {
    return note(box, plain(e), "error");
  }
  const body = el("div", { "data-selscope": "" });
  const line = el("p", { class: "muted" });
  const bar = selectionBar(body, (ids, clear, changed) => [
    labelPicker(ids, (name) => change("mark", { files: ids, name, sign: 1 }, line).then(changed).catch(() => {})),
    el("button", { class: "quiet", text: "У кошик", onclick: () => change("trash", { files: ids, how: "button" }, line).then(() => { clear(); loadUnread(); loadSideCounts(); }).catch(() => {}) }),
  ], { changed: loadUnread });
  fill(body, r.files.length ? gallery(r.files, false) : null);
  fill(box,
    el("h2", { text: "Не вдалося прочитати" }),
    r.files.length
      ? el("p", { class: "muted", text: "Ці файли збережено, але прочитати їх не вийшло: можливо, вони пошкоджені. Їх видно в пошуку за назвою й датою." })
      : el("div", { class: "empty" }, icon("check"), el("p", { class: "empty-title", text: "Усі файли прочитано" })),
    line, bar, body);
}

// ---------------------------------------------------------------- «Журнал»

async function loadJournal() {
  const box = $("journal");
  if (!box.childElementCount) note(box, "Читаю журнал…");
  let r;
  try {
    r = await page("journal");
  } catch (e) {
    return note(box, plain(e), "error");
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

    line,
    el("table", { class: "journal" },
      el("tr", {}, ["Коли", "Дія", "Що", "Подробиці", ""].map((h) => el("th", { text: h }))), rows));
}

// ---------------------------------------------------------------- «Папки»

let folderPath = "";

async function loadFolders(path = folderPath) {
  if (path !== folderPath && typeof navFolders === "function") navFolders(path);
  folderPath = path;
  const box = $("folders");
  let r;
  try {
    r = await page("folder", { path });
  } catch (e) {
    return note(box, plain(e), "error");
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

// «Кошик» as «Нещодавно видалені» in Photos: newest first, in groups by who put the files there (as the
// journal tells it), each file with when and where it lay. Select files to put them back; the page keeps
// its place: the restored files leave, the rest stay where they were.
const TRASH_GROUPS = [
  ["user", "Ти поклав сюди"],
  ["folder", "Разом із папками, які ти прибрав з архіву"],
  ["old-dups", "Стара версія Скрині прибрала як копії"],
  ["unknown", "Не записано, хто поклав (старіша версія Скрині)"],
];
function trashGroup(o) {
  if (!o) return "unknown";
  return o.kind === "user" && !o.how ? "unknown" : o.kind;
}
// who put a file in the bin: a short line over its tile, and the whole story when the pointer rests on it
function trashLine(f) {
  const o = f.origin || {};
  const at = o.at ? humanDate(o.at, { short: true }) : "";
  const how = { key: ["Delete", "клавішею Delete"], button: ["«У кошик»", "кнопкою «У кошик»"], dups: ["як копію", "як зайву копію"] }[o.how];
  let short = "", long = [];
  if (o.kind === "user" && how) { short = `${how[0]} · ${at}`; long.push(`Ти поклав ${how[1]}, ${at}`); }
  else if (o.kind === "folder") { short = `з папкою «${folderName(o.folder)}»`; long.push(`Разом із папкою «${folderName(o.folder)}», яку ти прибрав з архіву, ${at}`); }
  else if (o.kind === "old-dups") { short = "стара версія"; long.push(f.why && f.why !== "у кошику" ? `Стара версія Скрині: ${f.why}` : "Стара версія Скрині прибрала як копію"); }
  else if (at) { short = at; long.push(`У кошику з ${at}; хто поклав, не записано`); }
  if (f.was && o.kind !== "folder") long.push(`лежав у «${folderName(f.was.replace(/[\\/][^\\/]*$/, ""))}»`);
  if (o.restored) { short += short ? " · ↺" : "↺"; long.push(o.restored === 1 ? "ти вже раз його відновлював" : `ти вже відновлював його ${o.restored} рази`); }
  return [short, long.join(" · ")];
}

async function loadTrash() {
  const box = $("trash");
  let r;
  try {
    r = await page("trash", { source: "" });
  } catch (e) {
    return note(box, plain(e), "error");
  }
  const line = el("p", { class: "muted" });
  const body = el("div", { "data-selscope": "" });
  const count = el("p", { class: "muted" });
  const recount = () => {
    const n = body.querySelectorAll(".hit").length;
    count.textContent = n ? "Файли лежать тут, доки ти їх не відновиш. Сама Скриня нічого сюди не кладе і кошик не очищає." : "";
    for (const sec of body.querySelectorAll(".trash-group")) {
      const k = sec.querySelectorAll(".hit").length;
      sec.hidden = !k;
      sec.firstChild.textContent = `${sec.dataset.title} (${k})`;
    }
    if (!n) fill(body, el("div", { class: "empty" }, icon("trash-2"), el("p", { class: "empty-title", text: "Кошик порожній" })));
  };
  // restoring takes the files out of the page in place: no reload, so the list does not jump
  const restore = (ids, clear) => change("restore", { files: ids }, line).then(() => {
    clear();
    for (const c of [...body.querySelectorAll(".hit")]) if (ids.includes(c._hit?.id)) c.remove();
    recount();
    loadSideCounts();
    toast(ids.length === 1 ? "Файл повернуто на місце" : `${filesText(ids.length)} повернуто на місце`);
  }).catch(() => {});
  const bar = selectionBar(body, (ids, clear) => [
    el("button", { text: "Відновити", onclick: () => restore(ids, clear) }),
  ], { labels: false });
  for (const [kind, title] of TRASH_GROUPS) {
    const files = r.files.filter((f) => trashGroup(f.origin) === kind);
    if (!files.length) continue;
    const g = gallery(files, false);
    for (const [i, t] of [...g.querySelectorAll(".hit")].entries()) {
      const [text, whole] = trashLine(files[i]);
      if (text) t.append(el("div", { class: "trash-why", text }));
      if (whole) t.title = whole;
    }
    body.append(el("section", { class: "trash-group", "data-title": title }, el("h3", { text: `${title} (${files.length})` }), g));
  }
  fill(box, el("h2", { text: "Кошик" }), count, line, bar, body);
  recount();
}

// ---------------------------------------------------------------- one card for duplicates and similar files

// Every group of copies or similar files, here and in «Невпевнено», is the same card: a line that says what
// kind of group it is and why Скриня thinks so, then each file in the same format — picture, name, folder,
// date (and where the date came from), size, width × height for pictures and videos, when it was added.
// What differs inside a group is marked, so it is plain how alike the files are.
const DATE_FROM = { exif: "Знято", video: "Знято", document: "Створено", filename: "Дата з назви файлу", mtime: "Змінено", import: "Додано" };
function dupFacts(h) {
  const date = h.taken_at ? `${DATE_FROM[h.date_from] || "Дата"}: ${humanDate(h.taken_at)}` : h.changed_at ? `Змінено: ${humanDate(h.changed_at)}` : "Дата невідома";
  const pixels = h.width && h.height ? `${h.width} × ${h.height}` : "";
  const long = h.duration ? `${Math.floor(h.duration / 60)}:${String(Math.round(h.duration % 60)).padStart(2, "0")}` : "";
  const where = h.trashed ? `У кошику${h.was ? `, був ${placeText(h.was)}` : ""}` : `Папка: ${placeText(h.lies || h.rel).replace(/^у папці /, "").replace(/^у головній папці$/, "головна папка архіву")}`;
  return { name: h.name, where, date, size: bytesText(h.size), pixels, long, added: h.added_at ? `Додано в архів: ${humanDate(h.added_at, { short: true })}` : "" };
}
function dupProof(g) {
  if (g.place) return "Вміст збігається байт у байт. Скриня зберігає такий файл один раз, тому зайвого місця він не займає.";
  if (g.exact) return "Ті самі пікселі: картинка однакова до крапки, різняться лише дані файлу (назва, дата, папка).";
  const out = [];
  const px = g.files.filter((h) => h.width && h.height).map((h) => [h.width * h.height, `${h.width} × ${h.height}`]).sort((a, b) => a[0] - b[0]);
  if (px.length > 1 && px[0][0] !== px[px.length - 1][0]) out.push(`Зменшена копія: ${px[0][1]} проти ${px[px.length - 1][1]}`);
  const times = g.files.filter((h) => h.taken_at && (h.date_from === "exif" || h.date_from === "video")).map((h) => Date.parse(h.taken_at)).filter((t) => !isNaN(t));
  if (times.length > 1) {
    const gap = Math.round((Math.max(...times) - Math.min(...times)) / 1000);
    if (gap === 0) out.push("Знято в ту саму секунду");
    else if (gap < 120) out.push(`${gap} с між кадрами`);
  }
  const how = new Set(g.files.map((h) => h.how).filter(Boolean));
  if (!out.length) out.push(how.has("схожий кадр серії") ? "Кадри однієї серії, майже однакові на вигляд" : "Схоже, це інша версія того самого знімка");
  if (g.sure != null && g.sure < 1) out.push(`Скриня впевнена на ${Math.round(g.sure * 100)} %`);
  return out.join(". ") + ".";
}
// `acts` gives the buttons under the card; `fileButton(h, t)` the button under a file
function dupCard(g, { acts = [], fileButton = null } = {}) {
  const facts = g.files.map(dupFacts);
  const differs = (k) => new Set(facts.map((f) => f[k])).size > 1;
  const keys = ["name", "where", "date", "size", "pixels", "long", "added"].filter((k) => facts.some((f) => f[k]));
  const marked = new Set(keys.filter(differs));
  const head = g.place ? (g.files.length > 1 ? `Той самий файл у ${g.files.length} папках` : "Той самий файл, доданий кілька разів") : filesText(g.files.length);
  const room = g.extra_bytes ? ` · зайве місце ${bytesText(g.extra_bytes)}` : "";
  const box = el("div", { class: "group dupcard" },
    el("p", { class: "dup-head" }, el("b", { text: head }), el("span", { class: "muted", text: room })),
    el("p", { class: "dup-proof", text: dupProof(g) }),
    el("div", { class: "dup-files" }, g.files.map((h, i) => {
      const t = el("div", { class: "dup-file" + (h.trashed ? " gone" : "") },
        el("div", { class: "thumb", onclick: () => openView((v) => fileView(v, h.id), { tab: currentTab() }, `file:${h.id}`) }, thumbOf(h)),
        el("ul", { class: "dup-facts" }, keys.map((k) => facts[i][k] ? el("li", { class: (k === "name" ? "nm " : "") + (marked.has(k) ? "diff" : ""), text: facts[i][k], title: marked.has(k) ? "Цим файли групи відрізняються" : "" }) : null)));
      if (fileButton) t.append(fileButton(h, t));
      return t;
    })),
    acts.length ? el("div", { class: "row group-actions" }, acts) : null);
  return box;
}

// One group per set of copies or similar shots, in three tabs. A group moves between them only by what
// the user does: «Зберегти дублікати» → «Погоджені»; «Це різні файли» → gone (the archive remembers the
// set and learns from both answers); a new file in the group brings it back to «Пропозиції»; files in
// the bin show under «Видалені» with where they were. Real duplicates (the same bytes or the same pixels)
// and similar files are two parts with their own names; the surest groups come first. No badges.
let dupsTab = "proposed";
const capital = (t) => (t ? t[0].toUpperCase() + t.slice(1) : t);

async function showDups(v, tab = dupsTab) {
  dupsTab = tab;
  const page_ = v.id === "dups";
  let r;
  try {
    r = await page("dups");
  } catch (e) {
    return fill(v, page_ ? null : backLink("← Назад"), el("p", { class: "error", text: plain(e) }));
  }
  const line = el("p", { class: "muted" });
  const again = () => { showDups(v, dupsTab); loadSideCounts(); };
  const fileButton = (canAct) => (h) => !canAct ? null
    : h.trashed ? el("button", { class: "quiet", onclick: () => change("restore", { files: [h.id] }, line).then(again).catch(() => {}) }, icon("undo-2"), "Відновити")
    : el("button", { class: "quiet", text: "У кошик", onclick: () => change("trash", { files: [h.id], dup_group: h._group, how: "dups" }, line).then(again).catch(() => {}) });
  // «Це різні файли»: the group goes at once; the toast can take it back, and so can «Знову шукати дублі»
  // in the «…» menu of any of its files later
  const notDups = (g, box) => change("not_dups", { group: g.group }, line, box).then(() => {
    const ids = g.files.filter((h) => !h.trashed).map((h) => h.id);
    const undo = el("button", { class: "quiet", onclick: async () => {
      $("toast").hidden = true;
      try { await act("dups_again", { files: ids }); } catch (e) { return toast(plain(e)); }
      again();
    } }, icon("undo-2"), "Повернути");
    toast("Більше не пропоную ці файли разом", undo);
    again();
  }).catch(() => {});
  const card = (g, canAgree) => {
    for (const h of g.files) h._group = canAgree ? g.group : "";
    let box;
    const acts = canAgree ? [
      el("button", { class: "quiet", text: g.exact ? "Зберегти дублікати" : "Зберегти всі", title: "Ці файли потрібні всі. Група перейде в «Погоджені».",
        onclick: () => change("keep_all", { group: g.group }, line, box).then(again).catch(() => {}) }),
      // the same pixels in every file cannot be a mistake of the search
      g.exact ? null : el("button", { class: "quiet", text: "Це різні файли", title: "Разом їх більше не запропоную.", onclick: () => notDups(g, box) }),
    ].filter(Boolean) : [];
    box = dupCard(g, { acts, fileButton: fileButton(tab !== "agreed") });
    return box;
  };
  // the same file added in several folders: one record, shown in each place; said as one card like the rest
  const placeCard = (p) => {
    const files = p.places.length
      ? [p.kept, ...p.places.filter((x) => x !== p.kept)].map((rel) => ({ ...p.file, lies: rel, rel, name: String(rel).split(/[\\/]/).pop() }))
      : [{ ...p.file, lies: p.kept || p.file.rel }];
    const box = dupCard({ place: true, files });
    if (p.from && p.from.length > 1) box.querySelector(".dup-proof").append(` Додано з папок ${p.from.map((x) => `«${x || "без назви"}»`).join(", ")}.`);
    return box;
  };
  const split = (list) => [list.filter((g) => g.exact), list.filter((g) => !g.exact)];
  const parts = {
    proposed: split(r.proposed),
    agreed: split(r.agreed),
    deleted: split(r.deleted),
  };
  const [same, similar] = parts[tab];
  const places = tab === "proposed" ? r.places : [];
  const nSame = same.length + places.length;
  const section = (title, about, items, empty) => el("section", { class: "dup-part" },
    el("h3", { text: `${title} (${items.length})` }),
    el("p", { class: "muted small", text: about }),
    items.length ? items : el("p", { class: "muted", text: empty }));
  const room = [
    r.same_bytes ? `Дублікати займають ${bytesText(r.same_bytes)}` : "Дублікати зайвого місця не займають",
    r.similar_bytes ? `схожі файли ще ${bytesText(r.similar_bytes)}` : "",
    r.agreed_bytes ? `з усього цього навмисних ${bytesText(r.agreed_bytes)}` : "",
  ].filter(Boolean).join(", ") + ".";
  const bin = r.bin_bytes ? ` У кошику з них лежить ще ${bytesText(r.bin_bytes)}.` : "";
  const t = r.totals;
  const tabBtn = (id, text, n) => el("button", { class: id === tab ? "on" : "", text: `${text} (${n})`, onclick: () => showDups(v, id) });
  const word = { proposed: "Пропозицій немає.", agreed: "Тут будуть групи, які ти вирішиш зберегти.", deleted: "У кошику немає файлів із цих груп." }[tab];
  fill(v,
    page_ ? null : backLink("← Назад"),
    el("h2", { text: "Дублікати і схожі файли" }),
    el("p", { class: "muted", text: room + bin }),
    el("nav", { class: "sub" }, tabBtn("proposed", "Пропозиції", t.proposed + r.places.length), tabBtn("agreed", "Погоджені", t.agreed), tabBtn("deleted", "Видалені", t.deleted)),
    line,
    section("Дублікати", "Однакові файли: той самий вміст байт у байт або ті самі пікселі.",
      [...places.map(placeCard), ...same.map((g) => card(g, tab === "proposed"))], word),
    section("Схожі", "Не однакові, але дуже схожі: зменшені копії, інші версії, кадри однієї серії.",
      similar.map((g) => card(g, tab === "proposed")), word));
}

// ---------------------------------------------------------------- which page to fill when its tab opens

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
    return fill(box, overviewNav(part), el("p", { class: "error", text: plain(e) }));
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
    return fill(box, overviewNav("votes"), el("p", { class: "error", text: plain(e) }));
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
    return fill(v, backLink("← Голоси графів"), el("p", { class: "error", text: plain(e) }));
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

const loaders = { overview: () => loadOverview(), findings: loadFindings, labels: loadLabels, unsure: loadUnsure, unread: loadUnread, journal: loadJournal, folders: () => loadFolders(), trash: () => loadTrash(), dups: () => showDups($("dups")) };

window.onPage = (tab) => {
  if (loaders[tab]) loaders[tab]();
};
