# Етапи

| # | Етап | Суть |
|---|---|---|
| 0 | **Перевірка гіпотези** | `experiments/doc-probe`: Ollama + один скрипт, 20–50 своїх документів → HTML-звіт. Чи розуміє локальна модель українські документи і скільки секунд на файл |
| 0a | **story-probe** | Розповідь користувача → історія + оновлена розмітка файлів. З файлами-відволікачами (див. нижче) |
| 0b | **Свій розбирач (CLI)** | `skrynia process` → JSON + HTML-звіт, виправлення й навчання на них. Або шар поверх Paperless — вирішити після етапу 0 |
| 1 | Ядро | Сховище (вузли, томи, хеші), БД, імпорт папки, дедуп, прев'ю; **фото + документи (PDF, TXT, MD, HTML, DOCX, ODT, RTF, CSV, XLSX, EML)**; сигнали як мітки; групування в події; проста вебсторінка; вхід через Google (поки лише я). Відео — пізніше |
| 2 | Пошук | CLIP + OCR + текстові ембединги, одне поле пошуку, фільтри, пошук у кошику |
| 3 | Документи | Вхідні, розпізнавання, поля через LLM, автоназви, стиснення за згодою, черга «не впевнений» |
| 4 | Родина | Простори, ролі, список запитів, журнал змін і відкат, Cloudflare Tunnel |
| 5 | Фото по-дорослому | Обличчя, місця, події/добірки, згортання серій, RANSAC (сцени, годинники, GPS) |
| 6 | Справи й нотатки | Сильні/слабкі зв'язки, markdown-нотатки з вбудовуваннями |
| 7 | Імпорт | Google Takeout (склеювання JSON), Telegram, автозавантаження з телефонів |
| 8 | Синхронізація | Скринька / дзеркала / Obsidian через Syncthing |
| 9 | Кілька вузлів | Другий диск, сервер родича, реплікація |
| 10 | Федерація | Обмін між інстансами |
| 11 | Скіл встановлення | Агент діагностує ПК однією командою, розпитує, підбирає моделі, ставить усе й відкриває сторінку «Що далі» — див. install-skill.md |

## Експеримент story-probe

Мета: перевірити, чи локальні моделі на 1070 перетворюють розповідь на історію і **відрізняють своє від чужого**.

Структура тестової папки:
```
Тест-історія/
  розповідь.txt        (або розповідь.m4a / .ogg — голосове)
  так/                 файли, що стосуються розповіді
  ні/                  файли-відволікачі, що не стосуються
```
- Модель **не бачить** назв папок «так/ні» і шляхів — лише описи файлів і дати. Підпапки потрібні тільки скрипту, щоб порахувати точність.
- Результат: `історія.md` (нотатка), HTML-звіт: для кожного файлу — «модель віднесла / не віднесла», пояснення, нова назва; зверху — скільки правильно (влучання, пропуски, хибні приєднання).
- Варіанти прогону: та сама папка з різними розповідями, щоб побачити стабільність.
- Голос: спершу текст; Whisper — окремим кроком (перевірити роботу на Pascal).

## Залізо (поточне)

- ПК: Windows (згодом Linux), **GTX 1070 8 ГБ**, драйвер 582.78 (2026-12), CUDA 12.7.
- Обмеження Pascal: немає тензорних ядер, повільний FP16 → лише GGUF-рушії (Ollama/llama.cpp), не vLLM.
- CUDA 13 і нові збірки PyTorch Pascal не підтримують →
  - Ollama/llama.cpp — збірки під CUDA 12 (запасний варіант — Vulkan);
  - PyTorch ≤ 2.14 зі збіркою cu126;
  - **версії фіксуються в Docker**, не оновлюються наосліп.
- Драйвер можна оновити до гілки 580 (остання з підтримкою Pascal) — нових можливостей не дасть.
- Для окремого сервера закласти карту Turing+ з 12+ ГБ.

## Ідеї в черзі (від користувача)

- **Прибирання серій «удар в удар»**: кадри з різницею в пів секунди — показати групу, запропонувати найкращий, решту — в кошик (за згодою). Не лише точні копії.
- Назви подій моделлю (vision/LLM) за вмістом: «фотосесія сумки Вуді».
- Події вкладаються в більші й навпаки (під-подія ↔ подія) — ручне злиття/розділення.
- **PowerToys Command Palette extension** (user, 2026-12-08): the web page is the shell for people who browse; whoever works on the PC gets Скриня in the Command Palette (Win+Alt+Space): search by label / text / "схожі", open the original or its folder, add a label, the commands from the search box. Extensions are C# (WinRT API `Microsoft.CommandPalette.Extensions`, template via the palette's "Create a new extension" command, distributed via WinGet / Store). Ours would be a thin client of the local HTTP API of `serve` (`/search?…&format=json` etc. — to be added), so no logic is duplicated. Command Palette is still in preview; its API may change.
- **Everything (voidtools)** (user, 2026-12-08): free for personal and commercial use (the paid site license is only for running an Everything *Server* for a business); the SDK talks to a running Everything over local IPC (Python via ctypes, or its `es.exe` CLI). What it can give us: (1) the import "dry-run" of a whole PC in seconds — every photo/document on all disks by type, size and date, without walking folders ourselves (junk plan point 5); (2) finding the original on disk again when the user moved it (by name + size), so «Відкрити в папці» keeps working; (3) watching for new files. It is optional: Windows only and needs Everything running; without it we walk folders as now. Its index knows only names/paths/sizes/dates — never content, so it does not replace our search.
- **Deliberate near-identical series → "make a GIF"** (user, 2026-12-08): not every set of near-identical frames is junk. Examples: a burst held to catch a moment; 20–50 selfies in almost the same pose taken one by one over 30–60 minutes (changing something between shots) to make a GIF later. Time alone does not tell intent (a burst is seconds, the selfie set took an hour). So for a series group offer three choices instead of silently trashing: keep the best one (rest to trash, as today), keep all, or **«Зліпити в гіфку»** (animated GIF/WebP/short video, frame order by time). Open question — originals after making the animation: the animation is lossy, the originals cannot be recovered from it; keeping both costs space (one animation is smaller than its frames, but an archive of bursts would grow a lot). Options to decide later: keep originals hidden but present (fine while such sets are rare — the current archive has ~2); move originals to the trash with the normal "oldest first when space runs out" rule; keep the animation in a lossless/near-lossless format (animated WebP / short video at high quality) so most of the value survives; ask per set. Every choice is a journal entry with «Повернути». Until decided: never auto-trash a series that spans more than a few minutes — put it on «Невпевнено» with these choices.
- **Commands in the search box ("ask / tell about my files")** (user, 2026-12-08): the same field at the top takes questions ("скільки фото з тегом Вуді") and orders ("візьми тег Вуді і видали половину фоток", "видали весь тег", "зніми мітку з цих"). Design: a phrase → a small JSON action {action: trash / restore / unlabel / label / merge, target: label / event / experiment group / search query, amount: all / half / N / the worse ones} — first by simple Ukrainian patterns, then by the local text model (qwen3:8b via Ollama) for free phrasing. Nothing runs at once: a preview page shows exactly which files and why («ці 214 з 428 — у кошик»), one button «Виконати», and the action is one journal entry with «Повернути». "Delete" always means the trash. "Half" must be explained (which half: the worse duplicates/series first, else every second frame by time) — the user decides once, the choice is remembered.

## Наступний крок

- ✅ **Етап 1, перший шматок — зроблено** (docs/core.md): імпорт, хеші, дедуп, прев'ю, БД, сигнали-мітки для фото, документів і будь-яких файлів, події без LLM, вебсторінка з «Невпевнено», «Вміст не розібрано», пошуком за текстом і ручним «залізобетоном». **Далі:** прогін на папці-звалці (~300 фото з флешок) → CLIP-пошук і CLIP як сигнал схожості для подій → прев'ю/OCR документів → «скасувати імпорт».
- Початковий план шматка: імпорт папки (хеші, дублікати, прев'ю, БД) → сигнали як мітки для фото й документів (дати, шаблон назви, GPS, гама, CLIP, текст і метадані документів, ідентифікатори з тексту) → групування в події за сигналами → вебсторінка: події, мітки, «Невпевнено», CLIP-пошук і пошук за текстом, ручна мітка «залізобетон». Перший тест — папка-звалка зі старих флешок.
- story-probe → згодом модуль «розповідь» поверх ядра.

## Що зроблено раніше

- Етап 0: `experiments/doc-probe` — перший прогін зроблено, висновки в processing.md.
- Етап 0a: `story-probe` — написати скрипт.
