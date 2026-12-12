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
    pager.replaceChildren(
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
  } else if (g.label && window.openLabel) {
    actions = el("div", { class: "row actions" }, el("button", { class: "quiet", text: "Сторінка мітки", onclick: () => window.openLabel(g.label, { open: (x) => showFinding(x, key) }) }));
  }
  v.replaceChildren(
    backLink("← До знахідок"),
    el("h2", { text: g.name }),
    el("p", { class: "muted", text: `${g.reason} · Файлів: ${g.count}${g.count > g.files.length && !g.visits.length ? ` (показано ${g.files.length})` : ""}` }),
    actions, status,
    gal,
    g.visits.map((vis) => [el("h3", { text: vis.title }), el("p", { class: "muted", text: `Файлів: ${vis.files.length}` }), gallery(vis.files, false)]));
}

// ---------------------------------------------------------------- which page to fill when its tab opens

const loaders = { findings: loadFindings };

window.onPage = (tab) => {
  if (loaders[tab]) loaders[tab]();
};
