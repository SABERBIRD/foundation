(() => {
    "use strict";
    const byId = id => document.getElementById(id);
    const canvas = byId("map-canvas");
    const ctx = canvas.getContext("2d");
    const viewSelect = byId("map-view");
    const layoutSelect = byId("map-layout");
    const panel = byId("map-panel");
    const tooltip = byId("map-tooltip");
    const status = byId("map-status");
    const clear = byId("map-clear");
    const previews = new Map();
    const camera = {scale: 1, x: 0, y: 0};
    let token = "", layout = "", nodes = [], points = [], indices = new Map();
    let overview = {scores: [], counts: [], lines: []};
    let shown = overview, screen = [], anchor = null, target = null, keyboard = null;
    let viewRequest = 0, focusRequest = 0, pairRequest = 0, frame = 0;
    let pointer = null, hoverTimer, hideTimer;
    let hovered = null;

    const create = (tag, value, classname) => {
        const node = document.createElement(tag);
        if (value !== undefined) node.textContent = value;
        if (classname) node.className = classname;
        return node;
    };

    const signed = value => value == null ? "—" : value > 0 ? "+" + value : String(value).replace("-", "−");
    const viewName = () => viewSelect.selectedOptions[0]?.textContent || "Усі графи";
    // Boundaries affect the display only. Matching and layout use the original scores.
    const palette = {
        negative: {moderate: [[243, 173, 168], [233, 111, 107]], strong: [[227, 55, 64], [199, 11, 45]]},
        positive: {moderate: [[158, 211, 174], [92, 184, 120]], strong: [[23, 154, 76], [0, 112, 54]]}
    };
    const UNKNOWN = "#716b7c";
    const NEUTRAL = "#c1b9ab";

    function bandColor(value) {
        if (value == null) return UNKNOWN;
        const strength = Math.abs(value);
        if (strength < 12) return NEUTRAL;
        const sign = value < 0 ? "negative" : "positive";
        const strong = strength >= 60;
        const ends = palette[sign][strong ? "strong" : "moderate"];
        const position = strong ? (strength - 60) / 39 : (strength - 12) / 47;
        const channels = ends[0].map((v, i) => Math.round(v + (ends[1][i] - v) * position));
        return "rgb(" + channels.join(",") + ")";
    }

    const colours = Array.from({length: 199}, (_, index) => bandColor(index - 99));
    const color = value => value == null ? UNKNOWN : colours[Math.max(0, Math.min(198, 99 + value))];
    for (const swatch of document.querySelectorAll("[data-map-band]")) {
        const [first, last] = swatch.dataset.mapBand.split(",").map(Number);
        swatch.style.background = "linear-gradient(90deg," + color(first) + "," + color(last) + ")";
    }

    async function get(parameters) {
        const response = await fetch("/graph-map/data?" + new URLSearchParams(parameters));
        const result = await response.json();
        if (!response.ok) throw new Error(result.error || "Помилка читання карти.");
        return result;
    }

    function setOptions(select, options, special) {
        const old = select.value || "all";
        const groups = new Map();
        select.replaceChildren();
        if (special) select.add(new Option("Граф для перегляду", "active"));
        for (const option of options) {
            if (!groups.has(option.group)) {
                const group = document.createElement("optgroup");
                group.label = option.group;
                groups.set(option.group, group);
                select.append(group);
            }
            groups.get(option.group).append(new Option(option.label, option.id));
        }
        select.value = old;
        select.disabled = false;
    }

    function redraw() {
        if (!frame) frame = requestAnimationFrame(draw);
    }

    function draw() {
        frame = 0;
        const width = canvas.clientWidth, height = canvas.clientHeight;
        const ratio = Math.min(2, window.devicePixelRatio || 1);
        if (canvas.width !== Math.round(width * ratio) || canvas.height !== Math.round(height * ratio)) {
            canvas.width = Math.round(width * ratio);
            canvas.height = Math.round(height * ratio);
        }
        ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
        ctx.clearRect(0, 0, width, height);
        const size = Math.min(width, height) * .86 * camera.scale;
        screen = points.map(([x, y]) => [
            width / 2 + camera.x + (x - .5) * size,
            height / 2 + camera.y + (y - .5) * size
        ]);
        ctx.lineWidth = anchor === null ? .7 : 1.2;
        for (const [a, b, value] of shown.lines) {
            const [x1, y1] = screen[a], [x2, y2] = screen[b];
            if (Math.max(x1, x2) < 0 || Math.min(x1, x2) > width ||
                Math.max(y1, y2) < 0 || Math.min(y1, y2) > height) continue;
            ctx.strokeStyle = color(value);
            ctx.globalAlpha = (anchor === null ? .045 : .16) + Math.abs(value) / (anchor === null ? 530 : 260);
            ctx.beginPath();
            ctx.moveTo(x1, y1);
            ctx.lineTo(x2, y2);
            ctx.stroke();
        }
        ctx.globalAlpha = 1;
        const radius = nodes.length > 4000 ? 2.2 : nodes.length > 400 ? 3.1 : 4.3;
        const layers = new Map();
        screen.forEach(([x, y], i) => {
            if (x < -5 || x > width + 5 || y < -5 || y > height + 5) return;
            const fill = color(shown.scores[i]);
            if (!layers.has(fill)) layers.set(fill, []);
            layers.get(fill).push([x, y]);
        });
        for (const [fill, group] of layers) {
            ctx.beginPath();
            for (const [x, y] of group) {
                ctx.moveTo(x + radius, y);
                ctx.arc(x, y, radius, 0, Math.PI * 2);
            }
            ctx.fillStyle = fill;
            ctx.fill();
        }
        for (const [id, stroke] of [[anchor, "#332419"], [target, "#ac682b"], [keyboard, "#84603a"]]) {
            const p = screen[indices.get(id)];
            if (!p) continue;
            ctx.beginPath();
            ctx.arc(...p, radius + 3.5, 0, Math.PI * 2);
            ctx.strokeStyle = stroke;
            ctx.lineWidth = 2;
            ctx.stroke();
        }
    }

    function pointAt(x, y) {
        let index = null, best = 10 ** 2;
        screen.forEach(([px, py], i) => {
            const distance = (px - x) ** 2 + (py - y) ** 2;
            if (distance < best) {
                index = i;
                best = distance;
            }
        });
        return index;
    }

    function edgeAt(x, y) {
        let hit = null, distance = 5 ** 2;
        for (const edge of shown.lines) {
            const [a, b] = edge;
            const [px, py] = screen[a], [qx, qy] = screen[b];
            const dx = qx - px, dy = qy - py;
            const divisor = dx * dx + dy * dy;
            if (!divisor) continue;
            const t = Math.max(0, Math.min(1, ((x - px) * dx + (y - py) * dy) / divisor));
            const metric = (x - px - t * dx) ** 2 + (y - py - t * dy) ** 2;
            if (metric < distance) {
                hit = edge;
                distance = metric;
            }
        }
        return hit;
    }

    function zoom(factor, x = canvas.clientWidth / 2, y = canvas.clientHeight / 2) {
        const next = Math.min(60, Math.max(.5, camera.scale * factor));
        const ratio = next / camera.scale;
        const cx = x - canvas.clientWidth / 2, cy = y - canvas.clientHeight / 2;
        camera.x = cx - (cx - camera.x) * ratio;
        camera.y = cy - (cy - camera.y) * ratio;
        camera.scale = next;
        closeTooltip();
        redraw();
    }

    function fileLink(node, text, original = false) {
        const link = create("a", text);
        link.href = (original ? "/orig/" : "/file/") + encodeURIComponent(node.id);
        return link;
    }

    function loadPreview(node, container) {
        if (!previews.has(node.id)) {
            if (previews.size >= 128) previews.delete(previews.keys().next().value);
            previews.set(node.id, get({action: "preview", file: node.id}).catch(() => ({})));
        }
        previews.get(node.id).then(data => {
            if (!container.isConnected) return;
            if (data.thumb) {
                const link = fileLink(node);
                const image = create("img");
                image.src = data.thumb;
                image.alt = "Прев’ю · " + node.name;
                link.append(image);
                container.replaceChildren(link);
            } else if (data.excerpt) {
                container.replaceChildren(create("blockquote", data.excerpt));
            } else {
                container.replaceChildren(create("p", "Прев’ю недоступне.", "muted"));
            }
        });
    }

    function closeTooltip() {
        clearTimeout(hoverTimer);
        clearTimeout(hideTimer);
        hovered = null;
        tooltip.hidden = true;
    }

    function openTooltip(i, x, y) {
        const node = nodes[i];
        const preview = create("div");
        const pairCount = anchor === null ? "Перевірено пар: " + (overview.counts[i] || 0) : "";
        const info = create("div", [node.date.replace("T", " "), signed(shown.scores[i]), pairCount]
            .filter(Boolean).join(" · "));
        tooltip.replaceChildren(fileLink(node, node.name), info, preview);
        tooltip.hidden = false;
        tooltip.style.left = Math.max(6, Math.min(x + 12, canvas.clientWidth - tooltip.offsetWidth - 6)) + "px";
        tooltip.style.top = Math.max(6, Math.min(y + 10, canvas.clientHeight - 180)) + "px";
        loadPreview(node, preview);
    }

    function table(rows) {
        const t = create("table");
        const headers = t.createTHead().insertRow();
        for (const title of ["Сигнал", "Вимірювання або рівень", "Голос"]) headers.append(create("th", title));
        const tbody = t.createTBody();
        for (const row of rows) {
            const line = tbody.insertRow();
            line.append(create("td", row.graph), create("td", row.level || "Бракує даних"),
                        create("td", signed(row.score)));
        }
        return t;
    }

    function details(title, rows, open = false) {
        const section = create("details");
        section.open = open;
        section.append(create("summary", title), table(rows));
        return section;
    }

    function fileCard(id) {
        const node = nodes[indices.get(id)];
        const card = create("div", undefined, "map-card");
        const preview = create("div");
        const actions = create("div", undefined, "map-actions");
        actions.append(fileLink(node, "Картка файлу"), fileLink(node, "Відкрити оригінал", true));
        if (id !== anchor) {
            const pin = create("button", "Зробити опорною");
            pin.type = "button";
            pin.onclick = () => selectAnchor(id);
            actions.append(pin);
        }
        card.append(create("h2", node.name), create("p", [node.date.replace("T", " "), node.ext.toUpperCase()]
            .filter(Boolean).join(" · ")), preview, actions);
        panel.replaceChildren(card);
        loadPreview(node, preview);
        return card;
    }

    async function inspect(id) {
        target = id === anchor ? null : id;
        const serial = ++pairRequest;
        const card = fileCard(id);
        redraw();
        if (id === anchor) {
            card.prepend(create("p", "Опорна точка", "muted"));
            return;
        }
        const currentView = viewSelect.value;
        const source = nodes[indices.get(anchor)];
        try {
            const data = await get({action: "pair", view: currentView, token, anchor, target: id});
            if (serial !== pairRequest) return;
            if (data.changed) return loadView();
            const score = data.scores[currentView];
            card.append(create("h3", score == null ? "Для цієї пари бракує даних" : viewName() + " · " + signed(score)),
                        create("p", "Відносно «" + source.name + "»", "muted"));
            if (currentView.startsWith("raw:")) {
                const stream = data.signals.find(row => "raw:" + row.graph === currentView);
                if (stream) card.append(table([stream]));
            }
            card.append(details("Окремі графи", data.signals, currentView === "all"));
            for (const [key, rows] of Object.entries(data.questions)) {
                const label = Array.from(viewSelect.options).find(o => o.value === key).textContent;
                card.append(details(label + " · " + signed(data.scores[key]), rows, key === currentView));
            }
        } catch (error) {
            if (serial === pairRequest) card.append(create("p", error.message));
        }
    }

    async function selectAnchor(id, inspectAfter = null) {
        if (!indices.has(id)) return;
        anchor = id;
        target = null;
        closeTooltip();
        clear.disabled = false;
        const serial = ++focusRequest;
        ++pairRequest;
        if (!inspectAfter) inspect(id);
        status.textContent = "Порівнюю з усіма файлами…";
        redraw();
        try {
            const data = await get({action: "focus", view: viewSelect.value, token, anchor: id});
            if (serial !== focusRequest) return;
            if (data.changed) return loadView();
            shown = data;
            const count = shown.scores.filter(v => v !== null).length;
            status.textContent = "Порівняно з опорною точкою: " + count + " із " + (nodes.length - 1) + " файлів.";
            redraw();
            if (inspectAfter) inspect(inspectAfter);
        } catch (error) {
            if (serial === focusRequest) status.textContent = error.message;
        }
    }

    function overviewStatus() {
        status.textContent = nodes.length
            ? "Файлів на карті: " + nodes.length + ". Колір узагальнює перевірені зв’язки."
            : "На карті поки немає файлів.";
    }

    function unpin() {
        anchor = target = null;
        ++focusRequest;
        ++pairRequest;
        clear.disabled = true;
        shown = overview;
        panel.replaceChildren(create("h2", "Файл і зв’язки"),
            create("p", "Натисни на файл, щоб порівняти з ним увесь архів."));
        overviewStatus();
        redraw();
    }

    async function loadView() {
        const serial = ++viewRequest;
        ++focusRequest;
        ++pairRequest;
        closeTooltip();
        status.textContent = "Рахую розкладку та голоси…";
        try {
            const data = await get({view: viewSelect.value || "all", layout: layoutSelect.value || "all", token, positions: layout});
            if (serial !== viewRequest) return;
            if (data.nodes) {
                nodes = data.nodes;
                indices = new Map(nodes.map((node, i) => [node.id, i]));
                setOptions(viewSelect, data.options, false);
                setOptions(layoutSelect, data.options, true);
                previews.clear();
            }
            if (data.points) {
                points = data.points;
                Object.assign(camera, {scale: 1, x: 0, y: 0});
            }
            token = data.token;
            layout = data.layout;
            overview = {scores: data.scores, counts: data.counts, lines: data.lines};
            shown = overview;
            overviewStatus();
            redraw();
            if (anchor && indices.has(anchor)) {
                await selectAnchor(anchor, target && indices.has(target) ? target : null);
            } else if (anchor) {
                unpin();
            }
        } catch (error) {
            if (serial === viewRequest) status.textContent = error.message;
        }
    }

    function choose(i) {
        const node = nodes[i];
        if (node) {
            if (anchor === null) selectAnchor(node.id);
            else inspect(node.id);
        }
    }

    canvas.addEventListener("pointerdown", event => {
        if (event.button !== 0) return;
        pointer = {id: event.pointerId, x: event.offsetX, y: event.offsetY, moved: false};
        canvas.setPointerCapture(event.pointerId);
        closeTooltip();
    });
    canvas.addEventListener("pointermove", event => {
        if (pointer) {
            const dx = event.offsetX - pointer.x, dy = event.offsetY - pointer.y;
            if (pointer.moved || Math.hypot(dx, dy) > 4) {
                pointer.moved = true;
                pointer.x = event.offsetX;
                pointer.y = event.offsetY;
                camera.x += dx;
                camera.y += dy;
                redraw();
            }
            return;
        }
        if (event.pointerType === "touch") return;
        const i = pointAt(event.offsetX, event.offsetY);
        if (hovered === i) return;
        closeTooltip();
        hovered = i;
        if (i !== null) {
            const {offsetX, offsetY} = event;
            hoverTimer = setTimeout(() => openTooltip(i, offsetX, offsetY), 170);
        }
    });
    canvas.addEventListener("pointerup", event => {
        if (!pointer) return;
        const moved = pointer.moved;
        pointer = null;
        if (moved) return;
        const i = pointAt(event.offsetX, event.offsetY);
        if (i !== null) {
            choose(i);
            if (event.pointerType === "touch") openTooltip(i, event.offsetX, event.offsetY);
        } else {
            const edge = edgeAt(event.offsetX, event.offsetY);
            if (edge) selectAnchor(nodes[edge[0]].id, nodes[edge[1]].id);
        }
    });
    canvas.addEventListener("pointercancel", () => { pointer = null; });
    canvas.addEventListener("pointerleave", () => {
        clearTimeout(hoverTimer);
        hideTimer = setTimeout(closeTooltip, 220);
    });
    tooltip.addEventListener("pointerenter", () => clearTimeout(hideTimer));
    tooltip.addEventListener("pointerleave", closeTooltip);
    canvas.addEventListener("wheel", event => {
        event.preventDefault();
        zoom(Math.exp(-event.deltaY * .0015), event.offsetX, event.offsetY);
    }, {passive: false});
    canvas.addEventListener("keydown", event => {
        if (event.key === "Escape") return unpin();
        const index = indices.get(keyboard);
        if (event.key === "Enter") return choose(index ?? 0);
        if (!nodes.length || !["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(event.key)) return;
        event.preventDefault();
        const step = ["ArrowLeft", "ArrowUp"].includes(event.key) ? -1 : 1;
        const i = ((index ?? -1) + step + nodes.length) % nodes.length;
        keyboard = nodes[i].id;
        if (screen[i]) {
            const [x, y] = screen[i];
            if (x < 0 || x > canvas.clientWidth || y < 0 || y > canvas.clientHeight) {
                camera.x += canvas.clientWidth / 2 - x;
                camera.y += canvas.clientHeight / 2 - y;
            }
        }
        redraw();
    });
    byId("map-zoom-in").onclick = () => zoom(1.35);
    byId("map-zoom-out").onclick = () => zoom(1 / 1.35);
    byId("map-reset").onclick = () => {
        Object.assign(camera, {scale: 1, x: 0, y: 0});
        redraw();
    };
    clear.onclick = unpin;
    viewSelect.onchange = loadView;
    layoutSelect.onchange = loadView;
    new ResizeObserver(redraw).observe(canvas);
    loadView();
})();
