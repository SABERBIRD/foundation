// The «Пристрій» tab: what this device is, the speed test, and which models run where for each job.
// The test only proposes and this page only shows: which model runs where is chosen in «Параметри», one row
// per part, and changes only on «Прийняти» there (docs/decisions.md, 2026-12-13 14:20).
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
  // the rows in «Параметри» show the same picks; an open choice sheet is left as it is
  if (typeof deviceInfo !== "undefined") { deviceInfo = s; if (typeof drawFeatures === "function") drawFeatures(); }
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

  fill($("device-picks"), (s.picks || []).filter((p) => p.ready).map(pickCard));
  const later = (s.picks || []).filter((p) => !p.ready && p.suggested);
  fill($("device-later"), later.length
    ? [el("h3", { text: "Для довідки (цих робіт ще немає в програмі)" }),
       el("ul", { class: "lines muted" }, later.map((p) => el("li", { text: `${p.suggested.line} (${p.suggested.why})` })))]
    : []);
}

// One job, as text only: what runs now and what the check proposes. Changing it is in «Параметри».
function pickCard(p) {
  const sug = p.suggested, conf = p.confirmed;
  return el("div", { class: "card pick" },
    el("h4", { text: p.job_uk[0].toUpperCase() + p.job_uk.slice(1) }),
    el("p", { class: "now" + (p.differs ? " differs" : ""), text: conf ? `Зараз: ${placeUk(conf)}` : "Зараз: як до перевірки (відеокарта, де вона є)." }),
    sug && p.differs ? el("p", { text: `Перевірка пропонує: ${sug.what}` }) : null,
    sug && p.differs ? el("p", { class: "why", text: sug.why }) : null);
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
// «Для розробника» in Settings: overview, journal, folders, device.
document.querySelectorAll(".set-row.link[data-go]").forEach((row) => row.addEventListener("click", () => {
  const tab = row.dataset.go;
  showTab(tab);
  if (tab === "device") { if (!deviceTesting) loadDevice(); } else window.onPage(tab);
}));
