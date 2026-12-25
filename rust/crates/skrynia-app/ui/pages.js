// The review pages of the old app, now in the window: «Знахідки», «Мітки», «Невпевнено», «Не розібрано»,
// «Журнал», «Папки», «Кошик», and the views opened from them (one finding, one label, one file).
// Every change is the user's: the window shows it at once and the core writes it behind.

const page = (name, args = {}) => invoke("page", { name, args });
// a page read anew each time: in the bin the days go by though nothing changes
const pageNow = (name, args = {}) => coreRouted("page", { name, args });
// Putting files in the bin asks first about the ones that have links (askLinks); what went is in `trashed`.
const act = async (name, args = {}) => {
  if (name !== "trash") return invoke("act", { name, args });
  const files = await askLinks(args.files || []);
  if (!files.length) throw new Error("Файл лишився на місці");
  const r = await invoke("act", { name, args: { ...args, files } });
  return { ...r, trashed: files };
};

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

let findingsTotal = 0;
// the line over the list, said again when an answer takes a finding away
function findingsSay(less = 0) {
  findingsTotal = Math.max(0, findingsTotal - less);
  const sub = $("findings-sub");
  const n = findingsTotal;
  if (sub) sub.textContent = n ? `Скриня має ${n} ${plural(n, "пропозицію", "пропозиції", "пропозицій")} щодо міток. Нічого не зміниться, поки ти не скажеш «Так».` : "";
}

async function loadFindings() {
  const list = $("findings-list");
  if (!list.childElementCount) note(list, "");
  try {
    const r = await page("findings", { sort: "date", page: findingsPage, checks: true });
    findingsPage = r.page;
    list.replaceChildren(...r.groups.map(findingCard));
    findingsTotal = r.total;
    findingsSay();
    if (!r.groups.length) list.replaceChildren(el("div", { class: "empty" }, icon("sparkles"), el("p", { class: "empty-title", text: "Знахідок поки немає" }), el("p", { class: "muted", text: "Коли Скриня помітить файли, яким бракує мітки чи яким мітка зайва, питання з'являться тут." })));
    const n = $("n-findings");
    if (n) n.textContent = r.total ? String(r.total) : "";
    fill($("findings-pager"),
      r.page > 1 ? el("button", { class: "quiet", onclick: () => { findingsPage--; loadFindings(); } }, icon("chevron-left"), "Новіші") : null,
      r.page < r.pages ? el("button", { class: "quiet", onclick: () => { findingsPage++; loadFindings(); } }, "Давніші", icon("chevron-right")) : null);
  } catch (e) {
    note(list, plain(e), "error");
  }
}

// Every finding is one question about a label (docs 2026-12-13, 14:28 and 15:16). `g.ask` says which:
// «add» — these files seem related and share no label: put one on them (its name can be changed first);
// «missing» — most files like these carry «X», these don't; «extra» — «X» seems not to fit these files;
// «merge» — «A» and «B» hold nearly the same files; «split» — «A» falls into two parts «B» and «C».
// Under the question one line says what «Так» and «Ні» do to the files. No kinds of groups reach the window.
const nameOf = (l) => (l && typeof l === "object" ? l.name : "") || "";
// the label a question is about: «about» from the core ({id, name}); «label» there is only its id
const aboutOf = (g) => g.about || (g.label && typeof g.label === "object" ? g.label : null);
function askKind(g) {
  return ["add", "missing", "extra", "merge", "split"].includes(g.ask) ? g.ask : "add";
}
function nameField(value, label) {
  const f = el("input", { class: "ask-name", maxlength: "60", value: value || "", placeholder: "Назва мітки", spellcheck: "false", "aria-label": label || "Назва мітки" });
  f.addEventListener("click", (e) => e.stopPropagation());
  f.addEventListener("dblclick", (e) => e.stopPropagation());
  return f;
}
function labelAsk(g, { files = g.count, onYes, onNo, focus = false, fields = true } = {}) {
  const kind = askKind(g);
  const x = nameOf(aboutOf(g)), y = nameOf(g.other);
  const what = el("p", { class: "ask-what muted small" });
  const yes = el("button", { class: "yes", text: "Так" });
  const no = el("button", { class: "no", text: "Ні" });
  const never = "Ні — нічого не зміниться, і цього більше не пропоную.";
  let q, rows = [], inputs = [], answer, say;
  if (kind === "missing") {
    q = `Бракує мітки «${x}» на ${filesText(files)}?`;
    answer = () => ({ name: x });
    say = () => (what.textContent = `Так — на ${filesText(files)} стане мітка «${x}». ${never}`);
  } else if (kind === "extra") {
    q = `Мітка «${x}» зайва на ${filesText(files)}?`;
    answer = () => ({ name: x });
    say = () => (what.textContent = `Так — з ${filesText(files)} зникне мітка «${x}», самі файли лишаться. ${never}`);
  } else if (kind === "merge") {
    // the name is his to give (the user, 2026-12-14): the field starts empty, «Злити» waits for it, and a
    // click on it lists the two labels to pick one of them
    const field = mergeName([x, y], () => say());
    const name = field.input;
    inputs = [name];
    yes.textContent = "Злити";
    q = `Злити «${x}» і «${y}» в одну?`;
    rows = [el("div", { class: "ask-row" }, el("span", { class: "muted small", text: "Одна мітка" }), field.box)];
    answer = () => ({ name: name.value.trim() });
    say = () => {
      const n = name.value.trim();
      const gone = [x, y].filter((k) => k !== n).map((k) => `«${k}»`).join(" і ");
      what.textContent = n
        ? `Злити — файли обох міток матимуть одну мітку «${n}», ${gone} ${[x, y].includes(n) ? "зникне" : "зникнуть"}. Ні — обидві мітки лишаться, і цього більше не пропоную.`
        : "Напиши назву спільної мітки або вибери одну з двох. Ні — обидві мітки лишаться, і цього більше не пропоную.";
      yes.disabled = !n;
    };
  } else if (kind === "split") {
    const [b0, c0] = g.names || [];
    const b = nameField(b0, "Назва першої частини"), c = nameField(c0, "Назва другої частини");
    inputs = [b, c];
    const partN = g.after?.[1]?.count ?? g.sets?.[1]?.count;
    const splitQ = (bn, cn) => bn === x
      ? `Відокремити ${partN ? filesText(partN) + " " : ""}від мітки «${x}» у нову мітку «${cn || "…"}»?`
      : `Розділити мітку «${x}» на «${bn || "…"}» і «${cn || "…"}»?`;
    q = splitQ(b0 || "", c0 || "");
    rows = [el("label", { class: "ask-row" }, el("span", { class: "muted small", text: "Перша" }), b),
      el("label", { class: "ask-row" }, el("span", { class: "muted small", text: "Друга" }), c)];
    answer = () => ({ name: b.value.trim(), names: [b.value.trim(), c.value.trim()] });
    say = () => {
      const [bn, cn] = [b.value.trim(), c.value.trim()];
      qn.textContent = splitQ(bn, cn);
      const keep = [bn, cn].includes(x) ? (bn === x ? cn : bn) : "";
      what.textContent = bn && cn && bn !== cn
        ? keep
          ? `Так — «${x}» лишиться на файлах своєї частини, а файли другої отримають мітку «${keep}». Ні — «${x}» лишиться як є, і цього більше не пропоную.`
          : `Так — замість «${x}» стануть дві мітки, «${bn}» і «${cn}», кожна на своїх файлах. Ні — «${x}» лишиться як є, і цього більше не пропоную.`
        : "Дай другій частині свою назву. Ні — мітка лишиться як є, і цього більше не пропоную.";
      yes.disabled = !(bn && cn && bn !== cn);
    };
  } else {
    const name = nameField(g.suggest);
    inputs = [name];
    q = `Поставити мітку на ${filesText(files)}?`;
    rows = [el("label", { class: "ask-row" }, el("span", { class: "muted small", text: "Мітка" }), name)];
    answer = () => ({ name: name.value.trim() });
    say = () => {
      const n = name.value.trim();
      what.textContent = n
        ? `Так — на ${filesText(files)} стане мітка «${n}». ${never}`
        : `Введи коротку назву мітки. ${never}`;
      yes.disabled = !n;
    };
  }
  const qn = el("p", { class: "finding-q" }, q);
  const go = () => { if (!yes.disabled) onYes(answer()); };
  for (const f of inputs) {
    f.addEventListener("input", say);
    f.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Enter") go();
      if (e.key === "Escape") f.blur();
    });
  }
  yes.onclick = (e) => { e.stopPropagation(); go(); };
  no.onclick = (e) => { e.stopPropagation(); onNo(); };
  if (focus && inputs[0]) setTimeout(() => (inputs[0].value ? inputs[0].select() : inputs[0].focus()), 0);
  say();
  return { box: el("div", { class: "label-ask k-" + kind }, qn, fields ? rows : null, what, el("div", { class: "finding-actions" }, yes, no)),
    inputs, yes, no, answer, kind, ready: () => !yes.disabled };
}

// what «Так» did, said once in a toast
function answered(kind, a, n, g) {
  const x = nameOf(aboutOf(g)), y = nameOf(g.other);
  if (kind === "extra") return `Мітку «${x}» прибрано з ${filesText(n)}`;
  if (kind === "merge") return `«${x}» і «${y}» тепер одна мітка «${a.name}»`;
  if (kind === "split") return `«${x}» розділено на «${a.names[0]}» і «${a.names[1]}»`;
  return `Мітку «${a.name}» поставлено на ${filesText(n)}`;
}

// After every merge of two labels the toast offers «Повернути»: both labels come back as they were,
// with their names, aliases, settings and exactly their files (docs: decisions.md, «Повернути після злиття»).
function mergedToast(text, labels, after) {
  const back = el("button", { class: "quiet", onclick: async () => {
    $("toast").hidden = true;
    try {
      await act("undo_merge", { labels });
      toast("Мітки повернуто, як були до об'єднання.");
      loadSideCounts();
      if (after) after();
    } catch (e) { toast(plain(e)); }
  } }, icon("undo-2"), "Повернути");
  toast(text + " ", back);
}

// The list keeps the rule of every list in Скриня: a click selects a card, a double click or Enter opens it.
function findingCard(g) {
  const open = () => openView((v) => showFinding(v, g.key), { tab: "findings" }, `finding:${g.key}`);
  const answer = async (yes, a = {}) => {
    card.classList.add("gone");
    try {
      const r = await act("answer_finding", { key: g.key, yes, name: a.name || "", names: a.names || [], files: [] });
      card.remove();
      findingsSay(1);
      loadSideCounts();
      if (yes && ask.kind === "merge" && r.label) mergedToast(answered(ask.kind, a, g.count, g), [r.label]);
      else if (yes) toast(answered(ask.kind, a, g.count, g));
    } catch (e) {
      card.classList.remove("gone");
      toast(plain(e));
    }
  };
  const ask = labelAsk(g, { onYes: (a) => answer(true, a), onNo: () => answer(false) });
  const when = dayRange(g.from, g.to);
  const card = el("div", { class: "finding", "data-key": g.key, tabindex: "0",
    // one click opens, as everywhere since 2026-12-15; its own buttons and fields keep their clicks
    onclick: (e) => { if (!e.target.closest("button, input, textarea, select, a, label, .label-ask")) open(); },
    onkeydown: (e) => e.key === "Enter" && e.target === card && open() },
    el("div", { class: "samples n" + Math.min(3, g.samples.length) }, g.samples.slice(0, 3).map((s) => el("span", {}, thumbOf(s)))),
    el("div", { class: "finding-text" },
      el("p", { class: "muted small", text: [filesText(g.count), when].filter(Boolean).join(", ") }),
      ask.box));
  return card;
}

// A merge or a split shows what is now and what will be, on one screen (docs 2026-12-13, 15:30): every set
// under its caption, and a file that is on one side only is marked, so the difference is seen, not counted.
function setsView(g, body, ask, before = g.before || [], after = g.after || []) {
  const ids = (sets) => new Set(sets.flatMap((s) => s.files.map((h) => h.id)));
  const inAfter = ids(after);
  const kind = ask.kind;
  // marks only where every set came whole (a long set is cut to its first files, and a file cut from one
  // list would look as if it were on one side only)
  const whole = [...before, ...after].every((s) => (s.count ?? s.files.length) === s.files.length);
  // a file in only one of the two labels (merge), or in neither part (split)
  const lone = (h, set) => !whole || set !== "before" ? false
    : kind === "merge" ? before.length > 1 && before.filter((s) => s.files.some((f) => f.id === h.id)).length === 1
    : kind === "split" ? !inAfter.has(h.id) : false;
  const mark = (h, set) => {
    if (!lone(h, set)) return null;
    const where = kind === "merge" ? before.find((s) => s.files.some((f) => f.id === h.id)) : null;
    return el("span", { class: "set-mark", text: kind === "merge" ? `лише в «${where.name}»` : "не пасує жодній частині" });
  };
  const about = nameOf(aboutOf(g));
  const chip = (n) => el("span", { class: "tok label" }, "#" + n);
  const setBox = (s, side, caption) => el("section", { class: "set" },
    el("h4", { class: "set-cap" }, caption || (s.name ? chip(s.name) : s.caption === about && about ? chip(about) : el("span", { text: s.caption || "" })),
      el("span", { class: "muted small", text: filesText(s.count ?? s.files.length) })),
    el("div", { class: "set-files" }, s.files.map((h) => tile(h, mark(h, side)))));
  if (!after.length) return fill(body, el("div", { class: "sets n" + before.length }, before.map((s) => setBox(s, "set"))));
  // the captions of what will be follow the names typed above, so «Так» does what the screen shows
  const capOf = (i) => {
    const t = el("span", { class: "tok label" });
    const f = ask.inputs[kind === "merge" ? 0 : i];
    const set = () => (t.textContent = "#" + ((f && f.value.trim()) || (kind === "merge" ? "" : after[i]?.name) || "…"));
    f?.addEventListener("input", set);
    set();
    return t;
  };
  fill(body,
    el("p", { class: "sets-head", text: "Зараз" }),
    el("div", { class: "sets n" + before.length }, before.map((s) => setBox(s, "before"))),
    el("p", { class: "sets-head", text: "Після «Так»" }),
    el("div", { class: "sets n" + after.length }, after.map((s, i) => setBox(s, "after", capOf(i)))));
}

async function showFinding(v, key, opts = {}) {
  let g;
  try {
    g = await page("finding", { key });
  } catch (e) {
    v.replaceChildren(backLink("← До знахідок"), el("p", { class: "error", text: plain(e) }));
    return;
  }
  drawFinding(v, key, g, opts);
}

// the finding's page from its data (the window tests draw a merge and a split with it, S29)
function drawFinding(v, key, g, opts = {}) {
  const status = el("p", { class: "muted" });
  const body = el("div", { "data-selscope": "" });
  let ask;
  const done = async (yes, a = {}, files = []) => {
    status.className = "muted";
    status.textContent = yes ? "Записую…" : "";
    v.querySelectorAll(".label-ask button, .selbar button").forEach((b) => (b.disabled = true));
    try {
      const r = await act("answer_finding", { key, yes, name: a.name || "", names: a.names || [], files });
      status.textContent = "";
      // the list stays where it was: only the answered finding leaves it
      for (const c of $("findings-list").querySelectorAll(".finding")) if (c.dataset.key === key) { c.remove(); findingsSay(1); }
      loadSideCounts();
      if (yes && ask.kind === "merge" && r.label) mergedToast(answered(ask.kind, a, files.length || g.count, g), [r.label]);
      else if (yes) toast(answered(ask.kind, a, files.length || g.count, g));
      goBack();
    } catch (e) {
      status.className = "error";
      status.textContent = plain(e);
      v.querySelectorAll(".label-ask button, .selbar button").forEach((b) => (b.disabled = false));
    }
  };
  if (!g.ask && g.label && !g.proposal && !g.can_name) {
    fill(v, backLink("← До знахідок"), el("h2", { text: g.name }),
      el("button", { class: "quiet", text: "Сторінка мітки", onclick: () => window.openLabel(g.label, { open: (x) => showFinding(x, key) }) }), gallery(g.files, false));
    return;
  }
  ask = labelAsk(g, { onYes: (a) => done(true, a), onNo: () => done(false), focus: !!opts.name });
  // only some of them: select the files and answer «Так» for those
  const bar = selectionBar(body, (ids) => [
    el("button", { text: "Так, лише вибраним", onclick: () => ask.ready() ? done(true, ask.answer(), ids) : ask.inputs[0]?.focus() }),
  ], { changed: () => showFinding(v, key, opts) });
  if ((ask.kind === "merge" || ask.kind === "split") && g.before) setsView(g, body, ask);
  else if (g.sets && g.sets.length && g.sets.every((x) => x && x.files)) setsView(g, body, ask, g.sets, []);
  else fill(body, gallery(g.files, false));
  fill(v,
    backLink("← До знахідок"),
    el("p", { class: "muted", text: [filesText(g.count), dayRange(g.from, g.to)].filter(Boolean).join(", ") }),
    ask.box, status, bar, body);
}

// ---------------------------------------------------------------- small pieces shared by the pages

// A file tile with buttons of its own (the buttons do not select or open it): a click selects it, a double
// click opens it in the viewer with its neighbours, as every tile does.
function tile(h, ...extra) {
  const card = hitCard(h, null);
  card.classList.add("wide");
  for (const x of extra) {
    if (x instanceof Node) { x.addEventListener("click", (e) => e.stopPropagation()); x.addEventListener("dblclick", (e) => e.stopPropagation()); }
    if (x) card.append(x);
  }
  return card;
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
  const answer = (p, act_, row, name) => change("label_pair", { a: p.a.id, b: p.b.id, act: act_, name: name || "" }, line, row)
    .then(() => { keepPlace($("labels"), loadLabels); if (act_ === "merge") mergedToast(`«${p.a.name}» і «${p.b.name}» тепер одна мітка.`, [p.a.id, p.b.id], () => keepPlace($("labels"), loadLabels)); })
    .catch(() => {});
  const twins = el("div", { class: "twins" });
  fill(box,
    el("h2", { text: "Мітки" }),
    albums.length ? el("div", { class: "albums" }, albums)
      : el("div", { class: "empty" }, icon("tag"), el("p", { class: "empty-title", text: "Міток ще немає" }), el("p", { class: "muted", text: "Мітки з'являться, коли ти підтвердиш знахідки або назвеш людей." })),
    twins,
    r.same.length ? [el("h3", { text: "Можливо, одне й те саме" }),
      r.same.map((p) => pairRow(p, (row) => [
        mergeRow([p.a.name, p.b.name], (name) => answer(p, "merge", row, name),
          el("button", { class: "quiet", text: "Це різні", onclick: () => answer(p, "distinct", row) }))]))] : null,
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
  // after a change the page is drawn again where it was (keepPlace), never from the top
  const again = () => keepPlace(v, () => showLabelPage(v, id));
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

  // other names live in the label's note; they are shown and changed here on the page (docs: «Інші назви»
  // under one plain line, edited in place, not in a popup)
  const otherNames = () => {
    const chips = el("div", { class: "chips alias-chips" });
    const err = el("p", { class: "error small" });
    const load = async () => {
      try {
        const info = await invoke("label_info", { id });
        chips.replaceChildren(...(info.aliases.length ? info.aliases.map((a) => el("span", { class: "chip" }, a.text,
          a.in === "note" ? el("button", { class: "x", text: "×", title: "Прибрати", "aria-label": `Прибрати «${a.text}»`,
            onclick: () => invoke("label_alias_remove", { id, alias: a.text }).then(load).catch((e) => (err.textContent = plain(e))) }) : null))
          : [el("span", { class: "muted small", text: "Інших назв ще немає." })]));
      } catch (e) {
        err.textContent = plain(e);
      }
    };
    const input = el("input", { placeholder: "Додати іншу назву", spellcheck: "false", "aria-label": "Інша назва" });
    const addBtn = el("button", { class: "quiet", text: "Додати", disabled: true });
    input.addEventListener("input", () => (addBtn.disabled = !input.value.trim()));
    const add = () => input.value.trim() && invoke("label_alias_add", { id, alias: input.value })
      .then(() => { input.value = ""; addBtn.disabled = true; err.textContent = ""; load(); }).catch((e) => (err.textContent = plain(e)));
    addBtn.onclick = add;
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") add();
      if (e.key === "Escape") { e.stopPropagation(); input.value = ""; addBtn.disabled = true; input.blur(); }
    });
    load();
    return el("div", { class: "label-set" },
      el("div", { class: "set-name" }, "Інші назви", el("small", { text: "Слова, за якими теж знайдеться ця мітка. Їх бачиш лише ти." })),
      el("div", { class: "alias-edit" }, chips, el("div", { class: "row" }, input, addBtn), err));
  };
  // a switch with its one plain line, as in Settings
  const flagRow = (name, hint, on, flip) => {
    const box = el("input", { type: "checkbox", "aria-label": name });
    box.checked = on;
    box.addEventListener("change", () => flip(box.checked).catch(() => { box.checked = !box.checked; }));
    return el("div", { class: "set-row" },
      el("div", { class: "set-name" }, name, el("small", { text: hint })),
      el("div", { class: "set-ctl" }, el("label", { class: "switch" }, box, el("span"))));
  };
  const flag = (f) => (on) => change("label_flag", { id, flag: f, on }, line).then(again);
  const settings = () => !l.can_rename && !l.can_flag ? null : el("section", { class: "label-settings set-list" },
    flagRow("Показувати файли мітки скрізь",
      l.hidden ? "Вимкнено: у «Усіх файлах» їх не видно, доки не вибереш саму мітку."
        : "Увімкнено: файли цієї мітки видно в «Усіх файлах» разом з іншими.",
      !l.hidden, () => change("hide_label", { id }, line).then(again)),
    l.can_flag ? flagRow("Чутливе", "Текст цих файлів прикритий, поки не натиснеш на нього.", l.sensitive, flag("sensitive")) : null,
    l.can_flag ? flagRow("18+", l.hide_adult ? "Файли ховаються, поки в Параметрах увімкнено «Ховати 18+»."
      : "Файли ховатимуться, коли в Параметрах увімкнеш «Ховати 18+».", l.nsfw, flag("nsfw")) : null,
    l.can_rename ? otherNames() : null);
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
      .then((r) => { d.close(); showLabelPage(v, r.label); mergedToast(`«${l.name}» тепер у «${picked.name}».`, [r.label], () => showLabelPage(v, r.label)); }).catch(() => {});
    d = sheet(`Об'єднати «${l.name}» з іншою міткою`, [el("p", { class: "muted small", text: "Вибери мітку, у яку перейдуть усі файли цієї." }), input, list, ask, err], [go], { cancel: "Скасувати" });
    input.focus();
    load();
  };
  const menu = moreMenu([
    l.can_rename ? ["Перейменувати", rename] : null,
    l.can_merge ? ["Об'єднати з іншою міткою…", mergeWith] : null,
    l.folder ? [`Поставити на всі файли папки`, () => run("adopt", { id })] : null,
    l.project && !l.project.sure ? ["Це один проєкт", () => run("project", { id, yes: true })] : null,
    l.project ? ["Це просто папка", () => run("project", { id, yes: false })] : null,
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
    ];
  }, { changed: again, mark: (ids, name) => change("mark", { files: ids, name, sign: 1 }, line),
    trash: (ids) => change("trash", { files: ids, how: "button" }, line).then(() => { clearSelection(body); again(); }).catch(() => {}) });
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
    settings(), line, bar, body);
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
    const card = el("div", { class: "finding k-q", tabindex: "0", onclick: (e) => { if (!e.target.closest("button, input, a, label")) window.openFileView(q.file.id); } },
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
        el("button", { class: "quiet", text: "Зберегти дублікати", onclick: () => change("keep_all", { group: d.group }, line, card).catch(() => {}) }),
        d.exact ? null : el("button", { class: "quiet", text: "Це не дублікати", onclick: () => change("not_dups", { group: d.group }, line, card).catch(() => {}) }),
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
  const bar = selectionBar(body, () => [], { changed: loadUnread, mark: (ids, name) => change("mark", { files: ids, name, sign: 1 }, line),
    trash: (ids) => change("trash", { files: ids, how: "button" }, line).then(() => { clearSelection(body); keepPlace($("unread"), loadUnread); loadSideCounts(); }).catch(() => {}) });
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
      change("undo", { id: x.id }, line).then(() => keepPlace($("journal"), loadJournal)).catch(() => (b.disabled = false));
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
      change("forget_folder", { path: r.path }, line).then(() => keepPlace($("folders"), () => loadFolders(r.path))).catch(() => (btn.disabled = false));
    } });
    forget = el("details", { class: "lcat", open: "" }, el("summary", { text: "Забути цю папку" }),
      el("p", { class: "small", text: `Архів прибере лише те, що ці файли лежали в цій папці (і в її підпапках): папка перестане впливати на дати й пропозиції міток. Самі файли й інші їхні місця лишаються. ${r.summary.only_here} файлів, які лежали лише тут, підуть у кошик, як завжди. Скасувати можна в журналі («Повернути»).` }),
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
  if (f.left != null) {
    // how long it lies here yet, as on every photo in «Нещодавно видалені»
    const left = f.left <= 1 ? "остання доба" : `ще ${f.left} ${plural(f.left, "доба", "доби", "діб")}`;
    short += short ? `\u00a0· ${left}` : left; // the dot stays on its line when the days go to the next
    long.push(f.left <= 1 ? "зникне назавжди за добу" : `зникне назавжди через ${f.left} ${plural(f.left, "добу", "доби", "діб")}`);
  }
  if (f.was && o.kind !== "folder") long.push(`лежав у «${folderName(f.was.replace(/[\\/][^\\/]*$/, ""))}»`);
  if (o.restored) { short += short ? " · ↺" : "↺"; long.push(o.restored === 1 ? "ти вже раз його відновлював" : `ти вже відновлював його ${o.restored} рази`); }
  return [short, long.join(" · ")];
}

// when files leave the bin for good, in words
function emptyingText({ days, gb }) {
  const after = `через ${days} ${plural(days, "добу", "доби", "діб")}`;
  if (days && gb) return `Файли зникають звідси назавжди ${after}, а якщо кошик більший за ${gb} ГБ, то найстаріші ще раніше.`;
  if (days) return `Файли зникають звідси назавжди ${after}.`;
  if (gb) return `Коли кошик більший за ${gb} ГБ, найстаріші файли зникають назавжди.`;
  return "Файли лежать тут, доки ти їх не відновиш.";
}

async function loadTrash() {
  const box = $("trash");
  let r;
  try {
    r = await pageNow("trash", { source: "" });
  } catch (e) {
    return note(box, plain(e), "error");
  }
  const line = el("p", { class: "muted" });
  const body = el("div", { "data-selscope": "" });
  const count = el("p", { class: "muted" });
  const recount = () => {
    const n = body.querySelectorAll(".hit").length;
    fill(count, n ? [emptyingText(r.rule), " ", el("a", { text: "Змінити", onclick: () => { goTo("setup"); $("bin-head").scrollIntoView({ block: "start" }); } })] : null);
    for (const sec of body.querySelectorAll(".trash-group")) {
      const k = sec.querySelectorAll(".hit").length;
      sec.hidden = !k;
      sec.firstChild.textContent = `${sec.dataset.title} (${k})`;
    }
    if (!n) fill(body, el("div", { class: "empty" }, icon("trash-2"), el("p", { class: "empty-title", text: "Кошик порожній" })));
  };
  // restoring takes the files out of the page in place: no reload, so the list does not jump
  const restore = (ids, clear) => change("restore", { files: ids }, line).then((done) => {
    clear();
    for (const c of [...body.querySelectorAll(".hit")]) if (ids.includes(c._hit?.id)) c.remove();
    recount();
    loadSideCounts();
    const n = done.files ?? ids.length;
    toast((n === 1 ? "Файл повернуто на місце" : `${filesText(n)} повернуто на місце`) + (n < ids.length ? `, а ${filesText(ids.length - n)} вже стерто` : ""));
  }).catch((e) => {
    // the bin was emptied while the page was open: what is not there any more leaves it
    toast(plain(e));
    keepPlace(box, loadTrash);
  });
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
    // marked as deleted, and still in their own folders: these are not erased, and have no days to count
    const stays = (r.rule.days || r.rule.gb) && files.some((f) => f.stays);
    body.append(el("section", { class: "trash-group", "data-title": title }, el("h3", { text: `${title} (${files.length})` }),
      stays ? el("p", { class: "muted small", text: files.every((f) => f.stays) ? "Ці файли лежать на своїх місцях у теці сховища, тому самі не зникають."
        : "Деякі з цих файлів лежать на своїх місцях у теці сховища, тому самі не зникають." }) : null, g));
  }
  fill(box, el("h2", { text: "Кошик" }), count, line, bar, body);
  recount();
}

// «Параметри» → «Кошик»: when files leave it for good. Each space has its own bin, so with several of them the
// heading names the one it is about (in «Усі сховища» the one he was in last, as on the page «Кошик»).
async function loadEmptying() {
  try {
    const r = await pageNow("emptying");
    const s = several() ? spaceHere() || spaceByKey(spaces.last) : null;
    $("bin-head").textContent = s ? `Кошик сховища «${s.name}»` : "Кошик";
    fill($("bin-days"), r.all_days.map((n) => el("option", { value: n, text: !n ? "Ніколи"
      : n < 30 ? `${n} ${plural(n, "день", "дні", "днів")}` : `${n} ${plural(n, "доба", "доби", "діб")}` })));
    fill($("bin-gb"), r.all_gb.map((n) => el("option", { value: n, text: n ? `${n} ГБ` : "Без ліміту" })));
    $("bin-days").value = r.days;
    $("bin-gb").value = r.gb;
    $("bin-holds").textContent = `Коли кошик більший, першими зникають найстаріші файли. Зараз у ньому ${bytesText(r.bytes)}.`;
  } catch (e) {
    console.error(e);
  }
}
// a choice that would erase files at once asks first; «Скасувати» leaves the choice as it was
function askEmptying({ files, bytes }) {
  return new Promise((done) => {
    let sure = false;
    const d = sheet(`Стерти ${filesText(files)} з кошика?`,
      el("p", { class: "muted", text: `За новим вибором ${files === 1 ? "він зникне" : "вони зникнуть"} зараз: ${bytesText(bytes)}. Повернути стерте не можна.` }),
      [el("button", { class: "quiet danger", text: "Стерти", onclick: () => { sure = true; d.close(); } })], { cancel: "Скасувати" });
    d.addEventListener("close", () => done(sure));
  });
}
async function chooseEmptying() {
  const want = { days: Number($("bin-days").value), gb: Number($("bin-gb").value) };
  try {
    const r = await act("emptying", want);
    if (r.ask && (await askEmptying(r.ask))) {
      const { erased: x } = await act("emptying", { ...want, sure: true });
      toast((x.files ? `Стерто ${filesText(x.files)}, ${bytesText(x.bytes)}` : "Нічого не стерто")
        + (x.failed ? `. ${filesText(x.failed)} зараз відкрито в іншій програмі, зітру пізніше` : ""));
    }
  } catch (e) {
    toast(plain(e));
  }
  loadEmptying();
}
$("bin-days").addEventListener("change", chooseEmptying);
$("bin-gb").addEventListener("change", chooseEmptying);

// ---------------------------------------------------------------- one card for duplicates and similar files

// Every group of copies or similar files, here and in «Невпевнено», is the same card: a line that says what
// kind of group it is and why Скриня thinks so, then each file in the same format — picture, name, folder,
// date (and where the date came from), size, width × height for pictures and videos, when it was added.
// What differs inside a group is marked, so it is plain how alike the files are.
const DATE_FROM = { exif: "Знято", video: "Знято", document: "Створено", filename: "Дата з назви файлу", mtime: "Змінено", import: "Додано" };
// the whole folder, from the archive's main folder down: «Скриня › Фото › 2020 › Карпати»
function fullFolder(rel) {
  const parts = String(rel || "").split(/[\\/]/).filter(Boolean);
  parts.pop();
  return [archive ? folderName(archive.data) : "Архів", ...parts].join(" › ");
}
// what differs, said in words under the fact (never a bare sign)
const DIFFERS = { name: "інша назва", where: "інша папка", date: "інша дата", size: "інший розмір", pixels: "інша кількість пікселів", long: "інша тривалість", added: "додано іншого дня" };
function dupFacts(h) {
  const date = h.taken_at ? `${DATE_FROM[h.date_from] || "Дата"}: ${humanDate(h.taken_at)}` : h.changed_at ? `Змінено: ${humanDate(h.changed_at)}` : "Дата невідома";
  const pixels = h.width && h.height ? `${h.width} × ${h.height}` : "";
  const long = h.duration ? `${Math.floor(h.duration / 60)}:${String(Math.round(h.duration % 60)).padStart(2, "0")}` : "";
  const where = h.trashed ? `У кошику${h.was ? `, був ${placeText(h.was)}` : ""}` : `Папка: ${fullFolder(h.lies || h.rel)}`;
  return { name: h.name, where, date, size: bytesText(h.size), pixels, long, added: h.added_at ? `Додано в архів: ${humanDate(h.added_at, { short: true })}` : "" };
}
function dupProof(g) {
  if (g.place) return "Вміст збігається байт у байт. Скриня зберігає такий файл один раз, тому зайвого місця він не займає.";
  if (g.exact) return "Ті самі пікселі: картинка однакова до крапки, різняться лише дані файлу (назва, дата, папка).";
  // the same pixels in two files is «Схожі», not «Дублікати»: say what still differs
  if (g.same_picture) {
    const kinds = [...new Set(g.files.map((h) => formatOf(h.name)).filter(Boolean))];
    const sizes = new Set(g.files.map((h) => h.size));
    const out = ["Картинка та сама до крапки, але це різні файли"];
    if (kinds.length > 1) out.push(`інший формат: ${kinds.join(" і ")}`);
    if (sizes.size > 1) out.push("різний розмір файлу");
    if (kinds.includes("GIF")) out.push("GIF може бути анімацією, а порівнюється лише перший кадр");
    return out.join(", ") + ".";
  }
  const out = [];
  const px = g.files.filter((h) => h.width && h.height).map((h) => [h.width * h.height, `${h.width} × ${h.height}`]).sort((a, b) => a[0] - b[0]);
  if (px.length > 1 && px[0][0] !== px[px.length - 1][0]) out.push(`Зменшена копія: ${px[0][1]} проти ${px[px.length - 1][1]}`);
  const times = g.files.filter((h) => h.taken_at && (h.date_from === "exif" || h.date_from === "video")).map((h) => Date.parse(h.taken_at)).filter((t) => !isNaN(t));
  if (times.length > 1) {
    const gap = Math.round((Math.max(...times) - Math.min(...times)) / 1000);
    if (gap === 0) out.push("Знято в ту саму секунду");
    else if (gap < 120) out.push(`${gap} с між кадрами`);
  }
  const kinds = [...new Set(g.files.map((h) => formatOf(h.name)).filter(Boolean))];
  if (kinds.length > 1) out.push(`Інший формат: ${kinds.join(" і ")}`);
  if (kinds.length > 1 && kinds.includes("GIF")) out.push("GIF може бути анімацією, а порівнюється лише перший кадр");
  const how = new Set(g.files.map((h) => h.how).filter(Boolean));
  if (!out.length || out.every((t) => /формат|GIF/.test(t))) out.unshift(how.has("кадр поруч у часі") ? "Кадри, зняті один за одним, майже однакові на вигляд" : "Схоже, це інша версія того самого знімка");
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
      // as everywhere: one click (or Enter) opens the picture
      const open = () => window.openFileView(h.id, g.files);
      const pic = el("div", { class: "thumb", tabindex: "0", "aria-label": h.name,
        onclick: open, onkeydown: (e) => e.key === "Enter" && open() }, thumbOf(h));
      const t = el("div", { class: "dup-file" + (h.trashed ? " gone" : "") },
        pic,
        el("ul", { class: "dup-facts" }, keys.map((k) => facts[i][k] ? el("li", { class: (k === "name" ? "nm " : "") + (marked.has(k) ? "diff" : "") },
          facts[i][k], marked.has(k) ? el("span", { class: "diff-word", text: DIFFERS[k] }) : null) : null)));
      if (fileButton) t.append(fileButton(h, t));
      return t;
    })),
    acts.length ? el("div", { class: "row group-actions" }, acts) : null);
  return box;
}

// One group per set of copies or similar shots, in three tabs. A group moves between them only by what
// the user does: «Зберегти дублікати» → «Погоджені»; «Це не дублікати» → gone (the archive remembers the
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
  const again = () => { keepPlace(v, () => showDups(v, dupsTab)); loadSideCounts(); };
  const fileButton = (canAct) => (h) => !canAct ? null
    : h.trashed ? el("button", { class: "quiet", onclick: () => change("restore", { files: [h.id] }, line).then(again).catch(() => {}) }, icon("undo-2"), "Відновити")
    : el("button", { class: "quiet", text: "У кошик", onclick: () => change("trash", { files: [h.id], dup_group: h._group, how: "dups" }, line).then(again).catch(() => {}) });
  // «Це не дублікати»: the group goes at once; the toast can take it back, and so can «Знову шукати дублі»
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
      el("button", { class: "quiet", text: "Зберегти дублікати", title: "Ці файли потрібні всі. Група перейде в «Погоджені».",
        onclick: () => change("keep_all", { group: g.group }, line, box).then(again).catch(() => {}) }),
      // the same pixels in every file cannot be a mistake of the search
      g.exact ? null : el("button", { class: "quiet", text: "Це не дублікати", title: "Разом їх більше не запропоную.", onclick: () => notDups(g, box) }),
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
    el("h1", { class: "big-title", text: "Дублікати і схожі" }),
    el("p", { class: "big-sub", text: room + bin }),
    el("nav", { class: "sub" }, tabBtn("proposed", "Пропозиції", t.proposed + r.places.length), tabBtn("agreed", "Погоджені", t.agreed), tabBtn("deleted", "Видалені", t.deleted)),
    line,
    section("Дублікати", "Однакові файли: той самий вміст байт у байт.",
      [...places.map(placeCard), ...same.map((g) => card(g, tab === "proposed"))], word),
    section("Схожі", "Не однакові, але дуже схожі: та сама картинка в іншому файлі чи форматі, зменшені копії, інші версії, кадри, зняті один за одним.",
      similar.map((g) => card(g, tab === "proposed")), word));
}

// ---------------------------------------------------------------- which page to fill when its tab opens

// ---------------------------------------------------------------- «Огляд»: statistics, graph votes, the map

let overviewPart = "stats";

function overviewNav(part) {
  const b = (text, key) => el("button", { class: key === part ? "on" : "", text, onclick: () => loadOverview(key) });
  const head = document.createDocumentFragment();
  head.append(el("h2", { text: "Огляд" }),
    el("nav", { class: "sub" }, b("Статистика та імпорти", "stats"), b("Голоси ознак", "votes"), b("Карта зв'язків", "map")));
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
  if (!box.childElementCount) note(box, "Збираю голоси ознак…");
  let r;
  try {
    r = await page("votes", { all });
  } catch (e) {
    return fill(box, overviewNav("votes"), el("p", { class: "error", text: plain(e) }));
  }
  const line = el("span", { class: "muted" });
  const again = el("button", { class: "quiet", text: "Перерахувати", onclick: async () => {
    again.disabled = true;
    try { await change("regroup", {}, line); line.textContent = "Скриня перерахує групи файлів, коли дійде черга."; } catch { again.disabled = false; }
  } });
  if (r.empty) {
    return fill(box, overviewNav("votes"), el("p", { class: "muted", text: r.asked ? "Групи файлів ще рахуються у фоні." : "Груп файлів ще немає." }), el("div", { class: "row" }, again, line));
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
    el("p", { class: "muted", text: "Так Скриня шукає файли, яким, можливо, потрібна спільна мітка. Група: файли з годинником ідуть підряд без паузи, довшої за " + pause + " (цю паузу Скриня вивчила з твого архіву). Частини всередині: що саме на файлах; кожна ознака голосує за пару файлів, а вагу голосу Скриня вивчає з твоїх відповідей. Жоден голос не певний на всі сто." }),
    el("div", { class: "row" }, again, el("span", { class: "muted small", text: `пораховано ${when(r.computed)}` }), line),
    el("p", { text: `Файлів: ${r.files ?? "?"}. Пар для порівняння: ${r.pairs ?? "?"}. Груп: ${r.total}, частин у них: ${r.parts}.` }),
    cmp.pairs_new ? el("p", { class: "muted small", text: `З пар у групах ${cmp.pairs_both} з ${cmp.pairs_new} були разом і минулого разу; з минулих пар нові групи зберегли ${cmp.pairs_both} з ${cmp.pairs_old}.` }) : null,
    el("details", { class: "lcat" }, el("summary", { text: "Чого навчилась Скриня: голос кожної ознаки" }),
      el("table", {}, el("tr", {}, ["Ознака", "Що він бачить у парі", "Голос", ""].map((t) => el("th", { text: t }))), weights)),
    el("h3", { text: `Групи файлів (${r.total})` }),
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
    el("p", {}, `Пар: ${ex.pairs}. У середньому ці пари «разом» на `, el("b", { text: `${Math.round(ex.p_avg * 100)} %` }),
      ` (щоб бути однією групою, треба в середньому ≥ 50 %) → `, el("b", { text: ex.p_avg >= 0.5 ? "разом" : "окремо" }),
      `. Найсильніша пара: ${Math.round(ex.p_max * 100)} %.`),
    el("table", {}, el("tr", {}, ["Ознака", "Що бачить між ними", "Голос у середньому"].map((t) => el("th", { text: t }))),
      el("tr", {}, el("td", {}, el("b", { text: "будь-які два файли" })), el("td", { class: "muted", text: "вихідна точка: два випадкові файли архіву майже ніколи не разом" }), el("td", { class: "num", text: `${ex.start > 0 ? "+" : ""}${ex.start.toFixed(1)}` })),
      rows),
  ];
}

async function showVotesPart(v, index) {
  note(v, "Рахую, чому ці файли разом…");
  let r;
  try {
    r = await page("votes_part", { index });
  } catch (e) {
    return fill(v, backLink("← Голоси ознак"), el("p", { class: "error", text: plain(e) }));
  }
  fill(v, backLink("← Голоси ознак"),
    el("h2", {}, r.span, " ", el("span", { class: "badge", text: `${r.count} файлів` })),
    r.siblings > 1 ? el("p", { class: "muted", text: `Частина групи, де всього ${r.siblings} частин(и).` }) : null,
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
