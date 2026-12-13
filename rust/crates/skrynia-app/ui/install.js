// What Скриня can do beyond reading files: «Текст на фото», «Обличчя», «Мовлення», «Голоси», «Відео й звук».
// Each is one row in «Налаштування» with one button; a page that needs one asks in a small dialog first.
// Pressing «Встановити» is the user's go for the download; nothing is fetched otherwise.

let features = [];
const installing = new Map(); // key → {done, total}
const featureWaiters = new Map(); // key → [resolve] for the dialogs waiting on an install

function mbText(mb) {
  return mb >= 1000 ? `${(mb / 1000).toLocaleString("uk-UA", { maximumFractionDigits: 1 })}\u00a0ГБ` : `${Math.max(1, Math.round(mb))}\u00a0МБ`;
}

async function loadFeatures() {
  try {
    features = await invoke("features");
  } catch (e) {
    console.warn("features:", e);
    features = [];
  }
  drawFeatures();
  return features;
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
  if (!features.length) return fill(box, el("div", { class: "set-row" }, el("div", { class: "set-name muted", text: "Відкрий архів, щоб побачити можливості." })));
  fill(box, features.map((f) => el("div", { class: "set-row", id: `feature-${f.key}` },
    el("div", { class: "set-name" }, f.name, el("small", { text: f.error || f.gives })),
    featureControl(f))));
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
  faces: "Щоб знаходити людей, потрібне розпізнавання облич",
  text: "Щоб читати текст на фото, потрібне розпізнавання тексту",
  voices: "Щоб розрізняти, хто говорить, потрібне розпізнавання голосів",
  video: "Для відео й звуку потрібен модуль відео",
};

async function needFeature(key, title) {
  // read afresh: what is still missing (and so its size) can change after another install
  if (!installing.has(key)) await loadFeatures();
  const f = featureOf(key);
  if (!f || f.state === "installed") return true;
  const dlg = $("need");
  dlg.dataset.key = key;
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
      el("button", { text: error ? "Спробувати ще раз" : "Встановити", onclick: start })));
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
