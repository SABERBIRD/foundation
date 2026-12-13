// «Карта зв'язків»: every point is a file, every line one pair's vote. Port of the old app's
// static/graph_map.js. Data comes from the `graph_map` page; nothing here changes the archive.
(() => {
  "use strict";

  // Display bands only; matching and layout use the original scores.
  const palette = {
    negative: { moderate: [[243, 173, 168], [233, 111, 107]], strong: [[227, 55, 64], [199, 11, 45]] },
    positive: { moderate: [[158, 211, 174], [92, 184, 120]], strong: [[23, 154, 76], [0, 112, 54]] },
  };
  const UNKNOWN = "#716b7c", NEUTRAL = "#c1b9ab";
  function band(value) {
    if (value == null) return UNKNOWN;
    const strength = Math.abs(value);
    if (strength < 12) return NEUTRAL;
    const strong = strength >= 60;
    const ends = palette[value < 0 ? "negative" : "positive"][strong ? "strong" : "moderate"];
    const at = strong ? (strength - 60) / 39 : (strength - 12) / 47;
    return "rgb(" + ends[0].map((v, i) => Math.round(v + (ends[1][i] - v) * at)).join(",") + ")";
  }
  const colours = Array.from({ length: 199 }, (_, i) => band(i - 99));
  const color = (v) => (v == null ? UNKNOWN : colours[Math.max(0, Math.min(198, 99 + v))]);
  // what a graph is called on screen (the core keeps its own keys)
  const SHOWN = { "що це": "тип файлу", "формат": "формат і розмір" };
  const shownName = (t) => String(t ?? "").replace(/що це|формат(?! і розмір)/g, (m) => SHOWN[m] || m);
  const signed = (v) => (v == null ? "—" : v > 0 ? "+" + v : String(v).replace("-", "−"));

  // Kept between visits to the tab, so the map is not rebuilt each time.
  const S = { token: "", layout: "", nodes: [], points: [], indices: new Map(), options: [],
              view: "all", layoutView: "all", overview: { scores: [], counts: [], lines: [] } };

  window.loadGraphMap = async function (box, nav) {
    const viewSel = el("select", { title: "Що показують кольори" });
    const layoutSel = el("select", { title: "За якою ознакою розкладено точки" });
    const statusText = el("span", { text: "Будую карту… На великому архіві це може тривати." });
    const spin = el("span", { class: "spin", "aria-hidden": "true" });
    const status = el("span", { class: "muted map-status" }, spin, statusText);
    // the line under the bar: what the map does now; the spinner turns while the core works
    const say = (text, busy = false) => { statusText.textContent = text; spin.hidden = !busy; wait.hidden = !busy || S.nodes.length > 0; };
    const wait = el("div", { class: "map-wait" }, el("span", { class: "spin big" }), el("p", { text: "Будую карту…" }));
    const canvas = el("canvas", { class: "map-canvas", tabindex: "0" });
    const panel = el("div", { class: "map-panel" },
      el("p", { class: "muted", text: "Клацни точку, щоб побачити файл. Подвійний клік відкриває його. «Зробити опорною» показує кольорами, як усі інші файли пов'язані з нею." }));
    const tip = el("div", { class: "map-tip", hidden: "" });
    const clear = el("button", { class: "quiet", text: "Скинути опорну", disabled: "" });
    const legend = el("div", { class: "map-legend" },
      ...[[-99, -60, "сильно проти"], [-59, -12, "проти"], [-11, 11, "нейтрально"], [12, 59, "за"], [60, 99, "сильно за"]]
        .map(([a, b, t]) => el("span", {}, el("i", { style: `background:linear-gradient(90deg,${color(a)},${color(b)})` }), `${signed(a)}…${signed(b)} ${t}`)),
      el("span", {}, el("i", { style: `background:${UNKNOWN}` }), "Бракує даних"));
    const zoom = (k) => { cam.scale = Math.max(0.3, Math.min(60, cam.scale * k)); redraw(); };
    fill(box, nav,
      el("div", { class: "row map-bar" },
        el("label", {}, "Кольори: ", viewSel), el("label", {}, "Розкладка: ", layoutSel), clear,
        el("button", { class: "quiet", text: "−", onclick: () => zoom(1 / 1.4) }),
        el("button", { class: "quiet", text: "+", onclick: () => zoom(1.4) }),
        el("button", { class: "quiet", text: "Уся карта", onclick: () => { Object.assign(cam, { scale: 1, x: 0, y: 0 }); redraw(); } }),
        status),
      legend,
      el("div", { class: "map-wrap" }, el("div", { class: "map-stage" }, canvas, tip, wait), panel));

    const ctx = canvas.getContext("2d");
    const cam = { scale: 1, x: 0, y: 0 };
    let shown = S.overview, screen = [], anchor = null, target = null, frame = 0, serial = 0;

    function redraw() { if (!frame) frame = requestAnimationFrame(draw); }
    function draw() {
      frame = 0;
      if (!canvas.isConnected) return;
      const w = canvas.clientWidth, h = canvas.clientHeight, r = Math.min(2, devicePixelRatio || 1);
      if (canvas.width !== Math.round(w * r) || canvas.height !== Math.round(h * r)) {
        canvas.width = Math.round(w * r); canvas.height = Math.round(h * r);
      }
      ctx.setTransform(r, 0, 0, r, 0, 0);
      ctx.clearRect(0, 0, w, h);
      const size = Math.min(w, h) * 0.86 * cam.scale;
      screen = S.points.map(([x, y]) => [w / 2 + cam.x + (x - 0.5) * size, h / 2 + cam.y + (y - 0.5) * size]);
      ctx.lineWidth = anchor === null ? 0.7 : 1.2;
      for (const [a, b, v] of shown.lines) {
        const p = screen[a], q = screen[b];
        if (!p || !q) continue;
        ctx.strokeStyle = color(v);
        ctx.globalAlpha = (anchor === null ? 0.045 : 0.16) + Math.abs(v) / (anchor === null ? 530 : 260);
        ctx.beginPath(); ctx.moveTo(p[0], p[1]); ctx.lineTo(q[0], q[1]); ctx.stroke();
      }
      ctx.globalAlpha = 1;
      const rad = S.nodes.length > 4000 ? 2.2 : S.nodes.length > 400 ? 3.1 : 4.3;
      const layers = new Map();
      screen.forEach(([x, y], i) => {
        if (x < -5 || x > w + 5 || y < -5 || y > h + 5) return;
        const c = color(shown.scores[i]);
        if (!layers.has(c)) layers.set(c, []);
        layers.get(c).push([x, y]);
      });
      for (const [c, group] of layers) {
        ctx.beginPath();
        for (const [x, y] of group) { ctx.moveTo(x + rad, y); ctx.arc(x, y, rad, 0, Math.PI * 2); }
        ctx.fillStyle = c; ctx.fill();
      }
      for (const [id, stroke] of [[anchor, "#332419"], [target, "#ac682b"]]) {
        const p = screen[S.indices.get(id)];
        if (!p) continue;
        ctx.beginPath(); ctx.arc(p[0], p[1], rad + 3.5, 0, Math.PI * 2);
        ctx.strokeStyle = stroke; ctx.lineWidth = 2; ctx.stroke();
      }
    }

    function nearest(ev) {
      const rect = canvas.getBoundingClientRect(), x = ev.clientX - rect.left, y = ev.clientY - rect.top;
      let best = -1, dist = 144;
      screen.forEach(([px, py], i) => { const d = (px - x) ** 2 + (py - y) ** 2; if (d < dist) { dist = d; best = i; } });
      return best < 0 ? null : { i: best, x, y };
    }

    function options(select, list, special, value) {
      const groups = new Map();
      select.replaceChildren();
      if (special) select.add(new Option("Як кольори", "active"));
      for (const o of list) {
        if (!groups.has(o.group)) { const g = el("optgroup", { label: o.group }); groups.set(o.group, g); select.append(g); }
        groups.get(o.group).append(new Option(shownName(o.label), o.id));
      }
      select.value = value;
      if (!select.value) select.value = special ? "active" : "all";
    }

    async function loadView() {
      const mine = ++serial;
      S.view = viewSel.value || S.view;
      S.layoutView = layoutSel.value || S.layoutView;
      say(S.token ? "Оновлюю…" : "Будую карту… На великому архіві це може тривати.", true);
      let r;
      try {
        r = await page("graph_map", { view: S.view, layout: S.layoutView, token: S.token, positions: S.layout });
      } catch (e) {
        if (mine === serial) say(plain(e));
        return;
      }
      if (mine !== serial || !canvas.isConnected) return;
      if (r.nodes) {
        S.nodes = r.nodes; S.options = r.options;
        S.indices = new Map(r.nodes.map((n, i) => [n.id, i]));
        options(viewSel, r.options, false, S.view);
        options(layoutSel, r.options, true, S.layoutView);
        if (anchor && !S.indices.has(anchor)) anchor = target = null;
      }
      if (r.points) S.points = r.points;
      S.token = r.token; S.layout = r.layout;
      S.overview = { scores: r.scores, counts: r.counts, lines: r.lines };
      say(S.nodes.length ? `Файлів: ${S.nodes.length} · ліній: ${r.lines.length}` : "На карті ще немає файлів.");
      if (anchor) return focus(anchor);
      shown = S.overview;
      redraw();
    }

    async function focus(id) {
      anchor = id; target = null;
      clear.disabled = false;
      const mine = ++serial;
      say("Порівнюю з усіма файлами…", true);
      try {
        const r = await page("graph_map", { action: "focus", view: S.view, token: S.token, anchor: id });
        if (mine !== serial) return;
        if (r.changed) return loadView();
        shown = { scores: r.scores, lines: r.lines };
        say(`Опорна: ${S.nodes[S.indices.get(id)].name}`);
      } catch (e) { if (mine === serial) say(plain(e)); }
      redraw();
      card(id);
    }

    function rows(list) {
      return el("table", { class: "map-rows" }, ...list.map((s) =>
        el("tr", {}, el("td", { text: shownName(s.graph) }), el("td", { class: "muted", text: s.level || "бракує даних" }),
          el("td", { class: "num", style: `color:${color(s.score)}`, text: signed(s.score) }))));
    }

    function card(id) {
      const n = S.nodes[S.indices.get(id)];
      const preview = el("div", { class: "map-preview" });
      page("graph_map", { action: "preview", file: id }).then((h) => h && preview.replaceChildren(thumbOf(h, true))).catch(() => {});
      const box = el("div", {},
        el("h3", { text: n.name }),
        el("p", { class: "muted", text: [n.date.replace("T", " "), (n.ext || "").toUpperCase()].filter(Boolean).join(" · ") }),
        preview,
        el("div", { class: "row" },
          el("button", { class: "quiet", text: "Відкрити", onclick: () => window.openFileView(id) }),
          id !== anchor ? el("button", { class: "quiet", text: "Зробити опорною", onclick: () => focus(id) }) : el("span", { class: "muted", text: "Опорна точка" })));
      fill(panel, box);
      return box;
    }

    async function inspect(id) {
      // a click shows the file; with an anchor chosen it also shows how the two are linked
      if (!anchor || id === anchor) { target = id === anchor ? null : id; redraw(); card(id); return; }
      target = id; redraw();
      const box = card(id);
      try {
        const r = await page("graph_map", { action: "pair", view: S.view, token: S.token, anchor, target: id });
        if (r.changed) return loadView();
        if (target !== id) return;
        const name = viewSel.selectedOptions[0]?.textContent || "Усі ознаки";
        const score = r.scores[S.view];
        box.append(el("h4", { text: score == null ? "Для цієї пари бракує даних" : `${name} · ${signed(score)}` }),
          el("p", { class: "muted", text: `Відносно «${S.nodes[S.indices.get(anchor)].name}»` }),
          el("details", S.view === "all" || S.view.startsWith("raw:") ? { open: "" } : {}, el("summary", { text: "Окремі ознаки" }), rows(r.signals)));
        for (const [key, list] of Object.entries(r.questions)) {
          const label = shownName(S.options.find((o) => o.id === key)?.label || key);
          box.append(el("details", key === S.view ? { open: "" } : {}, el("summary", { text: `${label} · ${signed(r.scores[key])}` }), rows(list)));
        }
      } catch (e) { box.append(el("p", { class: "error", text: String(e) })); }
    }

    let drag = null, moved = false;
    canvas.addEventListener("pointerdown", (e) => { drag = { x: e.clientX, y: e.clientY }; moved = false; canvas.setPointerCapture(e.pointerId); });
    canvas.addEventListener("pointermove", (e) => {
      if (drag) {
        const dx = e.clientX - drag.x, dy = e.clientY - drag.y;
        if (Math.abs(dx) + Math.abs(dy) > 3) moved = true;
        if (moved) { cam.x += dx; cam.y += dy; drag = { x: e.clientX, y: e.clientY }; tip.hidden = true; redraw(); }
        return;
      }
      const hit = nearest(e);
      if (!hit) { tip.hidden = true; return; }
      const n = S.nodes[hit.i], v = shown.scores[hit.i];
      tip.textContent = `${n.name} · ${signed(v)}` + (shown.counts ? ` · зв'язків ${shown.counts[hit.i]}` : "");
      tip.style.left = hit.x + 12 + "px"; tip.style.top = hit.y + 12 + "px"; tip.hidden = false;
    });
    canvas.addEventListener("pointerup", (e) => {
      if (drag && !moved) { const hit = nearest(e); if (hit) inspect(S.nodes[hit.i].id); }
      drag = null;
    });
    canvas.addEventListener("dblclick", (e) => { const hit = nearest(e); if (hit) window.openFileView(S.nodes[hit.i].id); });
    canvas.addEventListener("pointerleave", () => { tip.hidden = true; });
    canvas.addEventListener("wheel", (e) => {
      e.preventDefault();
      const rect = canvas.getBoundingClientRect();
      const k = e.deltaY < 0 ? 1.2 : 1 / 1.2;
      const ox = e.clientX - rect.left - canvas.clientWidth / 2, oy = e.clientY - rect.top - canvas.clientHeight / 2;
      const next = Math.max(0.3, Math.min(60, cam.scale * k)), f = next / cam.scale;
      cam.x = ox - (ox - cam.x) * f; cam.y = oy - (oy - cam.y) * f; cam.scale = next;
      redraw();
    }, { passive: false });
    clear.addEventListener("click", () => { anchor = target = null; clear.disabled = true; shown = S.overview; fill(panel); say(`Файлів: ${S.nodes.length}`); redraw(); });
    viewSel.addEventListener("change", loadView);
    layoutSel.addEventListener("change", loadView);
    new ResizeObserver(redraw).observe(canvas);

    if (S.options.length) {
      options(viewSel, S.options, false, S.view);
      options(layoutSel, S.options, true, S.layoutView);
      redraw();
    }
    await loadView();
  };
})();
