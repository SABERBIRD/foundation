# Передача справ (стан на 2026-12-08, ранок — current state: START HERE below)

Прочитай це першим, потім `docs/core.md` (що вміє ядро) і `docs/decisions.md` (журнал рішень — кінець файлу найсвіжіший).

## Проєкт

«Скриня» — self-hosted сімейний архів фото й документів з локальним ШІ. Проєктування — в `docs/`. **Ядро працює** (пакет `skrynia/`), користувач щодня ганяє його на своїх ~1500 фото (byLEUS + qweer, разом ~2100 файлів з копіями).

Уся робота — у гілці `docs/initial-design` (PR #1 до `main`, не злитий). Останній коміт на момент передачі — див. `git log -1`.

## Користувач і як з ним працювати

- **Documentation language (user's rule, 2026-12-08): write all NEW documentation in English** — every new line in `docs/`, `HANDOFF.md`, code comments and docstrings, commit messages. Do not translate existing Ukrainian text in bulk; it gets converted gradually. UI text stays Ukrainian. Talk to the user in Ukrainian.

- Спілкується українською, часто голосом (текст з розпізнаванням — бувають помилки), з телефона; шле багато скрінів однією пачкою — **відповідати після всіх скрінів, коли він каже**.
- Не програміст, але інженерно мислить і помічає логічні нестиковки — пояснювати причину, а не лише «виправив».
- Не хоче складності назовні: **лише «мітка» (твоя / авто)**, жодних «фасетів», «тегів», «сутностей» в інтерфейсі; без відсотків; групи міток замість довгих списків.
- **Одна команда для копіювання.** Оновлення завжди так (SHA повний, не гілка — інакше кеш GitHub):
  ```
  cd $HOME; Remove-Item skrynia-app -Recurse -Force -ErrorAction SilentlyContinue; irm https://github.com/SABERBIRD/foundation/archive/<SHA>.zip -OutFile skrynia.zip; Expand-Archive skrynia.zip skrynia-app; cd (Get-Item skrynia-app\foundation-*).FullName; python -m skrynia --data "W:\Скриня" serve
  ```
  Код завжди в одній папці `$HOME\skrynia-app` (стара версія стирається; раніше кожне оновлення лишало нову `foundation-<SHA>` у домашній папці — користувач помітив купу). Перед оновленням `serve` треба зупинити. Імпорт: `cd (Get-Item $HOME\skrynia-app\foundation-*).FullName; python -m skrynia --data "W:\Скриня" import "<папка>" --no-process` (поки сторінка працює — розбирає вона).
  Якщо змінювався розбір (сигнали) — перед `serve` додати `python -m skrynia --data "W:\Скриня" process --all --queue-only;`.
- Дані архіву: `W:\Скриня`. Тестові папки: `W:\Files_W\qweer – копія – копія` (у назві **коротке тире «–»**; у командах використовувати `(Get-Item "W:\Files_W\qweer ? копія ? копія").FullName`), `W:\Files_W\byLEUS`.
- **Прямого доступу до його ПК нема.** Усе запускає він. У пісочниці агента: Python 3.13 (+3.11 для перевірки синтаксису `py_compile`), Pillow, pypdf, docx/openpyxl/odfpy/reportlab, numpy, playwright. **Нема torch/open_clip і Ollama** — CLIP і модель зору тестуються підставними (`SKRYNIA_FAKE_CLIP=1`, фейковий сервер у `tests/test_vision.py`).
- Перед відповіддю — `python -m unittest discover -s tests` (needs scipy and scikit-learn), скрін сторінки playwright за потреби; пуш з `-c push.negotiate=true`.

## Залізо

- ПК: Windows, **GTX 1070 8 ГБ**, 16 ГБ RAM, драйвер 582.78. Python 3.11, Pillow, pypdf, torch (CPU) + open_clip (модель `xlm-roberta-base-ViT-B-32` вже скачана), Ollama з `qwen2.5vl:7b` і `qwen3:8b`.

## Що є в ядрі (детально — docs/core.md)

- Імпорт (копія за датою + SHA-256, повторний імпорт не перечитує), розбір у фоні сторінки (`serve` має виконавця черги; `/status` живий у шапці), журнал з часом розбору.
- Сигнали → мітки-ознаки; документи (TXT/HTML/RTF/DOCX/XLSX/PPTX/ODF/PDF/EML); «Вміст не розібрано» для решти.
- Possible duplicates are grouped for human review. Only an explicitly selected file can be moved to trash.
- Події й під-події без LLM (час × надійність дати, серії назв, камера, «тісна» папка, GPS, CLIP); назви «папка · 14 лютого 2020»; «Це не подія» запам'ятовується.
- CLIP: пошук за змістом (сильні / «менш схожі»), «схожі за виглядом», сигнал для подій.
- Твої мітки: поширення за подією й за виглядом, період, довіра (після ~8 позначок і рідких відмов ставиться сама), перевірка «не схожий на решту».
- `labelops.py`: об'єднання → **одна** мітка зі спільною назвою (без псевдонімів); подія + мітка → подія з твоєю назвою; система вгадує «подія чи мітка» (одна зйомка + подієве слово/назва папки); **вид мітки** (подія/людина/виріб/бренд/свій) змінюється будь-коли, → подія бере рамки з дат файлів; однакові назви й однойменні папки зливаються самі.
- Картка файлу: мітки групами (Подія, Мої мітки/за видом, Хто, Коли, Де, Вигляд, Звідки; згорнуті «У тексті», «Технічне»); «?» — стан мітки з причиною; «Поруч» розділами.
- «Невпевнено» групами за міткою з певними файлами для порівняння; кошик; видалення/зняття міток; виділення протягуванням і Shift.
- Чутливе (`secrets.py`): ключі/токени/паролі → маскування, моделям не передається.
- Модель зору (`vision.py`, Ollama): назви подій і описи фото з контекстом (мітки з видом і кількістю, подія, сусідні описи), мітки в тексті — посилання. **На справжній Ollama ще не перевірено.**

## Наступні завдання

**One branch (2026-12-12).** The Rust core (`rust/`, plan in `docs/rust-core.md`) is merged into
`docs/initial-design` and follows schema 11 (`docs/layers.md`). Rust never upgrades on open: `skrynia-rs --data FOLDER upgrade`
or the window's «Оновити архів» button brings an older archive (schema 8–10) to it after copying the database next to it.
Pull `docs/initial-design` before further work; new work goes into Rust (see `docs/decisions.md`).

**Before stage 7 (2026-12-12).** Schema 9 separates unconfirmed event proposals from applied
memberships and supports Obsidian-style aliases. Existing schema 8 archives upgrade on open.
Stop the previous server and worker before updating. The file parser has not changed.
See the latest entry in `docs/decisions.md` for legacy decisions and Markdown examples.

**Stage 6 implemented (2026-12-11).** «Знахідки» shows proposed series with separate visits,
dates, previews and counts. Giving one a name applies an ordinary UUID label. The worker refreshes
series automatically. The 7,010-file synthetic benchmark recovered all five café visits (90 files)
in a single proposal. The next check is on the personal archive. Stage 7 awaits a separate go-ahead.

**Before stage 6, duplicate review (2026-12-11):** The duplicate worker proposes matches only. Review individual frames under «Невпевнено». Earlier automatic trash entries can be filtered and restored under «Кошик».

**Before stage 6 (2026-12-11):** The home page now reviews labels and saved discoveries together.
See docs/plan-graphs-labels.md, "Before stage 6". Next on the real archive: inspect a small group and
a large group, check their membership and try naming a proposal.

**Label migration (2026-12-11):** `migrate-labels` prints numbered steps with timings and a heartbeat; the slow step was a view alias bug, fixed in schema 7 (`docs/decisions.md`, "Label migration: view alias fix"). The user runs the code from a git clone in `C:\code\foundation`: `cd C:\code\foundation; git pull; python -m skrynia --data "W:\Скриня" migrate-labels` (preview), then the same with `--apply`.

### Code review corrections before stage 6

The 13 findings from the December 9 review are recorded below with their current implementation.
The implementation of stage 6 is recorded in `docs/plan-graphs-labels.md`.

1. A failed fused regroup rolls back its changes and records an error in the worker journal.
2. Regrouping retains rejected memberships and preserves the identity of an emptied, reviewed event.
3. Wider labels inferred from a user mark carry archive attribution.
4. Label suggestions use learned evidence from the graphs. The worker has one event regrouping path.
5. Directed links represent broader labels. The file card and the label browser read these links.
6. Similar names and matching files can prompt a merge question. Merging requires a user action.
7. Browsable slices include «Час» and broader labels connected by user links. Ranking uses file membership and opens.
8. Rejected memberships remain recorded. Event dismissal contributes a vote weighted by group overlap, graph evidence and learned trust.
9. A new user vote starts with the prior of nine out of ten and uses available feedback for the label.
10. An answer records whether the user set or confirmed a mark, alongside the proposal and its confidence.
11. Schema 8 writes labels and memberships directly under their global UUIDs. New labels receive no integer ID.
    Shared labels can have a separate searchable name for each viewer. Personal labels have an owner-specific identity.
    Existing UUIDs, decisions and old numeric links survive the upgrade.
12. Large graph components undergo the chain check before becoming groups.
13. Use `python -m unittest discover -s tests` to run the complete suite, including fusion and folder regressions.

For an existing archive, stop the server and worker, pull this branch, then run
`python -m skrynia --data "W:\Скриня" migrate-labels` to preview on a disposable copy.
Repeat with `--apply` to keep a dated backup and upgrade the database in a transaction.
The schema 7 rehearsal used a synthetic archive of 80 files, 130 processing labels and 884 assignments.
All existing UUIDs and assignments survived. The user's archive still needs its own preview.

### Where we are
1. **The product is the fusion of many graphs** — read `docs/fusion-graph.md` first, then the END of
   `docs/decisions.md` (2026-12-08 evening and 2026-12-09: every decision of the last two days, in order).
2. **Working now on the user's archive (~4900 files):**
   - graphs (`skrynia/graphs.py`): time (same camera / other cameras / **camera unknown** / weak date),
     where it lay, same picture, GPS, colours, format, **вигляд (CLIP)** (levels calibrated by rarity among
     random pairs), **що це (CLIP)** (photo / screenshot / drawing / sketch / document by prompts in
     `clip.KINDS`, vectors in meta `clip_kinds`); votes learned by Splink-style EM (`fusion.learn`), kept
     **non-increasing with distance** (`Graph.monotone`, pool adjacent violators) — the user can switch that
     off on «Графи» to compare (`?mode=free`, meta `fusion_events_free`);
   - two levels: **parts** = fused groups without chains; **outings** = parts joined by the learned pause
     rhythm (`fusion.sessions`, mixture on log pauses); **«Події» are built from them**
     (`events.regroup_fused`: outing = event, parts = sub-events; user-named events kept as labels);
   - «Графи» (`/fusion`): outings with parts, page per part with "why together / why apart" tables
     (`fusion.explain`), ticks + bulk actions («☑ Вибрати», «☑ усі»);
   - background worker in its own low-priority process (`python -m skrynia worker`, started by serve),
     recounts no longer wait for the hours-long description queue; «⏸ Звільнити комп'ютер» in the header;
     `skrynia/cpu.py` (threads ≈ 90 %, below-normal priority); loading bar on long clicks;
   - «Папки» + «Забути цю папку» (`folders.py`), «🙈 Сховати файли звідусіль» on a label, «Що це: …» chip on
     the file card.
3. **Known weak spots (seen on his data):** the EM "together" class learns "belongs together" (same product
   folder over months), not "one outing" — hence "same camera, > week" still +1.0 and parts spanning months;
   the pause rhythm needs many outings (a 6-outing test archive does not join parts); vision descriptions
   were written with context and hallucinate (a screenshot described as "mother and daughter at a
   computer") — not used as a graph.

### Next tasks, in order (agreed with the user; he asked to only record the 3-level change for now)
1. ~~**Reorder the levels**~~ **CANCELLED 2026-12-09 evening** (decisions.md, "Answers to the documentation review", item 21: events come from all graphs together, time is one vote). Old text: (proposed 2026-12-08/09, user: "поки тільки записуй"): outings FIRST by time only
   (pause rhythm on clocks that know the moment) → parts INSIDE each outing by all graphs → **series**
   between outings (third question). Weak-dated files join an outing by folder / look when the graphs are
   sure, else stay alone. This removes month-long parts by construction.
2. **Series** (decisions.md 2026-12-09): automatic proposals linking outings; separate calendar graphs —
   time of day (circular, reliable clocks only), day of week, day of month, same date across years, month /
   season, year — voting ONLY in the series question. A series named by the user becomes his label.
3. **His labels as a layer that grows by itself** on the fused graphs; trust in him learned per kind of
   statement (he knows bags, not colour theory); whether his names are final is undecided.
   **Decided 2026-12-09 (decisions.md, last five entries):** labels vote through ONE graph «спільні мітки»
   (level = narrowest shared label, rarity adjustment); only his own and explicitly confirmed labels vote;
   his examples anchor a label's meaning; one network of typed links between labels (tree = its vertical
   slice for display, any depth underneath, strength fades per step); label page = tree block +
   selective «Може знадобитися». Not coded yet.
   **Also 2026-12-09:** his feedback on the old event mechanism (refills removed/emptied events with as many
   other files) + causes found + agreed reading of move / delete (decisions.md, last entries). Proposed fix
   (remove old `events.regroup` fallback, "no" tied to files and their versions, statements graph −1..+1)
   is NOT coded — he asked to wait.
   **Also 2026-12-09 (read ALL entries dated 2026-12-09 at the end of decisions.md before any label work):**
   proposed label-schema rework (awaiting his yes); merge / split / common-parent proposals (variants are
   never merged); Шрайк = Shrike by sound; a label without a model placed by files; only the narrowest label
   on a file, its chain on the card, "where you came from" highlighted; order by interest (fading traces
   counted in sessions, order changes between sessions, when sure, small steps); each user has his own tree
   of slices (byLEUS may move to his top only), Час is a slice; shared space = one entity, names per user,
   heavy work once per file; same person across archives (merge by import first, federation later, global
   ids now); one window over several archives (view joined, data not, admins decide); deletions are about a
   name / a file / an entity; individuals vs concepts; what survives a deleted name; roles of a person
   label (face model learns only from confirmed "depicted"). None of it is coded.
4. **Descriptions again, without context**, for photos AND screenshots (what it is, important document,
   receipt). Later document reading: Docling (library) + an OCR engine that knows Ukrainian (Tesseract `ukr`
   / EasyOCR); Granite Docling V2 rejected (no Ukrainian / Cyrillic, too heavy for the GTX 1070).
5. Camera = device, not model (EXIF body serial, file-number continuity, clock offsets).
6. Later: «learn which folders to trust» (copy folders of mixed content weigh little), background / thing /
   "person present" graphs, vector index when "k nearest by look" gets slow.

### What the user is doing
He looks at «Графи» with the order switch on / off and at the new «Події». Expect screenshots / saved pages
of parts with "why together / why apart" tables. Read them against the known weak spots above.

### How to work with this user (learned the hard way today)
- **Research first, then discuss with him, then code** for anything architectural. Do not "just try" weights or thresholds — he noticed and stopped it ("не переробляй наобум"). If a weight would be hand-set, say so and why (like `Picture.unseen`).
- Explain decisions **plainly and fully, not compressed**: what the problem is, with his own examples, what changes, what it costs. He reads everything and asks when it is cramped.
- Every decision of his goes into `docs/decisions.md` immediately (English), even before code.
- He thinks in principles: no absolute certainty anywhere (not even his own corrections, except names), many weak sources beat one strong, the program must be self-sufficient, groups must not jump, search must be instant.
- Give the one-line update command with the full SHA after every push that changes code.

Older notes (v4 before the real run):
The experiment (`/experiment`, `skrynia/patches.py`, history in `docs/self-organizing.md`) is the current focus. **v4 is pushed but NOT yet seen on real data** (~5300 files in the user's archive).

v4 in short (details: docs/self-organizing.md → "v4"):
- the snowball causes of "2 things / 20 things" removed (iterative `merge_indistinct`, single-patch containment + cluster absorption, frame-level b/w clustering, `_link_by_shoot` on copy dates, `split_loose` dropping members);
- per-frame work cached in `patches/_analysis_cache.npz`; all prototypes scored in one pass (v3 converted the whole archive per thing — most of the 200 s);
- **one evidence graph** (`evidence`, `shoots_from`, `merge_by_graph`): signals → LLR, shoots = HDBSCAN on 1 − P, cluster merges by alternation on the same graph. No per-signal rules left;
- page: every bg / thing / shoot is a link to its own page, «усі N» everywhere, file card block «Експеримент», step + % progress, «Як рахувалось» trace table.
- synthetic benchmark with known truth: `python -m tests.bench_patches [N] [old]` (env BENCH_NOISE, BENCH_GRAY, BENCH_WEAK).

Decided later the same day (read before coding, all in docs/self-organizing.md, sections after "v4"): living groups with stable ids and a bounded stop rule; merging labels is a check (sub-labels, missed third group); "event" → session + labels (proposal, user did not object); date candidates as evidence; **fusion of separate graphs is the architecture** (time per camera, GPS, look, background, thing, people, full path, folder, file name, metadata, camera settings, user decisions as a soft ~90% graph, voice/text stories), per-file view reliability (spoofed GPS/clock), EM-learned weights, blocking/candidate pairs for speed. Roadmap: commands in the search box, PowerToys Command Palette, Everything.

Next: the user runs «Перерахувати» and sends the trace table + screenshots. Check: which step makes the largest group jump; website sets with only a copy date (folder evidence ±1.5); two different bags shot strictly in turn glued by alternation; HDBSCAN on a dense n×n matrix needs ~n² × 12 bytes (fine to ~10k photos, then go sparse kNN). Then: user decisions as cannot-link / must-link edges (LLR ±∞), and names per cluster.

0a. **Cornerstone (user, 2026-12-08): self-organizing labels** — see `docs/self-organizing.md` (section «Revised plan»). **Current step: the experiment** (DINOv2 patch maps → places / things / sets on page `/experiment`, nothing else changes). Implemented (`patches.py`, `/experiment`). Next: the user installs `timm scikit-learn`, runs it on real photos and gives a verdict; then tune segmentation/merging on his data before any redesign. Stop tuning per-signal thresholds; hidden multi-view clusters (whole / background / subject), automatic granularity by stability and sibling distinctness, interpretation (place / product / shoot), cluster-level naming that contrasts siblings, preview page before switching.
0. ~~Дублікати одним списком, під-подія з назвою мітки й відкриття в контексті, своя дата, плитки без назв, закріплена шапка~~ — зроблено 2026-12-08 (коміт після `c0d4354`). **Чекає перевірки на даних користувача**: пороги серії (`dups.BURST_*`), ваги балу якості (`dups.score`), `CLEAR_MARGIN`.
   2026-12-08 (далі): мітки без «твоя/авто», × на кожній, «+ мітка» з підказками; мітка сама доставляється на решту зйомки з «Повернути» в журналі; модель зору — ключові кадри спершу й перевірка мови.
   Дрібні події одного дня (скрін: 2 серпня 2022, вироби по 2–3 кадри) → одна подія з під-подіями (`events._merge_days`, `DAY_GAP_H`, `DAY_CLIP` — калібрувати). Модель зору називає під-події (що саме знято).
   Пошук зайвих міток — зроблено (`labelops.review`, `part_pairs`, питання на «Невпевнено»).
   Далі: змістовні частини назв файлів → мітки (слово → мітка колекції).
1. **Результати моделі зору** в користувача (2026-12-08: на 1070 ~2000 описів ідуть кілька годин; тепер швидкість видно в шапці й журналі, кадр зменшено до 768 px — чекаємо нових цифр): швидкість на 1070, якість назв подій, чи тримається назв міток у дужках → правити промпти/кількість кадрів у `vision.py`.
2. **Серії «удар в удар»**: групи майже однакових кадрів (час + CLIP + різкість), запропонувати найкращий, решту — в кошик однією кнопкою.
3. **«Скасувати»** для імпорту й дій з мітками (журнал уже все має).
4. **Люди й обличчя** (InsightFace/ONNX на 1070): групи облич → «це Андрій»; ролі (фотограф зйомки, навіть якщо його нема на фото) — мітка виду «людина» + роль.
5. Документи: прев'ю першої сторінки (pypdfium2) + OCR (Tesseract укр) → і чутливе на скрінах.
6. Пошук: запит + переклад разом («50 years» = «50 років»); справжня морфологія замість відсікання закінчень.
7. Розповідь (story-probe → модуль) — коли користувач захоче (поки не хоче).
8. Далі: родина й Google-вхід, синхронізація з телефоном, мапа.

Ідеї в черзі — `docs/roadmap.md` → «Ідеї в черзі». Пороги, які варто калібрувати на його даних: `events.py` (LINK, WEAK, CLIP_*, SUB_*), `dups.py` (SIMILAR_MAX, CLIP_VERSION, BURST_*, CLEAR_MARGIN, ваги в `score`), `checks.py` (SUGGEST_MIN, TRUST_*), `clip.search_text` (2,5σ / 1,5σ).

## Принципи, важливі користувачу

- Система не питає — вирішує сама, сумнівне позначає «?»; людина теж помиляється («точно так» — 90%, перевіряється).
- Мінімум сутностей назовні; мітки — розумна кількість, групами; службове не показувати.
- Усе модулями; оригінали лише для читання; нічого не видаляється без кошика.
- Документацію оновлювати разом з кодом (`docs/decisions.md`). **Кожне рішення користувача — одразу в decisions.md**, навіть якщо код ще не написано (він уже раз розповідав про навмисні копії, і це загубилось у реалізації).
- Експерименти (`experiments/doc-probe/`) — історія; story-probe стане модулем «розповідь».
