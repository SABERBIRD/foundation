# Передача справ (стан на 2026-12-08, ранок)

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
- Перед відповіддю — `python -m unittest tests.test_core tests.test_clip tests.test_vision tests.test_labels tests.test_patches` (42 tests incl. `tests.test_patches`), скрін сторінки playwright за потреби; пуш з `-c push.negotiate=true`.

## Залізо

- ПК: Windows, **GTX 1070 8 ГБ**, 16 ГБ RAM, драйвер 582.78. Python 3.11, Pillow, pypdf, torch (CPU) + open_clip (модель `xlm-roberta-base-ViT-B-32` вже скачана), Ollama з `qwen2.5vl:7b` і `qwen3:8b`.

## Що є в ядрі (детально — docs/core.md)

- Імпорт (копія за датою + SHA-256, повторний імпорт не перечитує), розбір у фоні сторінки (`serve` має виконавця черги; `/status` живий у шапці), журнал з часом розбору.
- Сигнали → мітки-ознаки; документи (TXT/HTML/RTF/DOCX/XLSX/PPTX/ODF/PDF/EML); «Вміст не розібрано» для решти.
- Дублікати одним списком (копії, версії, серії «удар в удар»): лишається найбільший і найякісніший, решта одразу в кошик з переходом міток; майже рівні — вибір на «Невпевнено». Версії йдуть у подію оригіналу.
- Події й під-події без LLM (час × надійність дати, серії назв, камера, «тісна» папка, GPS, CLIP); назви «папка · 14 лютого 2020»; «Це не подія» запам'ятовується.
- CLIP: пошук за змістом (сильні / «менш схожі»), «схожі за виглядом», сигнал для подій.
- Твої мітки: поширення за подією й за виглядом, період, довіра (після ~8 позначок і рідких відмов ставиться сама), перевірка «не схожий на решту».
- `labelops.py`: об'єднання → **одна** мітка зі спільною назвою (без псевдонімів); подія + мітка → подія з твоєю назвою; система вгадує «подія чи мітка» (одна зйомка + подієве слово/назва папки); **вид мітки** (подія/людина/виріб/бренд/свій) змінюється будь-коли, → подія бере рамки з дат файлів; однакові назви й однойменні папки зливаються самі.
- Картка файлу: мітки групами (Подія, Мої мітки/за видом, Хто, Коли, Де, Вигляд, Звідки; згорнуті «У тексті», «Технічне»); «?» — стан мітки з причиною; «Поруч» розділами.
- «Невпевнено» групами за міткою з певними файлами для порівняння; кошик; видалення/зняття міток; виділення протягуванням і Shift.
- Чутливе (`secrets.py`): ключі/токени/паролі → маскування, моделям не передається.
- Модель зору (`vision.py`, Ollama): назви подій і описи фото з контекстом (мітки з видом і кількістю, подія, сусідні описи), мітки в тексті — посилання. **На справжній Ollama ще не перевірено.**

## Наступні завдання

**START HERE (state at 2026-12-08 19:45; last commit — `git log -1`). A new chat continues from here.**

### Where we are
1. **The v4 experiment (`/experiment`, `patches.py`) is frozen** after its real run (4617 photos): one "shoot" of 1205 saved pictures, one "thing" of exactly the 5 % cap, one bag split into 11+ things by place. The user does not want it tuned further. Kept from it: `patches.strict_groups` / `split_chains` (grouping without chains, tests) and benchmark traps. Numbers: docs/self-organizing.md → "v4 on real data".
2. **The product direction is the fusion of many graphs** — read `docs/fusion-graph.md` first (the user's requirements in his words, research with sources, design, what is implemented, what failed and why).
3. **Implemented this evening** (not yet seen on the user's archive): `skrynia/facts.py` (tier 1–2 facts per file), `skrynia/graphs.py` (time, where it lay, same picture, GPS, colours, format; candidate pairs per blocking rule), `skrynia/fusion.py` (Fellegi–Sunter votes capped at ±6.9, weights learned by Splink-style EM sessions, events without chains, comparison with old events), page **«Графи» (`/fusion`)** — a check page, the old «Події» are unchanged. Synthetic check: `python -m tests.bench_fusion [events]` (precision 0.996, recall 0.81, 27k files in 6 s); tests `tests.test_fusion`.
4. **The label tree** (`skrynia/tree.py`): one mechanism (a group = a label with children), fixed wide branches Події, Люди, Тварини, Речі, Місця, Вигляд, Вміст, Проєкти, Інше, Метадані (service, not deletable); shown on «Мітки» and the file card. The database still keeps the old label types — merging them is a later step.

### Update 2026-12-08 20:30
The user ran «Графи» (5028 files; his verdict and the vote table: docs/fusion-graph.md → "First run",
docs/decisions.md → "Open, not decided"). Added: event page with all files and "why together / why apart"
(`fusion.explain`), orientation as shown (`images.analyze`). Next: his "why apart" screenshots of a split
shoot (the jubilee) → research the inverted votes (sessions / which pairs teach which graph), then the
checkboxes task below.

Later (20:45): unknown camera ≠ different cameras (the real cause of split shoots); graph «вигляд» (CLIP).
Descriptions as a graph postponed — they were written with context (decisions.md). Waiting for his run.
21:10: two levels on «Графи» (outings by learned pause rhythm over the fused parts), «Забути цю папку»
(`folders.py`, `/folder`), hide a label's files everywhere, user label «Таня» no longer swallowed by the
folder's event. All in decisions.md (end). Waiting for his run: check the longest outings (chaining risk).

22:20: user decisions recorded (trust learned per kind of statement, name finality undecided, old events
retired, kind graph, screenshots described too, free-the-computer button). Implemented: ticks on «Графи»,
pause button, monotone votes, «що це» graph, «Події» from fused graphs (`events.regroup_fused`). Next:
his labels as a layer that grows by itself (decisions.md), context-free descriptions incl. screenshots,
per-domain trust.

### What the user was doing before
He installs commit `aafe059…` (or later) and opens «Графи» on his ~5300 files; he will send screenshots: the top (summary + comparison), the votes table, a few events (especially wrong ones). **Read them against docs/fusion-graph.md → "Implemented".** Things to check: are weak-dated website sets split per folder; does the dump folder of saved pictures stay apart; do messenger copies join their originals; are two phones of one family event one event; which votes look absurd (that is a learning problem, not a reason to hand-set a weight).

### Next tasks, in order
1. **Checkboxes everywhere** (decisions.md, 2026-12-08 "Select many files anywhere"): every list of files (file card «Поруч», similar, duplicates, events, search, label pages, «Графи») — select several and act (add / remove label, trash). Hidden by default; one visible button «Вибрати» in the always-visible bottom panel turns them on.
2. Fix what the user's «Графи» screenshots show.
3. **Camera = device, not model** (decisions.md): EXIF body serial, else model + continuity of file numbers; clock offsets between devices from matching frames.
4. Parts inside an event by the event's own pause rhythm (the old sub-events, which the user liked); stable group ids (overlap matching); incremental placement of new files; then «Події» switch to the fused graph (events = labels under the branch «Події»).
5. Tier-3 graphs (CLIP look, background, thing, "person present" — one graph for presence, identity decided afterwards), more questions (same thing / place), the user layer (statements are weighed votes with learned per-user trust; renaming is final), a vector index (hnswlib / SQLite extension) when candidate pairs need "k nearest by look".
6. Ideas recorded: VL-JEPA as a voter / judge with context (docs/fusion-graph.md); the archive moving labels between branches by usage (background → service).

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
