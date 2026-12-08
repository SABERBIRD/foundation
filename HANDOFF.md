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
- Перед відповіддю — `python -m unittest tests.test_core tests.test_clip tests.test_vision tests.test_labels tests.test_patches` (39 тестів: + `tests.test_patches`), скрін сторінки playwright за потреби; пуш з `-c push.negotiate=true`.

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

**START HERE (state at 2026-12-08 14:05, end of a long chat; last commit — `git log -1`).**
The experiment (`/experiment`, `skrynia/patches.py`, design + version history in `docs/self-organizing.md`) is the current focus. The user's archive now has ~5300 files (1835 had patch maps at the last real run).

User's verdict on real data so far:
- backgrounds: "relatively OK" except catch-alls (one background of 240/1800) and one place split by angle; shoot days look "very decent from far away";
- things: weak in v1/v2 (inverted subject rule, a "thing" of 1310/1835, people counted as things); v3 with black-and-white maps put the whole 2021-07-16 red owl-bag shoot into ONE model across 8 backgrounds — the desired behaviour;
- the boat trip is split into two "days" (2019-08-10 and 2020-01-05) with the same backgrounds and things, and some thumbnails look identical in both — either duplicates on disk or the same photos;
- the red bag on a box on a stone: only 2 frames found out of ~8 similar ones (user to check where the rest went: date / «Звідки» of a missing one);
- v3.2 (median bar, big-cluster split, no flicker) is pushed but NOT yet seen on real data.

Latest real run (journal, user, 14:11): 3627 photos → 192 backgrounds, **2 things** (!), 310 shoots, 224 s; the next run was still going after 250 s with 231 maps queued. "2 things" means a collapse — check whether this run was v3.2 or older, and debug on real data (log cluster sizes at each step: HDBSCAN → split_loose → merge_indistinct → prototype merge → b/w model merge → shoot links).

Experiment page gaps reported by the user (fix first, he cannot inspect results otherwise):
- shoots have no «усі N» expand (backgrounds and things have one), so a shoot of 62 photos shows only 10 and he thought sets were small;
- shoot / background / thing names are not links, and the file card shows no experiment background/thing — he cannot find where frames went (e.g. the red bag on the box: the 10-photo background vs the 62-photo shoot);
- progress is unclear: show which step is running and how far (maps done/queued, analysis step and %), not just seconds;
- analysis got slow on real data (224 s for 3627; synthetic 5300 was ~35 s) — profile on real data.

**The user's principle — the next step (do this instead of more rules):** no hand-written rules per signal (no "weak date joins strong date", no special time/GPS rules). One **evidence graph**: frames are nodes; every signal is a weighted edge — near-duplicate/same photo (strongest), whole-frame similarity, same background cluster, same thing/model, same folder, time proximity, GPS proximity. Groups (shoots, things, places) are **communities** of this graph (e.g. Leiden/Louvain or HDBSCAN on a graph distance), with automatic granularity (stability + sibling distinctness). Two groups that share members or many near-identical frames merge by themselves because the edges between them are dense — e.g. the two boat "days". Replace `_link_by_shoot`, the weak-day move and similar special cases in `patches.analyze` with this. Keep the user's constraints (× / "це різні" / "просто папка") as cannot-link edges.

Pending user questions (not answered yet): the junk plan (skip system/temp/shortcuts at import, hide icons/fonts/installers, receipts via OCR, «Можливо, хлам» page with one decision per group, dry-run preview before importing a whole PC — user was offered "points 1 and 5 first"). Vision model: still describing in the background (key frames first); quality concerns: Russian / mixed-language text (now checked and retried).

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
