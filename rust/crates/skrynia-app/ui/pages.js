// The review pages of the old app, now in the window: «Знахідки», «Мітки», «Невпевнено», «Не розібрано»,
// «Журнал», «Папки», «Кошик», and the views opened from them (one finding, one label, one file).
// Every change is the user's: the window shows it at once and the core writes it behind.

const page = (name, args = {}) => invoke("page", { name, args });
const act = (name, args = {}) => invoke("act", { name, args });

function when(t) {
  return t ? t.slice(0, 16).replace("T", " ") : "";
}

function thumbOf(h) {
  const src = h.thumb || h.path;
  return src ? el("img", { src: convertFileSrc(src), loading: "lazy", alt: "" }) : el("span", { text: h.ext || KINDS[h.kind] || "файл" });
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
  return el("p", {}, el("a", { class: "back", text, onclick: goBack }));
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
      r.page > 1 ? el("button", { class: "quiet", text: "← Попередні", onclick: () => { findingsPage--; loadFindings(); } }) : null,
      el("span", { class: "muted", text: `Сторінка ${r.page} з ${r.pages} · груп ${r.total}` }),
      r.page < r.pages ? el("button", { class: "quiet", text: "Наступні →", onclick: () => { findingsPage++; loadFindings(); } }) : null);
  } catch (e) {
    note(list, String(e), "error");
  }
}

function findingCard(g) {
  return el("a", { class: `finding ${g.kind}`, onclick: () => openView((v) => showFinding(v, g.key), { tab: "findings" }) },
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

// One file in the view (the full file page comes with the file group; for now the search's detail).
function fileView(v, id) {
  const holder = el("article", { class: "detail", id: "view-file" });
  v.replaceChildren(backLink("← Назад"), holder);
  openFile(id, null, "view-file");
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
    el("button", { text: yes[0], onclick: () => change("mark", { files, label, sign: yes[1], review: true }, line, gone).catch(() => {}) }), " ",
    el("button", { class: "quiet", text: no[0], onclick: () => change("mark", { files, label, sign: no[1], review: true }, line, gone).catch(() => {}) })];

  const questions = u.questions.filter((q) => q.file).map((q) => {
    const add = q.sign > 0;
    const card = el("div", { class: "group" }, el("strong", { text: add ? `Додати «${q.name}»?` : `Прибрати «${q.name}»?` }));
    card.append(tile(q.file),
      el("p", { class: "muted small" }, "Опорні файли з подібними зв'язками: ",
        q.sources.map((x) => `${x.yes ? "✓" : "✗"} ${x.name || "файл недоступний"}`).join(" · ")),
      el("div", { class: "row" }, ...yesNo([q.file.id], q.label, ["Так", add ? 1 : -1], ["Ні", add ? -1 : 1], card)));
    return card;
  });
  const dups = u.dups.map((d) => {
    const card = el("div", { class: "group" });
    card.append(el("div", { class: "hits" }, d.files.map((h) => {
      const t = tile(h, el("button", { class: "quiet", text: "У кошик лише цей кадр", onclick: () => change("trash", { files: [h.id] }, line, t).catch(() => {}) }));
      return t;
    })),
    el("button", { text: "Лишити всі", onclick: () => change("keep_all", { group: d.group }, line, card).catch(() => {}) }));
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
        t.append(el("div", { class: "row" }, ...yesNo([h.id], g.id, ["✓ належить", 1], ["✗ ні", -1], t).map((b) => (b instanceof Node ? (b.addEventListener("click", (e) => e.stopPropagation()), b) : b))));
        return t;
      })),
      el("div", { class: "row" }, ...yesNo(g.files.map((h) => h.id), g.id, ["✓ усі належать", 1], ["✗ жоден не належить", -1], card)));
    return card;
  });
  fill(box, 
    el("h2", { text: `Невпевнено (${u.total})` }),
    el("p", { class: "muted", text: "Тут можна перевірити запропоновані мітки й порівняти схожі кадри. Нічого не вимагає: переглянь, коли буде час." }),
    line,
    questions.length ? [el("h3", { text: "Уточнити мітки" }), questions] : null,
    dups.length ? [el("h3", { text: `Можливі дублікати (${dups.length})` }),
      el("p", { class: "muted small", text: "Можливо, якийсь кадр зайвий? Відкрий фото, щоб порівняти деталі. Можна лишити всі або перемістити окремий кадр у кошик." }), dups] : null,
    labels,
    u.other.length ? el("div", { class: "group" }, el("strong", { text: "Дати не збігаються" }),
      el("p", { class: "muted small", text: "У файлі кілька різних дат (наприклад, у метаданих і в назві). Архів узяв найнадійнішу. Якщо правильна інша, відкрий файл і зміни дату." }),
      el("div", { class: "hits" }, u.other.map((h) => tile(h, el("div", { class: "why small", text: h.why || "" }))))) : null,
    !questions.length && !dups.length && !labels.length && !u.other.length ? el("p", { class: "muted", text: "Сумнівів немає." }) : null);
}

// ---------------------------------------------------------------- which page to fill when its tab opens

const loaders = { findings: loadFindings, labels: loadLabels, unsure: loadUnsure };

window.onPage = (tab) => {
  if (loaders[tab]) loaders[tab]();
};
