// Several spaces in one window (docs/decisions.md, "Several spaces in one window: how it is built").
// The row of the spaces' emoji at the bottom of the sidebar (the Arc browser's pattern) and the two-finger
// swipe over the side panel move between them; «Усі сховища» comes first. The tree in «Папки» shows each space
// as a folder, the search field shows the emoji of the space it searches, «Параметри» → «Сховища» adds,
// removes and names them. The calls themselves go to the right space in app.js (routeCall).

// ---------------------------------------------------------------- Скриня's own emoji (ui/emoji, Noto Emoji)

let emojiSet = null; // [[group, [[emoji, file], …]], …]
const emojiFile = new Map();
async function loadEmojiSet() {
  if (emojiSet) return emojiSet;
  try {
    emojiSet = await (await fetch("emoji/index.json")).json();
  } catch (e) {
    console.error(e);
    emojiSet = [];
  }
  for (const [, items] of emojiSet) for (const [e, f] of items) emojiFile.set(e, f);
  return emojiSet;
}
loadEmojiSet();

// One emoji as Скриня draws it on every device: its own picture; an emoji outside the set (kept by an
// older window) as text.
function emojiPic(e, cls = "emo") {
  const f = e && emojiFile.get(e);
  if (f) return el("img", { class: cls, src: `emoji/${f}.svg`, alt: e, draggable: "false" });
  if (e) return el("span", { class: `${cls} emo-text`, text: e });
  return el("span", { class: `${cls} emo-none` }, icon("archive"));
}

// The picker: the set in its groups; a click picks, Esc or «Скасувати» picks nothing.
async function pickEmoji(title, now) {
  const groups = await loadEmojiSet();
  return new Promise((done) => {
    const d = el("dialog", { class: "emoji-pick", "aria-label": title });
    const close = (v) => { d.close(); d.remove(); done(v); };
    fill(d,
      el("h3", { text: title }),
      el("div", { class: "emoji-groups" }, groups.map(([name, items]) => [
        el("p", { class: "emoji-group", text: name }),
        el("div", { class: "emoji-grid" }, items.map(([e]) => el("button", {
          class: "emoji-btn" + (e === now ? " on" : ""), title: e, "aria-label": e, onclick: () => close(e) }, emojiPic(e)))),
      ])),
      el("div", { class: "row end" }, el("button", { class: "quiet", text: "Скасувати", onclick: () => close(null) })));
    d.addEventListener("cancel", (ev) => { ev.preventDefault(); close(null); });
    document.body.append(d);
    d.showModal();
    d.querySelector(".emoji-btn.on, .emoji-btn")?.focus();
  });
}

// ---------------------------------------------------------------- the list of spaces

const openSpaces = () => spaces.list.filter((x) => x.open);
const several = () => openSpaces().length >= 2;
const spaceHere = () => (inAll() ? null : spaceByKey(spaces.now));
// the order the buttons and the swipe go through
function spaceOrder() {
  if (!several()) return [];
  return [...(spaces.all_view ? ["*"] : []), ...openSpaces().map((x) => x.key)];
}

function setSpaces(r) {
  if (!r || !Array.isArray(r.list)) return;
  spaces = r;
  $("place-bar").hidden = true;
  drawSpaceBar();
  drawSearchMark();
  drawSpaceNote(document.body.dataset.rail);
  if ($("space-rows")) drawSpaceRows();
}

// The emoji of a space for a line of text (its name when it has none yet).
function spaceTag(s) {
  return s ? el("span", { class: "space-tag" }, emojiPic(s.emoji)) : null;
}

// ---------------------------------------------------------------- moving between spaces

let spaceMoving = null;
async function goSpace(key, { then } = {}) {
  if (key === spaces.now) { then?.(); return; }
  if (spaceMoving) return;
  spaceMoving = (async () => {
    try {
      setSpaces(await invoke("space_go", { key }));
      await spaceEntered();
      then?.();
    } catch (e) {
      toast(plain(e));
    } finally {
      spaceMoving = null;
    }
  })();
  return spaceMoving;
}

// Another space (or «Усі сховища»): the pages show its files, read anew; the tab he is on stays.
async function spaceEntered() {
  let o = archive;
  try { o = await invoke("overview"); } catch (e) { console.error(e); }
  const here = spaceHere() || spaceByKey(spaces.last);
  archiveOpened({ ...o, work_ok: here ? here.work_ok : true }, { keepTab: true });
}

function stepSpace(way) {
  const order = spaceOrder();
  const at = order.indexOf(spaces.now);
  const next = order[at + way];
  if (at < 0 || next == null) return false;
  goSpace(next);
  return true;
}

function drawSpaceBar() {
  const bar = $("space-bar");
  if (!bar) return;
  const order = spaceOrder();
  bar.hidden = !order.length;
  if (!order.length) return fill(bar);
  const button = (key) => {
    const s = key === "*" ? null : spaceByKey(key);
    const name = s ? s.name : "Усі сховища";
    const b = el("button", { class: "space-btn" + (spaces.now === key ? " on" : ""), "data-space": key,
      "aria-label": name, "data-tip": name, onclick: () => goSpace(key) },
      el("span", { class: "ico" }, s ? emojiPic(s.emoji) : icon("layers")), el("span", { class: "lbl", text: name }));
    if (spaces.now === key) b.setAttribute("aria-current", "true");
    return b;
  };
  const gone = spaces.list.filter((x) => !x.open).map((s) =>
    el("button", { class: "space-btn gone", disabled: "", "aria-label": `${s.name}: зараз недоступне`, "data-tip": `${s.name} · зараз недоступне` },
      el("span", { class: "ico" }, emojiPic(s.emoji)), el("span", { class: "lbl", text: s.name })));
  fill(bar, order.map(button), gone);
  // the name beside a button, as the sidebar's own buttons show it
  for (const b of bar.querySelectorAll(".space-btn")) {
    b.addEventListener("pointerenter", () => {
      const tip = $("rail-tip"), r = b.getBoundingClientRect();
      tip.textContent = b.dataset.tip;
      tip.style.top = `${r.top + r.height / 2}px`;
      tip.style.left = `${r.right + 8}px`;
      tip.hidden = false;
    });
    for (const k of ["pointerleave", "pointerdown"]) b.addEventListener(k, () => { $("rail-tip").hidden = true; tip0(); });
  }
}
// the tip goes back to where the sidebar's own buttons put it
function tip0() { $("rail-tip").style.left = ""; }

// Two fingers left or right over the side panel move to the next or previous space, on a trackpad (a
// sideways wheel) and on a touch screen; they stop at the ends.
{
  let sum = 0, at = 0, quietUntil = 0;
  const onWheel = (e) => {
    if (!several() || Math.abs(e.deltaX) <= Math.abs(e.deltaY) * 1.5) return;
    const now = Date.now();
    e.preventDefault();
    if (now < quietUntil) return;
    if (now - at > 300) sum = 0;
    at = now;
    sum += e.deltaX;
    if (Math.abs(sum) < 80) return;
    const way = sum > 0 ? 1 : -1;
    sum = 0;
    quietUntil = now + 600;
    stepSpace(way);
  };
  let touch = null;
  const mid = (t) => (t[0].clientX + t[1].clientX) / 2;
  const midY = (t) => (t[0].clientY + t[1].clientY) / 2;
  const onStart = (e) => { touch = e.touches.length === 2 ? { x: mid(e.touches), y: midY(e.touches), done: false } : null; };
  const onMove = (e) => {
    if (!touch || touch.done || e.touches.length !== 2 || !several()) return;
    const dx = mid(e.touches) - touch.x, dy = midY(e.touches) - touch.y;
    if (Math.abs(dx) > 60 && Math.abs(dx) > Math.abs(dy) * 1.5) {
      touch.done = true;
      e.preventDefault();
      stepSpace(dx < 0 ? 1 : -1);
    }
  };
  for (const id of ["tree", "panel2"]) {
    const box = $(id);
    if (!box) continue;
    box.addEventListener("wheel", onWheel, { passive: false });
    box.addEventListener("touchstart", onStart, { passive: true });
    box.addEventListener("touchmove", onMove, { passive: false });
    box.addEventListener("touchend", () => (touch = null));
  }
}

// ---------------------------------------------------------------- where the search field searches

// With several spaces: in a space its emoji with a small magnifier at the lower right; in «Усі сховища» the
// plain magnifier. With one space, the plain magnifier as before.
function drawSearchMark() {
  const ff = $("ff");
  if (!ff) return;
  const old = ff.querySelector(".ff-icon");
  const s = several() ? spaceHere() : null;
  const mark = s
    ? el("span", { class: "ff-icon ff-space", title: `Шукати в «${s.name}»` }, emojiPic(s.emoji), el("i", { class: "ic i-search ff-mini", "aria-hidden": "true" }))
    : el("i", { class: "ic i-search ff-icon", title: several() ? "Шукати в усіх сховищах" : "" });
  old?.replaceWith(mark);
}

// ---------------------------------------------------------------- the tree in «Папки»

// With several spaces: «Усі сховища» on top (when on), then each space as a folder that opens to its
// folders. A click on a space or one of its folders moves into it and opens it; the space he is in is marked.
// With one space, its folders straight away (null: the caller draws them).
function spaceRoots(box) {
  if (!several()) return null;
  const rows = [];
  if (spaces.all_view) {
    const all = el("div", { class: "tree-item space-root" + (inAll() ? " here" : ""), tabindex: "0", "data-space": "*" },
      el("span", { class: "arrow blank" }), icon("layers"), el("span", { class: "nm", text: "Усі сховища" }));
    const go = () => goSpace("*", { then: () => goTo("search") });
    all.addEventListener("click", go);
    all.addEventListener("keydown", (e) => e.key === "Enter" && go());
    rows.push(all);
  }
  for (const s of spaces.list) {
    const key = `${s.key}\n`;
    const kids = el("div", { class: "tree-kids" });
    const open = treeOpen.has(key);
    kids.hidden = !open;
    const row = el("div", { class: "tree-item folder space-root" + (open ? " open" : "") + (spaces.now === s.key ? " here" : "") + (s.open ? "" : " gone"),
      tabindex: "0", "data-space": s.key, title: s.open ? "" : "Зараз недоступне" },
      el("span", { class: "arrow", text: "▸" }), emojiPic(s.emoji, "emo tree-emo"), el("span", { class: "nm", text: s.name }));
    if (s.open) {
      row.addEventListener("click", (e) => {
        const onArrow = e.target.closest(".arrow");
        const want = onArrow ? !treeOpen.has(key) : true;
        if (want) treeOpen.add(key); else treeOpen.delete(key);
        row.classList.toggle("open", want);
        kids.hidden = !want;
        if (want) treeList("", kids, s.key);
        if (!onArrow) goSpace(s.key, { then: () => openFolder("") });
      });
      if (open) treeList("", kids, s.key);
    }
    rows.push(row, kids);
  }
  fill(box, ...rows);
  return true;
}

// ---------------------------------------------------------------- tiles in «Усі сховища»

// The emoji of the space a file lies in (of each, when it lies in more than one).
function spaceMark(h) {
  if (!inAll() || !h.spaces || !h.spaces.length) return null;
  return el("span", { class: "space-mark" }, h.spaces.map((n) => emojiPic(spaceByNum(n)?.emoji, "emo")));
}

// Adding files in «Усі сховища» asks into which space; in a space they go into it.
async function spaceForNew() {
  if (!inAll()) return spaces.now || null;
  const list = openSpaces();
  if (list.length === 1) return list[0].key;
  return new Promise((done) => {
    const d = el("dialog", { class: "emoji-pick space-choose", "aria-label": "Куди додати файли?" });
    const close = (v) => { d.close(); d.remove(); done(v); };
    fill(d, el("h3", { text: "Куди додати файли?" }),
      el("div", { class: "space-list" }, list.map((s) => el("button", { class: "space-choice", onclick: () => close(s.key) }, emojiPic(s.emoji), el("span", { text: s.name })))),
      el("div", { class: "row end" }, el("button", { class: "quiet", text: "Скасувати", onclick: () => close(null) })));
    d.addEventListener("cancel", (ev) => { ev.preventDefault(); close(null); });
    document.body.append(d);
    d.showModal();
    d.querySelector(".space-choice")?.focus();
  });
}

// ---------------------------------------------------------------- «Параметри» → «Сховища»

function drawSpaceRows() {
  const box = $("space-rows");
  if (!box) return;
  const many = several();
  const rows = spaces.list.map((s) => {
    const sub = !s.open ? "Зараз недоступне" : spaces.now === s.key ? "Ти тут" : "";
    const place = dataText(s.place);
    const hide = el("input", { type: "checkbox", "aria-label": `Шукати в «${s.name}» в «Усіх сховищах»` });
    hide.checked = !s.hidden;
    hide.addEventListener("change", async () => {
      try { setSpaces(await invoke("space_hide", { key: s.key, hidden: !hide.checked })); } catch (e) { toast(plain(e)); }
    });
    return el("div", { class: "set-row space-row" + (s.open ? "" : " gone") },
      el("button", { class: "emoji-change", title: "Змінити емодзі", "aria-label": `Змінити емодзі «${s.name}»`, onclick: () => changeEmoji(s) }, emojiPic(s.emoji)),
      el("div", { class: "set-name" }, s.name, sub ? el("small", { text: sub }) : null,
        el("small", { class: "place-line", "data-place": s.key, text: place })),
      el("div", { class: "set-ctl" },
        many && s.open && spaces.all_view ? el("label", { class: "inline-switch", title: "Шукати в «Усіх сховищах»" },
          el("span", { class: "muted small", text: "В «Усіх сховищах»" }), el("label", { class: "switch" }, hide, el("span"))) : null,
        spaces.list.length > 1 ? el("button", { class: "quiet", text: "Прибрати з вікна", onclick: () => removeSpace(s) }) : null));
  });
  const allSwitch = el("input", { type: "checkbox", id: "all-view" });
  allSwitch.checked = !!spaces.all_view;
  allSwitch.addEventListener("change", async () => {
    try {
      setSpaces(await invoke("all_view_set", { on: allSwitch.checked }));
      if (!allSwitch.checked) await spaceEntered();
      else { treeOpen.clear(); loadTree(); }
    } catch (e) { toast(plain(e)); }
  });
  fill(box, rows,
    many ? el("div", { class: "set-row" },
      el("div", { class: "set-name" }, "Усі сховища", el("small", { text: "Ще одне місце в бічній панелі, де пошук іде по всіх сховищах." })),
      el("div", { class: "set-ctl" }, el("label", { class: "switch" }, allSwitch, el("span")))) : null);
  $("new-place-name").textContent = many ? `У сховищі «${(spaceHere() || spaceByKey(spaces.last) || {}).name || ""}»` : "";
}

// What a space's row says about its data on this device: what moves out of its folder now, and what stayed
// there (docs/decisions.md, 2026-12-24, "The database, previews and models live on the device").
function dataText(p) {
  if (!p) return "";
  const part = p.total ? Math.floor((100 * p.done) / p.total) : 0;
  if (p.step === "models") return `Переношу моделі на цей пристрій: ${part}%`;
  if (p.step === "cache") return `Переношу прев'ю на цей пристрій: ${nf(p.done)} з ${nf(p.total)}`;
  const say = [];
  if (p.room_mb) say.push(`На цьому пристрої замало місця, тож частина даних лишилась у теці сховища. Треба звільнити ще ~${mbText(p.room_mb)}.`);
  if (p.copy_failed) say.push("Не вдалося записати копію міток у теку сховища. Перевір, чи є місце на її диску.");
  return say.join(" ");
}

listen("place", async ({ payload: p }) => {
  if (p.step === "db") {
    // the database moves before the space opens; a small one is there before a line could be read
    if (p.total < 30e6) return;
    const bar = $("place-bar");
    const meter = el("progress", { class: "move-meter" });
    meter.max = p.total;
    meter.value = p.done;
    fill(bar, el("span", { class: "move-text", text: `Переношу базу сховища «${folderName(p.key)}» на цей пристрій: ${Math.floor((100 * p.done) / p.total)}%` }), meter);
    bar.hidden = false;
    return;
  }
  const s = spaceByKey(p.key);
  if (s) s.place = p;
  const line = [...document.querySelectorAll(".place-line")].find((x) => x.dataset.place === p.key);
  if (line) line.textContent = dataText(p);
  // all settled: the models may be read from another place now
  if (!p.step && $("setup").classList.contains("on")) loadFeatures();
});

async function changeEmoji(s) {
  const e = await pickEmoji(`Емодзі для «${s.name}»`, s.emoji);
  if (!e) return;
  try { setSpaces(await invoke("space_emoji", { key: s.key, emoji: e })); loadTree(); } catch (err) { toast(plain(err)); }
}

async function removeSpace(s) {
  try {
    setSpaces(await invoke("space_remove", { key: s.key }));
    toast(`«${s.name}» прибрано з вікна. Тека й файли лишились на місці.`);
    await spaceEntered();
  } catch (e) {
    toast(plain(e));
  }
}

// Every space has its emoji once there are two: a space without one is asked for it.
async function askMissingEmoji() {
  if (!several()) return;
  for (const s of openSpaces()) {
    if (s.emoji) continue;
    const e = await pickEmoji(`Вибери емодзі для «${s.name}»`, null);
    if (!e) continue;
    try { setSpaces(await invoke("space_emoji", { key: s.key, emoji: e })); } catch (err) { toast(plain(err)); }
  }
  loadTree();
}

// ---------------------------------------------------------------- the pages of one space in «Усі сховища»

// Only «Усі файли» (with search) and «Папки» cover every space. Every other page («Знахідки», «Люди»,
// «Нотатки», «Розповіді», «Кошик», «Мітки»…) shows the space he was in last (his pick, 2026-12-24), and says
// which one at its top.
const ALL_PAGES = new Set(["search", "folders-root", "setup"]);
function drawSpaceNote(tab) {
  const note = $("space-note");
  if (!note) return;
  const s = inAll() && several() && tab && !ALL_PAGES.has(tab) ? spaceByKey(spaces.last) : null;
  note.hidden = !s;
  if (!s) return fill(note);
  fill(note, emojiPic(s.emoji), el("span", { text: `Сховище «${s.name}», де ти був останнім` }));
}
