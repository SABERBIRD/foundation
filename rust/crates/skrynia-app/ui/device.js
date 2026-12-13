// The «Пристрій» tab: what this device is, the speed test, and which models run where for each job.
// The test only proposes; where the models run changes only on «Прийняти» or the user's own pick.
// Uses invoke, listen, $, el, fill from app.js.

let deviceTesting = false;
let deviceLast = null;

function deviceError(e) {
  $("device-error").textContent = e ? plain(e) : "";
}

function lines(target, list) {
  fill(target, (list || []).map((l) => el("li", { text: l })));
}

function placeUk(p) {
  return p && p.by_user ? `${p.what} (твій вибір)` : p ? p.what : "";
}

function showDevice(s) {
  deviceLast = s;
  deviceError("");
  const nav = document.querySelector('[data-go="device"]');
  if (nav) nav.classList.toggle("dot", !!(s.needs_test || (s.differs && s.differs.length && s.tested_at)));

  const banner = $("device-banner");
  if (s.never_tested) {
    banner.hidden = false;
    banner.textContent = `Скриня ще не перевіряла цей пристрій («${s.machine}»). Перевірка займає кілька секунд і лише пропонує, які моделі тут підходять.`;
  } else if (s.hardware_changed) {
    banner.hidden = false;
    banner.textContent = "Залізо змінилось від останньої перевірки. Варто перевірити ще раз: вибір моделей лишається твоїм, поки ти не приймеш нову пропозицію.";
  } else {
    banner.hidden = true;
  }

  lines($("device-lines"), s.device);
  fill($("device-then"), s.device_then && s.device_then.length
    ? [el("p", { class: "muted", text: "Під час останньої перевірки було:" }), el("ul", { class: "lines muted" }, s.device_then.map((l) => el("li", { text: l })))]
    : []);
  $("device-tested").textContent = s.tested_at ? `Остання перевірка: ${s.tested_at}.` : "Ще не перевірялась.";
  lines($("device-bench"), s.bench);
  $("device-test").textContent = s.tested_at ? "Перевірити ще раз" : "Перевірити";
  $("device-test").disabled = deviceTesting;
  lines($("device-notes"), s.notes);

  const differs = (s.picks || []).filter((p) => p.ready && p.differs);
  $("device-accept-all").hidden = !differs.length;

  fill($("device-picks"), (s.picks || []).filter((p) => p.ready).map(pickCard));
  const later = (s.picks || []).filter((p) => !p.ready && p.suggested);
  fill($("device-later"), later.length
    ? [el("h3", { text: "Для довідки (цих робіт ще немає в програмі)" }),
       el("ul", { class: "lines muted" }, later.map((p) => el("li", { text: `${p.suggested.line} (${p.suggested.why})` })))]
    : []);
}

function pickCard(p) {
  const sug = p.suggested, conf = p.confirmed;
  const now = conf
    ? el("p", { class: "now" + (p.differs ? " differs" : ""), text: `Зараз: ${placeUk(conf)}` })
    : el("p", { class: "now differs", text: "Зараз: як до перевірки (відеокарта, де вона є)." });
  const select = el("select", { onchange: (e) => choose(p.job, e.target.value) },
    el("option", { value: "", text: "Обрати інший варіант…" }),
    p.options.map((o) => {
      const opt = el("option", { value: o.id, text: o.what });
      if (conf && conf.id === o.id) opt.selected = true;
      return opt;
    }));
  return el("div", { class: "card pick" },
    el("h4", { text: p.job_uk[0].toUpperCase() + p.job_uk.slice(1) }),
    sug ? el("p", { text: `Пропозиція: ${sug.what}` }) : null,
    sug ? el("p", { class: "why", text: sug.why }) : null,
    now,
    el("div", { class: "row wrap" },
      p.differs && sug ? el("button", { text: "Прийняти пропозицію", onclick: () => deviceAccept([p.job]) }) : null,
      p.options.length ? select : null));
}

async function loadDevice() {
  try {
    showDevice(await invoke("device_status"));
  } catch (e) {
    deviceError(e);
  }
}

async function testDevice() {
  if (deviceTesting) return;
  deviceTesting = true;
  $("device-test").disabled = true;
  $("device-step").textContent = "Перевіряю…";
  try {
    showDevice(await invoke("device_test"));
    $("device-step").textContent = "Готово. Пропозиція оновилась; що де працює, змінюється лише після «Прийняти».";
  } catch (e) {
    deviceError(e);
    $("device-step").textContent = "";
  } finally {
    deviceTesting = false;
    $("device-test").disabled = false;
  }
}

async function deviceAccept(jobs) {
  try {
    showDevice(await invoke("device_accept", { jobs }));
  } catch (e) {
    deviceError(e);
  }
}

async function choose(job, id) {
  if (!id) return;
  try {
    showDevice(await invoke("device_choose", { job, id }));
  } catch (e) {
    deviceError(e);
  }
}

// When an archive opens: a device Скриня has not seen, or whose hardware changed, gets its speed test
// right away (a proposal only, nothing changes), unless it runs on battery now or the window may not
// write to this archive yet (the test keeps its result in the data folder).
async function deviceOpened(o) {
  try {
    const s = await invoke("device_status");
    showDevice(s);
    if (s.needs_test && !s.on_battery && !(o && o.work_ok === false)) testDevice();
  } catch (e) {
    deviceError(e);
  }
}

listen("device", ({ payload: d }) => {
  $("device-step").textContent = `Перевіряю: ${d.step}…`;
});

$("device-test").addEventListener("click", testDevice);
$("device-accept-all").addEventListener("click", () => deviceAccept([]));
// «Для розробника» in Settings: overview, journal, folders, device.
document.querySelectorAll(".set-row.link[data-go]").forEach((row) => row.addEventListener("click", () => {
  const tab = row.dataset.go;
  showTab(tab);
  if (tab === "device") { if (!deviceTesting) loadDevice(); } else window.onPage(tab);
}));
