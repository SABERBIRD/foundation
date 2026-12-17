// What Скриня can do beyond reading files: «Текст на фото», «Обличчя», «Мовлення», «Голоси», «Відео й звук».
// Each is one row in «Налаштування» with one button; a page that needs one asks in a small dialog first.
// Pressing «Встановити» is the user's go for the download; nothing is fetched otherwise.

let features = [];
const installing = new Map(); // key → {done, total}
const featureWaiters = new Map(); // key → [resolve] for the dialogs waiting on an install

function mbText(mb) {
  return mb >= 1000 ? `${(mb / 1000).toLocaleString("uk-UA", { maximumFractionDigits: 1 })}\u00a0ГБ` : `${Math.max(1, Math.round(mb))}\u00a0МБ`;
}

// `withDescribe` false: only the list (a page asking for one feature does not wait for the photo models).
async function loadFeatures(withDescribe = true) {
  try {
    features = await invoke("features");
  } catch (e) {
    console.warn("features:", e);
    features = [];
  }
  if (withDescribe) {
    const [o, dv] = await Promise.all([invoke("describe_options").catch(() => null), invoke("device_status").catch(() => null)]);
    describeOpts = o;
    if (dv) deviceInfo = dv;
  }
  drawFeatures();
  return features;
}

// Which model each part uses is chosen here, in one place (docs/decisions.md, 2026-12-13 14:20). The device
// check only proposes: its proposal stands first in each list, marked «рекомендовано», and nothing changes
// until «Прийняти» is pressed in the sheet. The sheet is drawn once from what is known when it opens and is
// never rebuilt under the user, whatever the background work reports meanwhile.
let describeOpts = null;
let deviceInfo = null; // the device check as last read (picks per job), for the rows and the sheets

// a part of Скриня → the jobs of the device check whose choice it shows (the first is the model)
const FEATURE_JOBS = { text: ["ocr"], faces: ["faces"], speech: ["speech", "dictation"], voices: ["voices"], video: ["frames"] };
const JOB_HEAD = { dictation: "Як часто оновлювати текст під час диктування", frames: "Кадри з відео" };

function hoursText(h) {
  if (!h) return "";
  if (h < 1) return `~${Math.max(1, Math.round(h * 60))}\u00a0хв на 1000 фото`;
  return `~${h.toLocaleString("uk-UA", { maximumFractionDigits: h < 10 ? 1 : 0 })}\u00a0год на 1000 фото`;
}

function describeLabel(m) {
  return [m.fit_uk, m.fit !== "nofit" ? hoursText(m.hours_1000) : ""].filter(Boolean).join(", ");
}

function pickOf(job) {
  return (deviceInfo?.picks || []).find((p) => p.job === job && p.ready);
}

// the row's own line under its name: what is chosen now, and whether the check proposes something else
function modelLine(f) {
  if (f.key === "describe") {
    const cur = describeOpts?.models.find((m) => m.current);
    if (!cur) return "";
    return `Модель: ${cur.name}${cur.installed ? "" : `, завантажиться ~${mbText(cur.mb)}`}. ${cur.fit_uk}.`;
  }
  const p = pickOf((FEATURE_JOBS[f.key] || [])[0]);
  if (!p) return "";
  const now = p.confirmed?.what || p.suggested?.what;
  return [now ? `Зараз: ${now}.` : "", p.differs && p.confirmed && p.suggested ? "Перевірка пристрою пропонує інше." : ""].filter(Boolean).join(" ");
}

function hasChoice(f) {
  if (f.state === "unavailable") return false;
  if (f.key === "describe") return !!describeOpts?.models?.length;
  return (FEATURE_JOBS[f.key] || []).some((j) => pickOf(j)?.options?.length);
}

// One group of choices: radio rows, the recommended one first. Answers the picked id through `on`.
function choiceGroup(name, items, on) {
  const box = el("div", { class: "choices", role: "radiogroup" });
  for (const it of items) {
    const input = el("input", { type: "radio", name, value: it.id });
    if (it.checked) input.checked = true;
    if (it.disabled) input.disabled = true;
    input.addEventListener("change", () => on(it.id));
    box.append(el("label", { class: "choice" + (it.disabled ? " off" : "") }, input,
      el("span", { class: "choice-text" }, el("span", { text: it.what.charAt(0).toUpperCase() + it.what.slice(1) }),
        it.recommended ? el("span", { class: "tag", text: "рекомендовано" }) : null,
        it.current ? el("span", { class: "tag quiet", text: "зараз" }) : null,
        it.note ? el("small", { text: it.note }) : null)));
  }
  return box;
}

function openModelSheet(key) {
  const f = featureOf(key);
  if (!f) return;
  const err = el("p", { class: "error small" });
  const accept = el("button", { text: "Прийняти", disabled: true });
  const want = new Map(); // job (or "describe") → picked id
  const groups = [];
  let d;
  const changed = () => { accept.disabled = ![...want.values()].some((v) => v.changed); };

  if (key === "describe") {
    const models = [...describeOpts.models].sort((a, b) => (b.recommended ? 1 : 0) - (a.recommended ? 1 : 0));
    const cur = models.find((m) => m.current);
    const own = el("div", { class: "own", hidden: true },
      el("input", { placeholder: "Назва з Hugging Face, як-от Qwen/Qwen3-VL-8B-Instruct-GGUF", spellcheck: "false" }),
      el("small", { class: "muted", text: "Скриня перевірить, чи модель бачить картинки і чи влізе в цей комп'ютер." }));
    const ownInput = own.querySelector("input");
    ownInput.addEventListener("input", () => { want.set("describe", { id: "__add", changed: !!ownInput.value.trim() }); changed(); });
    ownInput.addEventListener("keydown", (e) => { if (e.key === "Enter" && !accept.disabled) accept.click(); });
    groups.push(choiceGroup("describe", [
      ...models.map((m) => ({ id: m.id, what: m.name, note: [describeLabel(m), m.installed ? "" : `завантажиться ~${mbText(m.mb)}`].filter(Boolean).join(", "),
        recommended: m.recommended, current: m.current, checked: m.current, disabled: m.fit === "nofit" })),
      { id: "__add", what: "Своя модель з Hugging Face…" },
    ], (id) => {
      own.hidden = id !== "__add";
      if (id === "__add") { ownInput.focus(); want.set("describe", { id, changed: !!ownInput.value.trim() }); }
      else want.set("describe", { id, changed: id !== cur?.id });
      changed();
    }), own);
    accept.onclick = async () => {
      const w = want.get("describe");
      accept.disabled = true;
      err.textContent = "";
      try {
        describeOpts = w.id === "__add"
          ? await invoke("describe_add", { name: ownInput.value.trim() })
          : await invoke("describe_choose", { id: w.id });
        if (describeOpts.features) features = describeOpts.features;
        d.close();
        drawFeatures();
      } catch (e) {
        err.textContent = plain(e);
        accept.disabled = false;
      }
    };
  } else {
    for (const job of FEATURE_JOBS[key] || []) {
      const p = pickOf(job);
      if (!p?.options?.length) continue;
      const cur = p.confirmed?.id ?? null;
      const sug = p.suggested?.id ?? null;
      const opts = [...p.options].sort((a, b) => (b.id === sug ? 1 : 0) - (a.id === sug ? 1 : 0));
      if (groups.length) groups.push(el("h4", { class: "choice-head", text: JOB_HEAD[job] || p.job_uk }));
      groups.push(choiceGroup(`job-${job}`, opts.map((o) => ({
        id: o.id, what: o.what, recommended: o.id === sug, current: o.id === cur, checked: o.id === (cur ?? sug),
        note: o.id === sug ? p.suggested?.why : "",
      })), (id) => { want.set(job, { id, changed: id !== (cur ?? sug) || (!cur && id === sug), sug: id === sug }); changed(); }));
      // nothing accepted on this device yet: the proposal is ready for one press of «Прийняти»
      if (!cur && sug) want.set(job, { id: sug, changed: true, sug: true });
    }
    accept.onclick = async () => {
      accept.disabled = true;
      err.textContent = "";
      try {
        for (const [job, w] of want) {
          if (!w.changed) continue;
          deviceInfo = w.sug ? await invoke("device_accept", { jobs: [job] }) : await invoke("device_choose", { job, id: w.id });
        }
        if (typeof showDevice === "function" && deviceInfo) showDevice(deviceInfo);
        d.close();
        drawFeatures();
      } catch (e) {
        err.textContent = plain(e);
        accept.disabled = false;
      }
    };
  }
  d = sheet(`${f.name}: яку модель використовувати`, [
    el("p", { class: "muted small", text: "Перевірка пристрою пропонує варіант, позначений «рекомендовано». Зміниться лише після «Прийняти»." }),
    ...groups, err], [accept], { cancel: "Скасувати" });
  changed();
  d.classList.add("models");
}

function featureOf(key) {
  return features.find((f) => f.key === key);
}

function progressBar(p) {
  const bar = el("div", { class: "bar-track" }, el("div", { class: "bar-fill" }));
  bar.firstChild.style.width = p && p.total ? `${Math.min(100, (100 * p.done) / p.total).toFixed(1)}%` : "0%";
  if (!p || !p.total) bar.classList.add("unknown");
  return bar;
}

function featureControl(f) {
  const p = installing.get(f.key);
  if (p) {
    return el("div", { class: "set-ctl" }, progressBar(p),
      el("button", { class: "quiet", text: "Зупинити", onclick: () => invoke("feature_stop", { key: f.key }).catch(() => {}) }));
  }
  if (f.state === "installed") return el("div", { class: "set-ctl" }, el("span", { class: "ok-mark" }, icon("check"), "Встановлено"));
  if (f.state === "unavailable") return el("div", { class: "set-ctl" }, el("span", { class: "muted", text: "Недоступно на цьому комп'ютері" }));
  return el("div", { class: "set-ctl" },
    el("span", { class: "muted small", text: `~${mbText(f.mb)}` }),
    el("button", { class: "quiet", text: "Встановити", onclick: () => installFeature(f.key) }));
}

function drawFeatures() {
  const box = $("features");
  if (!box) return;
  if (!features.length) return fill(box, el("div", { class: "set-row" }, el("div", { class: "set-name muted", text: "Відкрий архів, щоб побачити, що Скриня може розпізнавати." })));
  fill(box, features.map((f) => {
    const line = f.error || [f.gives, modelLine(f)].filter(Boolean).join(". ");
    const ctl = featureControl(f);
    if (hasChoice(f) && !installing.has(f.key)) ctl.prepend(el("button", { class: "quiet", text: "Модель…", title: "Вибрати модель", onclick: () => openModelSheet(f.key) }));
    return el("div", { class: "set-row", id: `feature-${f.key}` },
      el("div", { class: "set-name" }, f.name, el("small", { class: f.error ? "error" : "", text: line })), ctl);
  }));
  const any = features.some((f) => f.state === "installed");
  $("device-line").textContent = any ? "Налаштовано під цей комп'ютер." : "";
}

async function installFeature(key) {
  if (installing.has(key)) return;
  installing.set(key, { done: 0, total: 0 });
  const f = featureOf(key);
  if (f) delete f.error;
  drawFeatures();
  drawNeedProgress(key);
  let ok = false;
  try {
    features = await invoke("feature_install", { key });
    ok = (featureOf(key) || {}).state === "installed";
  } catch (e) {
    const g = featureOf(key);
    if (g && String(e) !== "stopped") g.error = "Не вдалося встановити. Перевір з'єднання з інтернетом і спробуй ще раз.";
  }
  installing.delete(key);
  drawFeatures();
  for (const done of featureWaiters.get(key) || []) done(ok);
  featureWaiters.delete(key);
  if (ok && typeof loadPeople === "function" && $("people").classList.contains("on")) loadPeople();
  return ok;
}

listen("install", ({ payload: p }) => {
  if (!installing.has(p.key)) return;
  installing.set(p.key, { done: p.done, total: p.total });
  const row = $(`feature-${p.key}`);
  const fillBar = (root) => {
    const bar = root && root.querySelector(".bar-fill");
    if (!bar) return;
    bar.style.width = p.total ? `${Math.min(100, (100 * p.done) / p.total).toFixed(1)}%` : "0%";
    bar.parentElement.classList.toggle("unknown", !p.total);
  };
  fillBar(row);
  if ($("need").open && $("need").dataset.key === p.key) fillBar($("need"));
  fillBar(document.querySelector(`[data-install="${p.key}"]`)?.parentElement);
});

// Ask before a page uses a feature that is not here yet. Resolves true when the feature is ready
// (already, or installed in the dialog), false when the user cancels or it cannot be installed here.
const NEED_TEXT = {
  speech: "Для диктування потрібне розпізнавання мовлення",
  describe: "Щоб описувати фото, потрібна модель опису",
  faces: "Щоб знаходити людей, потрібне розпізнавання облич",
  text: "Щоб читати текст на фото, потрібне розпізнавання тексту",
  voices: "Щоб розрізняти, хто говорить, потрібне розпізнавання голосів",
  video: "Для відео й звуку потрібен модуль відео",
};

async function needFeature(key, title) {
  const dlg = $("need");
  const heading0 = title || NEED_TEXT[key] || "Потрібна ще одна частина Скрині";
  // read afresh: what is still missing (and so its size) can change after another install. The press is
  // answered at once: if the check takes a moment, the dialog shows that it is checking.
  if (!installing.has(key)) {
    const slow = setTimeout(() => {
      dlg.dataset.key = key;
      dlg.onclose = null;
      fill($("need-body"), el("h3", { text: heading0 }), el("p", { class: "muted", text: "Перевіряю, що вже встановлено…" }), progressBar(null));
      if (!dlg.open) dlg.showModal();
    }, 250);
    await loadFeatures(false);
    clearTimeout(slow);
  }
  const f = featureOf(key);
  if (f && f.state === "installed") {
    if (dlg.open && dlg.dataset.key === key) dlg.close();
    return true;
  }
  dlg.dataset.key = key;
  if (!f) {
    // never a silent «yes»: the list could not be read, so say so and let the press be tried again
    return new Promise((resolve) => {
      dlg.onclose = () => resolve(false);
      fill($("need-body"),
        el("h3", { text: heading0 }),
        el("p", { class: "error", text: "Не вдалося перевірити, що вже встановлено. Спробуй ще раз за хвилинку." }),
        el("div", { class: "need-actions" },
          el("button", { class: "quiet", text: "Закрити", onclick: () => dlg.close() }),
          el("button", { text: "Спробувати ще раз", onclick: () => { dlg.onclose = null; needFeature(key, title).then(resolve); } })));
      if (!dlg.open) dlg.showModal();
    });
  }
  const heading = title || NEED_TEXT[key] || f.name;
  return new Promise((resolve) => {
    const finish = (ok) => {
      if (dlg.open) dlg.close();
      resolve(ok);
    };
    dlg.onclose = () => resolve(featureOf(key)?.state === "installed");
    if (f.state === "unavailable") {
      fill($("need-body"),
        el("h3", { text: heading }),
        el("p", { class: "muted", text: "На цьому комп'ютері воно недоступне." }),
        el("div", { class: "need-actions" }, el("button", { text: "Зрозуміло", onclick: () => finish(false) })));
    } else {
      const start = () => {
        (featureWaiters.get(key) || featureWaiters.set(key, []).get(key)).push((ok) => {
          if (ok) finish(true);
          else drawNeedAsk(key, heading, start, finish, featureOf(key)?.error);
        });
        installFeature(key);
      };
      if (installing.has(key)) {
        drawNeedProgress(key, heading);
        (featureWaiters.get(key) || featureWaiters.set(key, []).get(key)).push((ok) => finish(ok));
      } else drawNeedAsk(key, heading, start, finish);
    }
    if (!dlg.open) dlg.showModal();
  });
}

function drawNeedAsk(key, heading, start, finish, error) {
  const f = featureOf(key);
  fill($("need-body"),
    el("h3", { text: heading }),
    el("p", { class: error ? "error" : "muted", text: error || `Завантажиться приблизно ${mbText(f.mb)}.` }),
    el("div", { class: "need-actions" },
      el("button", { class: "quiet", text: "Скасувати", onclick: () => finish(false) }),
      el("button", { text: error ? "Спробувати ще раз" : "Встановити", autofocus: "", onclick: start })));
  $("need").querySelector(".need-actions button:last-child")?.focus();
}

function drawNeedProgress(key, heading) {
  const dlg = $("need");
  if (!dlg.open || dlg.dataset.key !== key) return;
  const f = featureOf(key);
  fill($("need-body"),
    el("h3", { text: heading || dlg.querySelector("h3")?.textContent || f.name }),
    el("p", { class: "muted", text: `Встановлюю «${f.name}»…` }),
    progressBar(installing.get(key)),
    el("div", { class: "need-actions" },
      el("button", { class: "quiet", text: "Зупинити", onclick: () => invoke("feature_stop", { key }).catch(() => {}) })));
}
