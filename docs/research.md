# Наявні проєкти

Огляд станом на грудень 2026. Готового рішення, що робить усе, немає.

## Документи

- **Paperless-ngx** — сховище документів з OCR, тегами, кореспондентами. Основа для тесту.
- **paperless-gpt** — OCR через LLM/vision-LLM, автоназви й теги, вебінтерфейс ручної перевірки, працює з Ollama. https://github.com/icereed/paperless-gpt
- **Paperless-AI** — класифікація, теги, семантичний пошук і питання до документів (RAG), локальні моделі. https://github.com/clusterzx/paperless-ai
- **Paperless AIssist** — категорія, назва, теги, додаткові поля; рекомендує qwen3:8b локально.

## Фото

- **Immich** — найкращий self-hosted аналог Google Photos: CLIP-пошук (є мультимовні моделі), обличчя, OCR, мобільний застосунок, API. https://immich.app
- **LibrePhotos**, **HomeGallery** — альтернативи.

## Готові зв'язки

- **ia-local-casa** — Paperless + AIssist + Ollama + Open WebUI + ChromaDB + Immich як домашній набір. https://github.com/fwinchi/ia-local-casa

## Схожа ідея «все в одному»

- **Omnex** — локальний «шар пам'яті» для всіх типів файлів, заявлена федерація, AGPL. Молодий, перевірити зрілість.
- **Eclaire** — локальний асистент: задачі, нотатки, документи, фото, закладки, API. https://github.com/eclaire-labs/eclaire

## Ідейні попередники архітектури

- **Perkeep** (колишній Camlistore) — «Git для особистих даних»: адресація за вмістом, реплікація між вузлами. Майже не розвивається, але ідеї сховища — дуже близькі до наших. https://perkeep.org
- **git-annex** — облік, де лежать копії файлів на різних носіях (ідея для вузлів/томів).

## Чого немає ніде (наша частина)

Простори з різним складом родини, справи з сильними/слабкими зв'язками, скринька й дзеркала на телефонах, злиття метаданих копій, навчання на виправленнях, виселення, федерація між інстансами.

## Spaces, sharing and hiding (research 2026-12-09)

How other photo apps handle personal vs shared, whose labels others see, and hidden content.

- **Two places, switchable view.** Synology Photos: a Personal Space per user and a Shared Space with
  "view" / "manage" permissions. Apple iCloud Shared Photo Library: a photo given to the shared library *moves* out of
  the personal one; the view switches Personal / Shared / Both. Immich, Google Photos, Ente: shared albums plus
  "partner" sharing of a whole library (one-way; Google can filter by people or date; Ente's library sharing skips
  hidden albums).
- **Whose labels others see — the main source of complaints.** Google: face labels are private to each account,
  not shared with the photos (you cannot find yourself in someone's shared album). Apple: favourites, captions and
  keywords sync in the shared library, the People album does not (users re-enter hundreds of names). Immich:
  partner sharing excludes people and face data. Nextcloud: every tag has an access level — public (all see and
  set), restricted (all see, cannot set), invisible.
  → Our "heavy work once per file, names per user" avoids the complaints.
- **Hidden / private / NSFW.** Google Locked Folder: out of the grid, memories, search, albums. Immich Locked
  Folder behind a PIN; its users ask for a switchable private *mode* with search instead of a separate folder.
  PhotoPrism: a "private" flag hides photos from search, people, places, labels, automatic and shared albums; an
  NSFW model can set it automatically; a person can be Private / Hidden (name and face regions hidden from
  non-privileged accounts, pictures still visible). → matches "sensitive / NSFW as a property of a label" with
  global switches.
- **Export / links.** Apple's share sheet has a per-share "Location" switch (the copy goes without GPS); Immich
  links without metadata permission get no coordinates. → a "without GPS" switch on every export and link.
- **Storing permissions.** Google Zanzibar / OpenFGA: relationship-based access control — permissions derived from
  stored relations (file — in — space, space — member — user). The idea fits one relations table in our database;
  no separate server.

Sources: kb.synology.com (Synology Photos), support.apple.com (HT213248, 111758), docs.immich.app (sharing,
partner-sharing, locked-folder), support.google.com/photos (6128838, 7378858, 10694388), help.ente.io,
docs.photoprism.app (private, nsfw), docs.nextcloud.com (tagging), openfga.dev.

## Схожі за принципом: звичайна папка + мітки + будь-яка синхронізація (перевірено 2026-12-11)

Питання користувача: чи не будує він велосипед. Окремі шматки є, усього разом — ні.

- **TagSpaces** — найближчий за принципом: без бази, мітки й описи в назвах файлів або в бічних файлах у теці
  `.ts`, тож метадані їдуть разом з файлами; власної синхронізації нема, пропонують Syncthing чи Nextcloud.
  Немає ШІ-міток, подій, спільних і приватних міток, хранителів. https://docs.tagspaces.org/tutorials/using-tagspaces-collaboratively/
- **Mylio Photos** — найближчий за досвідом: пристрої синхронізуються напряму без хмари, ШІ-мітки й пошук
  рахуються локально, спільні альбоми за посиланням, керування пристроями родини віддалено. Закритий код, свій
  каталог. Безкоштовна версія + Mylio Photos+ за $9.99 на місяць або $99 на рік. https://www.slrlounge.com/mylio-photos-version-24/
- **Spacedrive v3** (березень 2026) — локальний індекс і пошук з ШІ поверх даних, що лишаються на місці; синхронізація
  між пристроями лише в планах; родинних просторів нема. https://spacedrive.com/blog/spacedrive-v3-launch
- **digiKam** — мітки й обличчя в XMP поруч із файлами, але один комп'ютер без синхронізації й спільних просторів.

Чим Скриня інша: тека як джерело правди з будь-яким синхронізатором, хранителі й мандрівники, спільні й приватні
мітки окремо по просторах, мітки, що вчаться на виправленнях, відкритий код. Mylio показує, що люди платять за
подібне близько $99 на рік; платні хмарний хранитель і обробка (spaces-and-devices.md, 1.15) — схожа модель.
