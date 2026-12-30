# Журнал рішень

## Прийнято (2026-12-07)

- Свій проєкт (не Immich/Nextcloud як є), але спершу тест готових інструментів.
- Self-hosted, відкритий код, кожна родина — свій інстанс; монетизація не планується.
- Старт на домашньому ПК (Windows), переїзд на Linux-сервер/NAS; Docker Compose.
- Оригінали лише для читання; фізично — за датою (по місяцях), файли ніколи не переміщуються.
- ID файлу = хеш вмісту; дублікати — хеш файлу / пікселів / перцептивний / RANSAC.
- Злиття метаданих копій у БД; конфлікти — правила пріоритету, далі черга рішень; об'єднаний файл лише при експорті.
- SQLite + sqlite-vec на старті, шар доступу для переходу на Postgres.
- Provenance для кожного поля; виправлення користувача не перезаписуються.
- Єдина модель міток (тег/фасет, колекція, розумна папка, простір); простори з окремим захистом.
- Простори замість «особисте/спільне»; файл у кількох просторах без копій; без вкладених просторів.
- «Чутливе» замість «приховане».
- Ролі: адмін (≥2), учасник, тільки перегляд.
- Вхід через Google OAuth у застосунку; відкрита сторінка + список запитів з полем «Хто ти?». *(Superseded 2026-12-11 evening: Google sign-in is not part of Скриня itself; it needs our own server and comes only with the paid services (cloud keeper, relay). Скриня pairs devices by QR code or words — see "Trash, roles and Скриня versions (2026-12-11, evening)".)*
- Видалення зі спільного: автор — протягом року; потім лише адмін. «Зберегти собі» тримає файл.
- Без «мені не треба» й дизлайків; ранжування за неявними сигналами.
- Кошик, поки є місце; мінімум 30 днів; пошук у кошику. *(Superseded 2026-12-11 evening: no minimum, the trash timer is the user's own setting with any number of days — see "Trash, roles and Скриня versions (2026-12-11, evening)".)*
- Журнал змін, відкат дій користувача, запобіжник масового видалення.
- Виселення: особисте 90 днів + експорт; внески у спільне лишаються; копії спільного можна забрати.
- Механізм автоматичного прибирання — відкладено.
- Квоти — відкладено; обсяг кожного показується.
- Формати v1: JPG, PNG, PDF, звичайне відео.
- Стиснення документів — по кожному файлу, за згодою, 30 днів на роздуми. *(2026-12-25: мовчання — не згода, див. processing.md.)*
- Дельта-стиснення серій — відхилено; JPEG XL без втрат — так.
- Ручна еталонна розмітка — ні; розбирач розмічає сам, навчання на виправленнях.
- Синхронізація: скринька / дзеркало / двостороння; Syncthing як перший транспорт. *(Superseded 2026-12-11 for transport: device-to-device transfer is built into Скриня; Syncthing stays optional for the user — see "Spaces and devices (2026-12-11)". The folder types are an open question in docs/spaces-and-devices.md, section 4.)*
- Obsidian: нотатки не редагуються автоматично; картки файлів окремою папкою; видалене → `_прибрано/`.
- Модульний комбайн: ядро + модулі, внутрішній API = зовнішній.
- Усі 4 застосування RANSAC — до плану.
- Багатовузлове сховище закладається в модель з першого дня.
- Розповідь користувача (голос/текст) — головне джерело контексту; з неї — нотатка-історія + оновлена розмітка файлів, двосторонні зв'язки.
- ~~Історія = справа = подія (одна сутність).~~ *(Замінено 2026-12-08: назовні все — «мітка» з видом; подія — одна зйомка/день, проєкт на кшталт «WAR» — твоя мітка виду «проєкт».)*
- ~~Довідник сутностей (люди, персонажі, вироби, тату, авто, проєкти) з псевдонімами.~~ *(Замінено 2026-12-08: «довідник» — це вид мітки (людина, виріб…); об'єднання дає одну мітку, без псевдонімів.)*
- «Можливо, сюди ж?» — система пропонує кандидатів до історії; мовчки нічого не додає.
- Імена з файлів: явні дії «я/знайомий», «чужий», «помилка» замість видалення.
- Двоетапний розбір: CLIP-класифікація → шаблон під тип.
- Дата файлу — кодом (EXIF / назва / дата зміни), не моделлю; самооцінку впевненості моделі не використовувати.
- Сфери редагуються користувачем (теги групи «Сфера»).
- Усе — модулі (користувачі/простори, способи додавання, перегляду, кожна ШІ-модель); вимкнений модуль не змінює модель даних.
- Режим без ШІ — повноцінний; проміжний — лише CLIP.
- Папка-скринька: автостворення, затримка перед очищенням, «скасувати імпорт» одним кліком.

## Прийнято (2026-12-08, ядро — перший шматок)

- Ядро — чистий Python + SQLite (FTS5) + Pillow; pypdf необов'язковий. Запуск однією командою на Windows без Docker; Docker Compose — пізніше, коли з'являться ШІ-модулі.
- ID файлу — SHA-256 (у стандартній бібліотеці; BLAKE3 потребував би встановлення). Хеш рахується під час копіювання — один прохід.
- Імпорт **копіює** файли в «Оригінали/РРРР/ММ/», джерело не змінюється; архівна копія — лише для читання.
- Дата зміни файлу ігнорується для папок, де ≥80% файлів змінені за 2 хв (це дата копіювання, не зйомки).
- Сигнали — мітки-фасети з батьком (Рік › 2024, Камера › …), джерело `signal`; їхня «впевненість» = вага сигналу, а не сумнів. «Невпевнено» ставиться лише висновкам (події, конфлікт дат), з причиною.
- Події — бал зв'язку пар за часом × надійність дати + камера + «тісна» папка + GPS + номери поспіль; компоненти зв'язності; повторне групування приєднує до наявних подій. Деталі — docs/core.md.
- Підтвердження події = вона знову зібралась так само після появи нових файлів поруч у часі; 3 підтвердження знімають «Невпевнено». (Тимчасове правило, поки нема незалежних моделей — CLIP тощо.) *(Superseded 2026-12-09 evening: "confirmed" now means the user's explicit yes; agreement of reruns only raises the archive's own confidence — see "Answers to the documentation review (2026-12-09 evening)".)*
- Схожі зображення — dHash ≤ 6/64 біт; майже однотонні (скріни, слайди) не порівнюються перцептивно.
- Вебсторінка — стандартна бібліотека, лише 127.0.0.1.
- Питання до архіву можна ставити з опорою (виділені файли/мітки); система дошукує схоже кодом (подія, ідентифікатори, дати, CLIP, ембединги), модель відповідає з посиланнями; опора й дошукане показуються окремо (processing.md → «Питання з опорою»).
- Відповідь на питання — markdown з фронтматтером (питання, модель, опора, джерела з хешами, мітки) і `![[…]]` на файли архіву. Збережена відповідь — файл архіву, але не першоджерело: при повторному використанні вага на її джерелах; з новими пов'язаними файлами вона позначається «Може бути застарілою».
- Під-події (2026-12-08, після першого прогону): велика подія ріжеться за паузами між кадрами; згодом — і за виглядом (CLIP), щоб «модель + сумка» були окремими частинами.
- Серія назв з надійними датами за роки — не подія. Об'єднати такі файли — вручну, міткою-сутністю (тип `entity`). *(Superseded 2026-12-09 evening: no label types; such a series is an ordinary label — see "Answers to the documentation review (2026-12-09 evening)".)*
- Колір: окрім основних — акцентні кольори (насичені, від 3% кадру).
- Картка файлу: одна мітка — один рядок; своє «залізобетон» можна зняти.
- **Назовні — лише «мітка»** (2026-12-08): користувач не розрізняє тег/сутність/подію/фасет. В інтерфейсі два види: **твоя** (поставив або перейменував сам) і **авто** (система), різні за кольором. Типи всередині лишаються (подія потрібна групуванню, ознаки — сигналам); тип ручної мітки система згодом виводить сама (напр. мітка, що охоплює роки, поводиться як сутність). *(Superseded 2026-12-09 evening: no «твоя / авто» in the UI (entry «Мітки — без «твоя/авто»»); inside, set / confirmed / proposal differ — see "Answers to the documentation review (2026-12-09 evening)".)*
- Сторінка (`serve`) має фоновий виконавець черги: сайт працює, поки йде розбір; задачі забираються атомарно, тож кілька процесів можуть працювати разом. Кожен файл комітиться окремо.
- **«Точно так» — не 100%** (2026-12-08): люди теж помиляються (зайвий файл у виділенні, забутий сусідній, рішення «на емоціях»). Мітка користувача має найвищу вагу (0,9), автоматика її не перезаписує, але перевірка за виглядом ставить «Невпевнено» на позначене-але-не-схоже й пропонує схоже-але-непозначене. Своє рішення можна зняти. Відсотки користувачу не показуються — лише мітки й «?». *(Superseded 2026-12-09 evening: 0.9 is not fixed: starting trust as pseudo-counts, then learned per area (item 6) — see "Answers to the documentation review (2026-12-09 evening)".)* *(Superseded 2026-12-14 and 2026-12-24: what he says is the base and is not weighed or outvoted — see «His labels first» and [layers.md](layers.md).)*
- **Копії бувають навмисні**: вміст — один, місця — всі (origins); картка показує історію місць; експорт у папки повертає файл у кожне місце. Піксельні копії й версії — групи з «оригіналом».
- CLIP — модуль ядра: пошук за змістом, «схожі», сигнал для подій і під-подій, перевірка ручних міток. Пороги початкові, калібруються на реальних фото.
- Після CLIP-прогону (2026-12-08):
  - **«Невпевнено» — стан мітки, а не окрема мітка**: на картці файлу «?» стоїть біля тієї мітки (події), щодо якої сумнів, з причиною; ✓/✗ стосуються її. Сторінка «Невпевнено» групує файли за міткою й показує поруч певні файли для порівняння + «усі належать / жоден».
  - **Подія** = файли, зняті разом (одна зйомка чи день); окремим блоком угорі картки. Назва — спершу ЩО (папка), потім КОЛИ людською мовою («Вуді · 14 лютого 2020»); справжню назву («фотосесія сумки Вуді») згодом дасть модель/розповідь. Подія — щонайменше два РІЗНІ знімки (дві копії однієї картинки — не подія).
  - **Версії** (оброблена для сайту, стиснута) потрапляють і в подію свого оригіналу. Версія = dHash ≤ 5, ті самі пропорції, CLIP ≥ 0,92 — щоб різні кадри однієї зйомки на тому самому фоні не злипались у «версії».
  - **Одна мітка дати** («Дата › 2014-12») замість Рік/Місяць/Джерело дати; точна дата й звідки вона — у даних файлу.
  - «Звідки» — службові мітки на картці (історія файлу, не знімаються).
  - Оригінал відкривається в тій самій вкладці. Кожен розбір пише в журнал, скільки файлів і скільки секунд.
- **Подія ≠ проєкт** (2026-12-08): подія — автоматична (одна зйомка/день). Великі речі на кшталт «WAR» (купа зйомок + відібрані й оброблені файли для магазину) — **твоя мітка**: кнопка «Зробити своєю міткою» на папці чи події. Твоя мітка поширюється сама як пропозиція «можливо, теж»: (а) за подією — якщо більшість файлів зйомки вже з міткою, решта зйомки (напр. з архіву чату з фотографом, доданого пізніше) пропонується; (б) за виглядом (CLIP) — та сама сумка, сфотографована завтра. **Період** мітки (з … по …) зупиняє поширення поза ним: «WAR скінчився». *(Superseded 2026-12-14: «Період» is gone, see "His answers of 2026-12-14".)*
- Виділення файлів: ліва верхня частина плитки; протягування виділяє/знімає підряд (мишею й пальцем); Shift — діапазон. Статус «⏳» у шапці оновлюється сам.
- **Довіра до пропозицій росте** (2026-12-08): кожне «належить/ні» на пропозиції рахується; мітка з ≥ 8 твоїми позначками, ≥ 5 розглянутими пропозиціями й ≤ 10% відхилених ставиться сама, без «?». Кілька відхилень — довіра падає, знову з «?». Файли, дуже схожі на відхилені (CLIP ≥ 0,92), не пропонуються. *(Superseded 2026-12-09 evening: no hand-set 8 / 5 / 10 % trust rule; confidence spreads to neighbours (items 6–8) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Об'єднання міток**: «HML» = «Андрій» — файли переходять до цільової, ~~стара назва стає псевдонімом (вписав «HML» — потрапило в «Андрій»)~~ *(псевдоніми скасовано — див. «Перегляд міток» нижче)*. Автоматичну мітку (папку) об'єднання не видаляє.
- **Чутливе (ключі, токени, паролі, 2FA)**: шукається в тексті документів; файл — «Чутливе», текст замаскований до натискання, без підказок у пошуку, **ніколи не передається моделям ШІ**, у спільне/експорт — лише явною дією. «Схоже, але не те» — теж «Чутливе», з «?» (безпечніше перестрахуватись). Скріни з кодами — після OCR.
- **Модель зору — з контекстом архіву**: назва події з 3 кадрів + папок + твоїх міток у зйомці; опис фото — з його міток (з кількістю файлів), події, описів сусідніх кадрів. Назви міток у тексті → посилання на мітку. Твоє перейменування події модель не чіпає. Лише у фоні сторінки, найнижчий пріоритет.
- **Кошик**: файл зникає з подій, міток, пошуку; лишається на диску; відновлення одним натиском; остаточне видалення — лише коли забракне місця, найстаріші першими (ще не реалізовано, місця досить).
- **Видалення міток**: свою мітку — «Видалити мітку» (з усіх файлів, файли лишаються); автоматичну подію — «Це не подія» (набір запам'ятовується, перетин ≥ 70% більше не збирається); з виділених файлів — «− зняти мітку» (просто прибрати, не «точно ні»). Ознаки (папка, камера) не видаляються — це зчитане з файлу. Журнал зберігає, з яких файлів знято (для відкату). *(Superseded 2026-12-09 evening: removal and label deletion are weighed votes, not hard rules; no «Це не подія» (no event type) — see "Answers to the documentation review (2026-12-09 evening)".)*
- ~~**Подія, об'єднана з міткою, перестає бути подією**~~ *(скасовано — тепер подія + мітка → подія з твоєю назвою, див. «Перегляд міток» нижче)*. Назва мітки може містити «/» («Енн/Вуді»), але не шлях до файлу.
- **Перегляд міток (2026-12-08, заміняє рішення про псевдоніми й «подія зникає при об'єднанні»):** *(Superseded 2026-12-09 evening: merges are proposals with a name choice; no event type (items 3, 10) — see "Answers to the documentation review (2026-12-09 evening)".)*
  - Об'єднання → **одна** мітка зі спільною назвою («Мій кіт» + «Вася» → «Мій кіт Вася»; твоя назва важливіша за автоматичну), старі видаляються, псевдонімів нема. Пошук угорі шукає за будь-яким словом назви мітки (з грубим відсіканням закінчень: «тумбочка» → «тумбочки»).
  - Подія + мітка → **подія з твоєю назвою** (зйомка, «Поруч», під-події лишаються). Подія + подія → одна подія.
  - **Подія чи мітка — система вгадує сама:** твоя мітка на одній зйомці (дати в межах 3 днів), що збігається з подією (≥ 80%), з «подієвим» словом у назві (ювілей, весілля, поїздка, фотосесія…) або з назвою папки цих файлів → стає назвою події. Мітка-людина («Тетяна») на всіх фото весілля лишається міткою. Перемкнути вручну: «📅 Це подія» / «🏷 Зробити звичайною міткою». *(Superseded 2026-12-09 evening: there is no event / label distinction any more (item 3) — see "Answers to the documentation review (2026-12-09 evening)".)*
  - Папка з тією самою назвою («Ювілей+50+років») → файли автоматично отримують мітку. *(Superseded 2026-12-09 evening: a same-named folder gives only a low-weight proposal (item 10) — see "Answers to the documentation review (2026-12-09 evening)".)*
  - **Мітки групами**: Подія, Мої мітки, Хто, Коли, Де, Вигляд, Звідки; «У тексті» й «Технічне» згорнуто; службові (Невпевнено, Чутливе…) — не мітки, а стани. Тип «подія» назовні — просто група.
- **Повернута — версія, а не копія** (2026-12-08): «ті самі пікселі» рахуються з урахуванням повороту з EXIF. Файли з однаковими пікселями, але різним поворотом (IMG_09 і Dragon_121) — версії одна одної, а не копії.
- **Сусідній кадр — не версія** (2026-12-08): DSC_0277 і DSC_0278 (та сама камера, секунда різниці) виглядають майже однаково, але це різні знімки. Версія — це той самий знімок після обробки: його видно за тим самим часом з EXIF (до секунди, з частками, якщо є), навіть коли обрізання змінило dHash. Сусідні кадри — майбутні «серії удар в удар», не версії.
- **Вид мітки змінюється будь-коли** («Що це»: мітка, подія, людина, тварина, виріб, бренд, місце, проєкт, документ або свій). На картці файлу твої мітки групуються за видом (Люди, Вироби, Бренди…). → «подія»: мітка стає подією з **приблизними рамками з дат своїх файлів** (твої власні рамки не перезаписуються). Подія → інший вид: звичайна мітка. Сам по собі період подією не робить (у «WAR» є період, але це проєкт). Вид мітки підказується моделі зору: «[Андрій] (людина)». *(Superseded 2026-12-09 evening: no kinds of labels at all (item 3) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Дублікати — один список, лишається найбільший** (2026-12-08, слова користувача): ті самі пікселі, версії (обрізана, оброблена, зменшена) і серія «удар в удар» (сусідні кадри тієї самої зйомки) — **одна** група, не кілька пар. Зберігається найбільший і найякісніший файл (пікселі → різкість → розмір файлу), а не найкрасивіше обрізаний: обрізати, зменшити, стиснути архів зможе сам. Решта — **одразу в кошик** (з причиною, відновлюється). Місця й мітки файлів з кошика переходять на збережений.
- **Навмисні копії в кількох сетах** (2026-12-08): та сама фотка в двох сетах товару — навмисно (сумки схожі, не відрізнити). Пам'ятати обидва місця й мітки обох папок, але сам дубль — у кошик: два однакові файли не потрібні. Який саме лишити — байдуже, якщо пікселі ті самі.
- **Назва файлу користувачу не потрібна** (2026-12-08): назви здебільшого безглузді («АБВГД 324»). Не показувати як головне; змістовне з назви → мітки (дата → «Коли», слово → мітка колекції/сету). Номер у назві — лише внутрішній сигнал порядку (слайди без дат, сусідні кадри), окремої мітки «Slide_#» не треба.
- **Під-подія з назвою твоєї мітки** (2026-12-08): фотосесія сумок — під-подія, яку покриває твоя мітка (сумка), називається цією міткою; це **одна** мітка, а не під-подія «17:10–17:25» плюс окрема мітка з тією самою назвою. Час — лише коли іншої назви нема.
- **Менше міток — система шукає зайві** (2026-12-08): мітки з тим самим набором файлів → одна; сет, що ділиться на частини, → загальна мітка + під-мітки. Назовні все одно лише «мітка»; тип (подія, ознака, людина…) — під капотом.
- **Як обирається найкращий з дублікатів** (2026-12-08): не лише розмір — ще різкість, стиснення, пересвіт; міряється кодом (Pillow), не моделлю (ресурсів на ШІ для кожного кадру нема). Помітно кращий — система лишає сама; майже рівні — питання на «Невпевнено» («лишити цей» / «лишити всі»), а не окрема сторінка. Сторінка «Дублікати» — службова: там видно й те, що в кошику; на сторінках для користувача кошикових файлів нема.
- **Під-подія лише бере назву мітки** (2026-12-08, уточнення): під-подія «Сумка Вуді» — це 10 хвилин фотосесії; мітка «Сумка Вуді» — усі 2000 фото цієї моделі. Мітка під-подією не стає і в неї не зливається; на картці файлу слово не повторюється двічі (лише «Подія · Сумка Вуді» і твоя мітка).
- **Під-подія відкривається в контексті** (2026-12-08): клік на під-подію — уся подія, прокручена до цієї частини й підсвічена (не лише кілька її фото і не вся подія без орієнтира).
- **Дата — можна поставити свою** (2026-12-08): телефон міг збитись (глушіння зв'язку, часовий пояс), а людина виправила дату в назві файлу, не вміючи змінити метадані. Хто що мудрив — не вгадати, тож на картці: «взяти з назви» / «взяти з EXIF» / своя. Твоя дата — понад усе, сумнів «дати не збігаються» знімається.
- **Плитка — дата, не назва файлу**; заголовок картки — «Фото · дата»; назва файлу — лише рядком у таблиці. Шапка сайту закріплена вгорі.
- **Встановлення — мінімум терміналу** (2026-12-08, на майбутнє, для інших користувачів): одна команда ставить лише оболонку Скрині й відкриває сторінку; далі встановлення модулів і моделей, оновлення й розмова з агентом — на сторінці. Деталі — `docs/install-skill.md`, крок 4.
- **Мітки — без «твоя/авто» назовні** (2026-12-08): користувачу байдуже, хто поставив; система пам'ятає сама (твоя — висока вага, але не 100%). × на будь-якій мітці (крім зчитаного з файлу) — прибрати з цього файлу; автоматична після × сюди більше не ставиться. ✓/✗ — лише на сумнівних (вигляд як на подіях). Поле нової мітки — під «+», з підказками; автоматичного злиття «Вуді»/«вуді» поки нема (лише підказка). *(Superseded 2026-12-09 evening: × is a weighed negative vote, not "never again" (items 8, 18) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Дерево міток — не жорстке** (2026-12-08, обговорення): «зелене яблуко» — дві окремі мітки, бо шукати хочеться і все зелене, і всі яблука. Батьківська мітка — лише там, де одне справді різновид іншого («Сумки › Вуді»), і пошук за батьківською знаходить усі дочірні. Колір, матеріал, настрій — ознаки, не гілки дерева. *(Superseded 2026-12-09 evening: no parent labels at all; only links with strength and direction (item 4) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Мітка доставляється сама** (2026-12-08): якщо мітка вже на ≥ 80% зйомки, а решта виглядає так само — ставиться без питання (не «пропозиція»), але кожен такий крок — у журналі з «Повернути». Відкат — лише саме цієї дії: пізніші рішення користувача на тих самих файлах лишаються (вони важливіші). *(Superseded 2026-12-09 evening: the archive may add labels by itself only as its own low-weight statements; nothing is decided by a fixed 80 % rule (item 8) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Самоперевірка після змін, а не по колу** (2026-12-08): після дій користувача (зліпив, розліпив, перетворив на подію) система перевіряє, що ще можна змінити (поширити мітку, об'єднати, перейменувати), і зупиняється, коли нових змін нема; наступний прохід — лише після нових дій чи нових файлів.
- **Модель зору — якість важливіша за швидкість** (2026-12-08): меншу модель не брати (описи й так бувають російською чи мішаниною). Описувати спершу 1–3 кадри на частину зйомки, решту — потім; мову перевіряти кодом і переробляти.
- **Одна зйомка — одна подія, вироби — під-події** (2026-12-08, скрін користувача: п'ять «подій» по 2–3 кадри за 2 серпня 2022 на тому самому фоні). Дрібні групи того самого дня з тим самим виглядом чи спільною папкою зливаються в подію; групи — її під-події з назвою виробу (папка, модель зору), а не окремі події.
- **Папка-проєкт — цілком, окремо від фото** (2026-12-08): проєкт Visual Studio, Bagling тощо розпізнається за файлами-маркерами; окремо «папку як папку» не зберігаємо — шляхи всіх файлів і так записані, відтворити можна дослівно. Але файли проєкту не мішаються з фото: без подій, дублікатів (щоб автоприбирання не зламало проєкт) і моделі зору; згенероване (node_modules, bin, obj…) не імпортується.
- **Особистий проєкт — папка як одне ціле** (2026-12-08): не лише код. Після імпорту система (краще — текстова модель) дивиться на структуру папок і вирішує, яка папка була одним проєктом; **сумнів → лишити одним проєктом** і спитати; «ні, просто папка» — розбити (прибрати мітку проєкту). Мітки за кожною папкою шляху лишаються завжди.
- **Documentation in English** (2026-12-08): all new documentation lines, code comments and commit messages are written in English; existing Ukrainian text is not translated in bulk. The UI stays Ukrainian.
- **Same-day sets with weak dates are one shoot** (2026-12-08, user's screenshots: sets for the website saved on 2 Aug 2022 stayed separate events after the first merge rule). Weak dates need only the same day plus a looser look/folder test; the event page explains why neighbouring events stayed apart, so thresholds are tuned from the user's screenshot rather than guessed.
- **Experiment v4: one evidence graph instead of per-signal rules** (2026-12-08, user's principle). Every signal (reliable / weak time, look, same picture, folder, GPS) is a log-likelihood ratio on an edge between two frames; shoots are dense communities of that graph; the same graph decides which thing / background clusters are one. Weak dates are weak evidence, not a rule. Snowball merges removed (see docs/self-organizing.md, v4). Experiment page: every group is a link, «усі N» everywhere, the file card shows its experiment groups, progress shows the step.
- **Groups live; full recomputation is only for testing** (2026-12-08): in the product groups keep ids and names across runs (matched by shared members), new files are placed into existing groups, reorganisation (merge / split by overlap on the evidence graph) runs only after a large change of the touched groups or on request, with a hard stop (score must improve, ≤ 3 passes, no flip-flop, user-edited groups only get suggestions). Details: docs/self-organizing.md, "After the experiment". *(Superseded 2026-12-09 evening: no automatic merge / split for now — only questions (item 10) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **PowerToys Command Palette and Everything — to the roadmap** (2026-12-08): the web page stays the main shell; a Command Palette extension as a thin client of our local API; Everything optional (fast whole-PC dry-run, re-finding moved originals). See docs/roadmap.md.
- **Merge of two labels is checked, not blind** (2026-12-08): the union may be re-split into sub-labels (never into new top-level labels), a similar third group is proposed to join, the user's merge itself stays. Details: docs/self-organizing.md, "Merging labels is a check". To do once the evidence graph is in the product. *(Superseded 2026-12-09 evening: merge is a question with a name choice (item 10) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **"Event" is split into session + labels (proposal, 2026-12-08 — superseded the same day by "One mechanism: labels in a tree", below)**: a session (зйомка) is the only time-defined group, with parts by the session's own pause rhythm (old sub-events, which worked well); occasions, products, people, places are labels of any depth. Date candidates (EXIF / name / folder / mtime) are evidence decided by the session; otherwise the earliest plausible one, conflict visible, the user's date wins. All metadata known at import (name, sequence numbers, folder, format, camera, GPS) are graph terms. Details: docs/self-organizing.md, "What is an event?".
- **Fusion of separate graphs; nothing is absolute** (2026-12-08, user): one graph per view (time per camera, GPS, look, background, thing, people, file context, camera settings, user decisions, user stories / voice notes), fused; each view's reliability is judged per file (spoofed GPS/clock, timezone jumps, filters); the user's own decisions are a soft graph (~90%), visible as «?» when outvoted; weights learned per archive. Details: docs/self-organizing.md, "More data must make it sharper". *(Superseded 2026-12-09 evening: the user layer is not a fixed ~90 % (item 6) — see "Answers to the documentation review (2026-12-09 evening)".)* *(Superseded 2026-12-14 and 2026-12-24: what he says is the base and is not weighed or outvoted — see «His labels first» and [layers.md](layers.md).)*
- **File context = separate graphs; many graphs, but cheap** (2026-12-08, user): full path, folder, file name and metadata are separate graphs (their usefulness differs per archive — learned weights decide). Heavy models run once per file; graphs only compare stored values; only candidate pairs from cheap blocking are scored (linear in archive size); new files are compared only with their candidates.
- **Near-identical series may be deliberate** (2026-12-08, user): bursts and slow "same pose" sets can be made on purpose (for a GIF). Offer keep best / keep all / make a GIF; what happens to originals after a GIF is open (see docs/roadmap.md). A series spanning more than a few minutes is never trashed automatically.
- **v4 verdict on real data; the experiment is frozen** (2026-12-08, user): 4617 photos → 309 backgrounds, 377 things, 398 shoots; one "shoot" of 1205 saved pictures (a chain through look similarity), one "thing" of exactly the size cap 230 (patterns, sketches, wallets — the b/w model step chained variants), one bag shot around a park split into 11+ things by place. The user does not want the experiment tuned further: the product moves to the fusion of many graphs. Kept from this round: grouping without chains (`patches.strict_groups`, `patches.split_chains`, tests), the b/w model step now uses `strict_groups`; benchmark traps `BENCH_MOVE`, `BENCH_BLEED`, `BENCH_DUMP`.
- **How the graphs are fused — research and proposal** (2026-12-08, awaiting the user): `docs/fusion-graph.md`. User's requirements recorded there: no graph says 100 % either way, one sure graph cannot outvote many; first graphs from facts known without AI; one "person present" graph, identity decided afterwards; the user's corrections are a weighed layer over the graphs with learned per-user trust, renaming is final; groups never jump, imports place files incrementally; search answers immediately. *(The "weighed layer" was turned round 2026-12-14 and 2026-12-24: his corrections are the base, [layers.md](layers.md).)*
- **Three tiers of facts** (2026-12-08, user): metadata (instant) → computed without AI (hashes, average / accent colours, brightness, sharpness …; fast) → AI (slow). Each tier feeds the fused graph as soon as it exists; anything computable without a model goes to tier 2. Details: docs/fusion-graph.md.
- **One mechanism: labels in a tree** (2026-12-08, user): there is only the label. A label may have child labels; a "group" is just a label with children (no separate group mechanism, no separate "event" mechanism). A time span is a property of every label (computed from its files), not a type. What differs between labels is which graphs decide membership (learned weights per question, docs/fusion-graph.md). **The word «Подія» stays** — a top-level branch; inside it concrete events: a professional shoot, Christmas Eve with the family, New Year with friends; the automatic "taken in one go" group is an event there (not called «зйомка»: a single phone photo of a tree is not a shoot). **Top-level branches are fixed by us, not invented by the archive**; below them the archive creates labels itself. One branch is **«Метадані»** (service labels: file type, format, …) — needed by the program (export, processing), cannot be deleted by the user. Branches: see the next entry. *(Superseded 2026-12-09 evening: no fixed top branches and no event mechanism; «Події» is an ordinary wide label (items 1–3) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Branches of the label tree** (2026-12-08, user): a starting set of few, wide top branches is given by us — Події, Люди, Тварини, Речі, Місця, Вигляд, Вміст, Проєкти, **Інше** (neutral: labels that fit nowhere yet), **Метадані** (service, not deletable: type › format, camera, source, date). The archive may later adjust the branches, with limits: few wide top branches, at most 2–3 levels in total. **The archive decides where a label goes and may move it** (WAR is both an event and a project — even the owner is not sure; a family member will know less). **Background is not a place** (a flower bed or a cherry garden is anywhere): it is service information; usage decides — a label nobody searches by sinks into service, a service label that matches a label the user created may be promoted or simply kept twice. The **date** lives in Метадані and cannot be deleted, but the user can state another date — a vote on the time graph, not an overwrite. **Done (display):** `skrynia/tree.py` maps every existing label type to a branch; the labels page and the file card show one tree (Вміст and Метадані folded; service labels have no ×). The database still keeps the old types — merging them into one table is a later step. *(Superseded 2026-12-09 evening: no fixed branches and no 2–3 level limit; display shows a few wide slices (items 1–2) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **JEPA as a voter / judge** (2026-12-08, user idea): VL-JEPA-like models score answers by embedding similarity; usable as one more graph and as a judge with context on undecided merges / branches — its answer is a vote, not a decision. Recorded in docs/fusion-graph.md; check weights for the 1070 first.
- **Fusion started with the question "taken in one go"** (2026-12-08, user agreed to the plan): facts → graphs → weights learned by the archive itself (Splink-style sessions) → events without chains; check page «Графи»; old events unchanged until the user has compared.
- **Select many files anywhere** (2026-12-08, user): every place that shows several files (the strip "Поруч" on a file card, similar files, duplicates, events, search, label pages, «Графи») gets checkboxes for selecting files and acting on them at once (add / remove a label, trash, …). Hidden by default: one visible button in the bottom panel ("Вибрати") turns the checkboxes on; until then nothing clutters the thumbnails. Reason: the archive shows a list (e.g. similar files) only in one place, and today the user can tag them only by opening each file.
- **Camera = the device, not the model** (2026-12-08, user question): two phones of the same model with clocks a few minutes apart must be two clocks. Device id: EXIF body serial number where present, otherwise model + continuity of file numbers; offsets between devices estimated from matching frames (docs/self-organizing.md, "Each camera is its own clock"). The camera stays inside the time graph for now (a separate graph double-counted the same evidence); a separate camera graph returns once families vote jointly.

- **«Графи»: open an event, see why** (2026-12-08, user): every event on «Графи» opens fully (all files, not the 12-frame sample) and shows why its files are together and, for the pieces lying within a day of it, why they are apart: the average P between the pieces (the very number grouping compares with 0.5) and each graph's average vote with the level it sees most often. Reason: the user saw big photo shoots split into pieces (a jubilee 87 + 19 + 12 + … ) and could only guess "by colour or shape?".
- **Orientation as shown** (2026-12-08, user noticed): width / height are taken after the EXIF rotation; before, every upright phone photo stored lying with "rotate 90°" was labelled «горизонтальне». Needs `process --all --queue-only` once.
- **Open, not decided — learned votes look inverted on the user's archive** (2026-12-08, 5028 files): "same camera ≤ a week" +3.3 > "≤ 1 min" +2.4; "different cameras ≤ 10 min" +4.8; "the same picture" +1.9 < "very similar" +2.3. A learning problem (which pairs each session teaches on), to be researched before any change — no hand-set weights. Suspected cause of split shoots: "same format, other size" −0.2 vs "same size" +2.3 (crops / exports) and "other folder" −1.7 against a start of about −6 for any two files; the new «чому окремо» view is to confirm it.

- **Unknown camera is not "different cameras"** (2026-12-08, found on the user's «чому окремо» pages): a photographer's shoot (2020-12-26, jubilee 2020-08-10) was seen as "different cameras" in 62–92 % of its pairs — files without a camera in EXIF fell into "different". Now its own level «камера невідома». Pieces of one folder were split at 45–48 % against the 50 % line; this was the main missing vote.
- **Third tier starts with «вигляд» (CLIP), not with the descriptions** (2026-12-08, user asked for "what is in the photo"): CLIP vectors exist for ~90 % of files and look only at the picture. The vision descriptions were written WITH context (old event name, folder, neighbours' descriptions), so frames of one old event read alike because of the prompt, not the picture — counting them would re-count folder and old events (fusion-graph.md, point 3). Descriptions become a graph only from a context-free pass (or only their visual nouns); decision pending with the user. Levels of «вигляд» are calibrated on random pairs of the archive ("as alike as 1 random pair in 1000 / 100 / 20"), not hand-set cosine thresholds; candidate pairs: the 8 most alike within a week.

- **«Забути цю папку»** (2026-12-08, user): test imports left placements that mean nothing (a photo "lies" in four folders, three of them test copies) and fool the folder graph. A folder page (`/folder`, reached from «Папки» or any path on a file card) shows what forgetting would do; forgetting removes only the placements under that folder, files keep their other places, a file that lay only there goes to the bin; the journal undoes it exactly (removed rows are kept in it). Module `skrynia/folders.py`.
- **Later: the archive learns which folders to trust** (2026-12-08, user agreed): a folder whose files are all copies from elsewhere and whose content is mixed weighs little in the folder graph. Not built yet.
- **Two levels: shoot / outing, and parts inside it** (2026-12-08, user agreed after the «чому окремо» pages): in his archive the folder means the product and time means the outing (walk 2020-09-25: backpack / messenger / glasses case in three folders; 2020-06-07: bag and wallet). One mixed question split them inconsistently. Level 1 «зйомка» — taken in one outing, time and camera decide, folder weighs little; level 2 «частина» — inside it, folder, look and colours decide. Each level learns its own weights. *(Superseded 2026-12-23: the rhythm step is removed — see "Three grouping fixes from the clustering comparison".)*

- **Level 1 «зйомка» by the archive's own pause rhythm, not by a second learned question** (2026-12-08): tried first as one more Fellegi–Sunter question (time, folder, same picture, GPS) — on the synthetic archive not one part joined: nothing but time itself shows that two pictures in different product folders were one outing, so EM taught on folder-chosen pairs learns "same part" again. Now: pictures with a clock that knows the moment lie on one time line; a pause longer than the learned boundary ends an outing; the boundary comes from a Gaussian mixture on log pauses (2–4 humps by BIC; boundary below the longest hump — PhotoTOC / Cooper et al. idea). Parts (level 2, the fused graphs) are never split; a part with copy dates only stays its own outing. Synthetic: outings recall 0.72 → 0.95 without look. Risk to watch on real data: a person who shoots every few hours for days could get a chained outing — check the longest outings. *(Superseded 2026-12-23: the rhythm step is removed — see "Three grouping fixes from the clustering comparison".)*
- **Hide a label's files everywhere until switched back** (2026-12-08, user): a toggle on the label page («🙈 Сховати файли звідусіль»); its files vanish from every list, event, search result and «Графи», the label itself stays in «Мітки» (marked 🙈) and in search, and its own page still shows them. Display only — grouping and processing still see the files. Sub-labels are hidden with their parent. Journal: «сховав / знову показав файли мітки».
- **A user label named like a folder stays a label** (2026-12-08, user: «Таня» vanished): the system's event named after the folder («Таня · 1 травня 2021») no longer merges with a same-named label (only user-named events do), and a label the user put on files is turned into an event only with an event word in its name, not by a folder-name match. The folder page button now says what it does: «Поставити мітку «Таня» на всі N файлів папки».

- **Never load the CPU to 100 %** (2026-12-08, user: "keep at least ~10 % free, otherwise nothing works"): `skrynia/cpu.py`, set at start of every command. Heavy libraries (CLIP / DINO in torch, numpy's BLAS) get ~90 % of the logical cores and never all of them; the vision model (Ollama) gets the physical cores minus one; the archive's process runs at "below normal" priority, so the user's own programs get the processor first. `SKRYNIA_CPU=70` (percent) changes the share.

- **Background work in its own process; the page keeps normal priority** (2026-12-08, user: "the site still answers my clicks slowly"): the queue worker ran as a thread inside the page's process, and Python runs one thread at a time per process — a long parse, CLIP batch or recount held every click; the low priority added an hour earlier made it worse (it slowed the page too, against Ollama at normal priority). Now `serve` starts `python -m skrynia worker` (low priority, ~90 % threads) and itself stays at normal priority; the header line goes through `status.txt` in the data folder; the worker stops when the page is gone. Also: the hidden-labels set is computed once per request, not once per tile.

- **How much the user is trusted is learned, per kind of statement** (2026-12-08, user): not a hand-set "90 %". He knows bags well and colour theory little, so his statements about colours may be wrong far more often than about products; the archive measures each kind of his statement against the other graphs (Dawid–Skene with per-domain reliability) and weighs it so. His labels are a layer over all graphs: his "yes / no" files are examples, the archive grows the label by itself to files that the graphs find alike, and a shared label of his on two files is a vote "same thing" for them. *(Since 2026-12-14 this number only says how far an answer spreads to other files; on its own file the answer stands, and his labels are the base under the graphs, not a layer over them — see «His labels first» and [layers.md](layers.md).)*
- **Is a name given by the user final? — undecided** (2026-12-08, user is not sure). Until decided: the archive never renames his labels by itself. *(Decided by the rule of 2026-12-14 and 2026-12-24: what he says is the base; the archive never changes it.)*
- **Old automatic events are retired; «Події» switch to the outings and parts of the fused graphs** (2026-12-08, user agreed). The old mechanism stamped many tiny events and duplicate sub-events («Чорні рюкзаки» three times); events named by the user become his labels.
- **Kind of picture as a graph** (2026-12-08, user): photo / screenshot / digital drawing / photographed sketch / document — from CLIP prompts, no new model.
- **Descriptions also for screenshots** (2026-12-08, user): what the screenshot is, what it is about, whether it holds an important document or a receipt — not only natural photos. The current description queue keeps running; a later context-free pass replaces it.
- **A button to free the computer** (2026-12-08, user): in the page, «Звільнити комп'ютер» pauses all background computing (and unloads the vision model from the GPU), «Рахувати далі» resumes — the user switches when he needs the computer.

- **Done 2026-12-08 evening** (implementation of the decisions above): ticking files on «Графи» (strips are small tiles; «☑ усі» per outing / part; one «☑ Вибрати» button in the bottom bar turns ticks on everywhere — hidden by default, remembered in the browser); «⏸ Звільнити комп'ютер / ▶ Рахувати далі» in the header (flag file `paused` in the data folder; the worker unloads Ollama's model and CLIP); learned votes kept in order of closeness (pool adjacent violators, `Graph.monotone`); graph «що це» (CLIP prompts in `clip.KINDS`, vectors computed once by the worker into meta `clip_kinds`); «Події» built from the fused graphs (`events.regroup_fused`: outing = event, parts = sub-events when 2+; existing events matched by overlap keep names; user-named events nothing matches become labels; events with no file left are removed). Tried and dropped the same evening: an adaptive PhotoTOC cut on all pauses (cut between products) and a mixture on pauses between parts (merged a week when parts already were outings) — the mixture on all pauses stays; it needs many outings in the archive (a 6-outing test archive does not join its parts).

- **Recounts do not wait for the vision queue** (2026-12-08, found by the user: «що це» stayed «не знає»): the worker recounted events, CLIP kind prompts and the user's labels only when the whole queue was empty, and the description queue (hours) never empties — so nothing was rebuilt. Now regroup / recheck run every round, and the recount runs as soon as no fast task (parse, CLIP, patches) is left, descriptions or not.

- **Series: an automatic third question, separate calendar graphs** (2026-12-09, user): besides "one outing" (time) and "parts inside it" (content) the archive finds **series** — separate outings that belong together: a multi-day project on the same background at the same time of day with unrelated shoots in between, yearly family gatherings, the same product in May and in December. A series is a proposal; named by the user it becomes his label (kind «проєкт» or any other). "Project" stays two other things: a folder kept whole (code / personal project) and the user's label of kind «проєкт» (WAR). The calendar is split into separate graphs so each is weighed on its own: **time of day** (circular distance in hours), **day of week**, **day of month**, **day of year / same date** (yearly), **month / season**, **year**. They take part in the series question only: inside one outing they would re-count the clock (fusion-graph.md, point 3); only a clock that knows the moment counts for time of day (copy dates do not).

- **A switch on «Графи»: order in time on / off** (2026-12-09, user: "I can't tell what it changed — let me see both"). «Порядок у часі: увімкнено · вимкнено» recomputes with the votes kept in order of closeness or exactly as learned (meta `fusion_events` / `fusion_events_free`); every link keeps the mode. «Події» are always built with the order on.

- **Labels vote through ONE graph «спільні мітки», not one graph per label** (2026-12-09, user asked whether every label should be its own graph). One graph per label would give thousands of tiny graphs whose weights cannot be learned (a few pairs each), and nested labels («Вуді чорна» inside «Вуді») always agree, so they would count the same evidence twice (fusion-graph.md, point 3). Instead one graph, with the level = **how narrow the narrowest label is that both files share** (shared colour variant → strong; only the model → medium; only the model line → weak; only the brand → almost 0). The weight of each level is learned like any other graph's; on top, a **rarity adjustment** (Splink's term-frequency adjustment): sharing a label that sits on 2 of 10 files says much more than sharing one on 8 of 10 — the user's own intuition ("my marks weigh less once the label grows"). Votes in the "same thing" / series questions, not in "one outing". *(Superseded 2026-12-09 evening: kept; it sits next to the per-label yes / no layer (item 14) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Only the user's own labels vote; the archive's additions do not, until he confirms them** (2026-12-09, user). Labels the archive spread by itself are its output, not new evidence — otherwise it agrees with itself and inflates the label. A label the archive added and the user **deliberately reviewed and kept** (he means an explicit confirmation, not "did not remove") becomes exactly his own: it votes and helps define the label on the next recounts. Untouched additions stay proposals and do not vote. Rarity is counted over his (incl. confirmed) placements only.
- **His examples stay the anchor of what a label means** (2026-12-09): when the archive grows a label by hundreds of files, the label's definition (prototype) is still weighted toward his own and confirmed files; unconfirmed additions weigh little. Otherwise the label drifts away from what he meant («Вуді» → "all brown bags").
- **One network of links between labels; the tree is only its vertical slice for the user** (2026-12-09, user). Besides the graphs between files there is a graph between **labels**: variant → model → model line → brand → founder. Links have kinds («частина» / part of, «створено ким» / made by, "often together", …) and point any way — up, down, sideways; no depth limit; a label may have several parents. The archive proposes most links itself from how labels' files overlap (almost all files of «Вуді чорна» also carry «Вуді» → "part of"; subsumption, Sanderson & Croft 1999); links like "brand → me" come from the user or from text. Strength **fades with every step**: a file labelled with a model is related to the founder, but four steps away — in a search "everything about me" it shows, below his own photos. "Made by" is not "depicts": a bag photo is not a photo of him (the person graphs must not take it as a hint). The user's sub-label drag is just his confirmed "part of" link in the same network — not a second system, so the tree and the network cannot drift apart. The 2–3 level limit of the tree (entry "Branches of the label tree") applies to the display only. *(Superseded 2026-12-09 evening: links have strength and optional direction, NO kinds (item 4) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Label page: tree block + «Може знадобитися»** (2026-12-09, user). On top, the label's place in the tree: its parent and its child labels, clickable — that is how the user moves through the archive. A label with several parents (WAR) stands in one main place in the tree; the card says where else it is. Below, a block like «Може знадобитися / Вам теж може сподобатися»: related labels from the network that are NOT its tree parent / children, **selectively** — only strong links, about 5–8, varied (not five near-identical labels in a row), no reasons or strengths shown; if no link is strong enough the block is not shown at all.
- **User feedback on the label mechanism running now** (2026-12-09, user: "made in a hurry many updates ago, it has been running ever since"): (1) the archive creates **only events**, never other labels (things, places, look, series); (2) it creates **too many events, cut too fine** — lots of them hold 2–5 files, which is far too little. To be addressed together with the label-schema rework (one label table, typed links between labels, explicit "confirmed by user") — research + proposal first, code after his yes.
  More from him the same day: when he removes files from an event (or empties it), the next recount puts **about the same number of other files back** (removed 20 → 20 came; 50 → 50), often on a **different topic** (he removed a hobby that is a theme, not an event, and the label refilled with unrelated files); an emptied label is refilled instead of deleted. Many of these "events" were really topics (a plain label), which the old mechanism could not make.
  Found in the code (2026-12-09): (a) `process.finish` falls back to the old `events.regroup` whenever `regroup_fused` raises (e.g. scipy missing) — the old mechanism may still run on every recount; (b) his "no" (`file_labels` source user, sign −1) is tied to the label id — when `_sync` matches a regrouped outing to another label or creates a new id, the "no" no longer applies, and it never reaches sub-events; (c) hypothesis, not yet checked on his data: the files coming back are other **versions of the same pictures** (messenger copies, resized saves) — the "no" covered only the files he removed, their copies stay in the group. Proposed (not coded; he said "don't do anything yet"): remove the old mechanism and its fallback (if fused events fail, say so and leave «Події» as they are); his "no" becomes a statement about files, not a label id, and covers all versions of a picture; an emptied label is gone and the same group is not rebuilt.
- **Proposed, awaiting the user: rework of the label schema** (2026-12-09, after reading the code). Today: seven technical types (tag / entity / collection / smart / event / facet / letter) that `tree.py` only re-paints as branches; one `parent_id` plus a second "part of" in `extra.part_of` (two hierarchies that can drift); spreading by hand-set thresholds in `checks.py` (SUGGEST_MIN 0.85, SPREAD 80 %, trust 8 / 5 / 10 %) that the fused graphs never see; "confirmed by him" only as a `confirmations` counter. Proposal: (1) one label table — kind (person, product, event, concept …) and starting branch instead of types; Метадані stays service; (2) a separate table of **links between labels** (kind, strength, who set it, confirmed) — the tree is drawn from it, `parent_id` and `part_of` go; (3) the source of every file label is explicit: **set by a user / confirmed by a user / archive's proposal** (only the first two vote); (4) spreading through the «спільні мітки» graph in the fusion, trust learned per kind of statement, instead of `checks.py` thresholds; (5) **global ids** (see "Same person in two archives"), entities vs per-user names, roles; (6) migration without losses: label ids mapped, journal and all his decisions kept, old events become labels of kind «подія». Research + a written proposal first, code after his yes. *(Superseded 2026-12-09 evening: point (1) — no kinds; the rest stands (item 3) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Move vs delete: what the user means is read from what he did, never asked** (2026-12-09, user). **Moving** files to another label = "together, but not this" — their togetherness stays, under another name / branch (a hobby instead of an event). **Deleting** a label or removing files without putting them anywhere = a statement about the label, weighed (next entry).
- **A deleted label is weighed, not obeyed — duplicate or junk** (2026-12-09, user). He deletes a label with × for two different reasons and will not explain which: (1) the archive stuffed unrelated files in ("junk"); (2) it repeats a label that already exists (almost all its files are already together in another label) — he does not want to merge, just ×. The archive tells them apart itself by weighing two things, like everything else (no hard rule "stand together or not"): how related the fused graphs find the files (many weak votes can outvote one sure one), and how much the deleted label's files overlap another label. Graphs say "far apart" → his deletion is a strong "not together" vote. Graphs say "together" and the files overlap another label → a duplicate: the label is never recreated, but the files are not pulled apart. Graphs say "together" and no other label covers them → the label is still not restored by itself; the case shows quietly in «Невпевнено» with the reason, and the group may come back later only as a quiet proposal. Mixed picture → a weak "not together" vote. *(Superseded 2026-12-14 and 2026-12-24: what he says is the base and is not weighed or outvoted — see «His labels first» and [layers.md](layers.md).)*
- **His statements are one graph from −1 to +1** (2026-12-09, user asked: one graph 0..1 and an "anti-label" graph 0..−1, or one?). One: 0 = he said nothing, + = "together", − = "not together" — like every graph (for / against / 0 when it does not know). His "anti-labels" (junk deletions, removed files) are its negative votes. Weighed with the trust learned per kind of statement ("How much the user is trusted is learned…"): label deletion is one more kind. A duplicate deletion is not in this graph — it is about the label, not about whether files belong together. *(Superseded 2026-12-14 and 2026-12-24: what he says is the base and is not weighed or outvoted — see «His labels first» and [layers.md](layers.md).)*
- **The archive reviews labels from time to time** (2026-12-09, user, restating): proposes new files for a label, merging two labels, splitting one in two (existing `labelops.review`, `similar_pairs`, `part_pairs`); deleted labels feed this — a group that matches another label of his reads as a duplicate.
- **Three kinds of label proposals: merge, split, common parent** (2026-12-09, user). Variants of one model (Shrike red / black / black with embroidery / minimalist / purple silkscreen) are separate child labels he set on purpose — the archive never proposes merging them. Two labels alike but on different files → propose a **common parent** above them («Шрайк»), named from the common part of their names (or by the vision model from content if names share nothing); his own names are not touched. **Merge** only when two labels really repeat each other (almost the same files). **Split** names each part by what tells it apart from its sibling. A variant is not decomposed into "model + colour label": a colour label is about what is seen in the picture (a black Shrike on a red background is "red"), the variant is a product. *(Superseded 2026-12-09 evening: "common parent" = a wider label linked to both; overlap alone never merges variants (item 10) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Same word in two alphabets is one label** (2026-12-09, user: he writes «Шрайк» in Cyrillic out of laziness, the real name is Latin «Shrike»). Label names are compared by transliteration / sound, not by exact letters (same transliteration as planned for stories). Same sound + graphs agree on the files → first candidate for a merge, proposed quietly, not done by itself (a word may mean something else). The kept name is the one he uses more often or first; the other stays as a search alias. *(Superseded 2026-12-09 evening: no aliases; merge by sound is a question like any merge (items 10, 12) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **A label without a model is placed by its files, not its name** (2026-12-09, user: «червоне з вишивкою» with no model named). If its files look like / lie with / were shot with his «Шрайк» files, the archive proposes "part of Шрайк". If they fall on two models (Shrike and Mimi), it is a feature, not a variant: linked to both, or a proposal to split into «Шрайк червоний з вишивкою» / «Мімі червона з вишивкою». Needs a few files of each model labelled somewhere. Expected accuracy (said honestly): colour easy, model good when shapes differ, embroidery worse, silkscreen on small pictures hardest; outings and folders help where the look is unsure (one model per shoot); lone pictures are the weak spot; doubtful files get «?». Each label grows on its own, so one file can get both «Шрайк» and «червоне з вишивкою» without him ever setting them together; from that overlap the archive sees the link.
- **On a file only the narrowest label is set; the card shows its chain** (2026-12-09, user: byLEUS + Cube + Шрайк + червоний on one file would repeat itself and flood the card). Wider labels are not put on the file — they follow from the tree (search by «byLEUS» still finds it). The file card shows one line per theme: **byLEUS › Cube › Шрайк › червоний**, every link clickable — one click to any level. Automatic labels are shown too (else an untouched file has nowhere to go), but only the narrowest confident ones, one chain per theme (what product, which event, who); look, colours, technical stay folded. **Where the user came from is highlighted**: opened from byLEUS → byLEUS is emphasized in the chain and «Поруч» shows more of byLEUS, not only other Shrikes. *(Superseded 2026-12-09 evening: all related labels are kept on the file as the archive's derived knowledge; the card shows the main ones (item 5) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Order by interest: traces that fade, order that changes rarely, gently, when sure** (2026-12-09, user). Separate the **score** (updated on every click, invisible) from the **shown order** (changes rarely). Score: every click is a trace that fades; interest = sum of all traces (ACT-R base-level activation) — one click after half a year barely lifts a theme and falls back; repeated clicks on an old theme lift it faster than a new one (old traces add up). Fading is counted in the **user's own sessions, not calendar days** (a twice-a-year visitor does not find everything forgotten; a daily user's traces do not last weeks). Shown order (the "recent emoji" grid that reshuffles on each tap is the bad example): **never during a session** — only between sessions; an item moves only when its score differs from its neighbour by more than the usual noise (no ±1 jitter); **at most a few positions per update**, new leaders rise over several sessions (no reshuffle after a long pause). **When to update: by confidence, not click count or time** — the order changes when enough evidence has gathered that the new order is real. Covers his four cases with one rule: many clicks on few themes → adapts in a few sessions; many clicks on many themes → scores within noise, almost nothing moves; few clicks on few themes → slow but sure; few on many → stays. Constants left: fading rate (ACT-R standard value) and the largest step per update — parameters the archive may learn later, not tuned to his data. Per user. Clicks affect only what is shown and in what order — never grouping, graphs or trust.
- **Each user has his own tree of top slices; shared are only the label network and a starting template** (2026-12-09, user; replaces "top-level branches are fixed by us" for display). His example: byLEUS was one project among many, grew to thousands of files — as big as all other projects together — a huge piece of HIS life, but nothing for the relatives. So: the label network (labels, files, links) is one for everybody; the base slices (Події, Люди, Місця, Речі, Проєкти, Вигляд, Вміст, Час?, Інше, Метадані) are only a **starting template** for a new user and **service roles** (Метадані for export / processing, Люди tells face models where to look) — roles belong to labels, not to screen positions. Each user's tree lives its own life: a label may **really move to his top level** (not a shortcut) when it becomes a broad slice **in his archive and his attention**: covers a notable share, splits into several meaningful branches inside, cuts across the other slices without repeating one (byLEUS yes; «Шрайк» no — a narrow piece of Речі). A big label on top shows its own slices inside (byLEUS › Події / Люди / Речі / Час). A slice he does not use and has little data in goes to «Ще…», never deleted, comes back by the same rules. All moves follow the ordering rules above (between sessions, when sure, small steps). Suggested, not decided: **Час** (years, seasons) as a visible slice instead of hiding dates in Метадані.
- **Час is a separate slice** (2026-12-09, user agreed): years / seasons visible in the starting template; dates themselves stay service data in Метадані.
- **An event inside a brand is still an event** (2026-12-09, user): a byLEUS photo shoot for a new model is linked to Події, byLEUS, the model, the photographer, time and place, each link with its own strength. In his tree it sits under byLEUS; in a photographer's archive the shoots would be on top and brands below them — the network is one, trees differ.
- **Shared space: one entity, a name per user; computation once, views per user** (2026-12-09, user: "son / father / brother / Олег / father in English — one person, different users"). Split what the word "label" glued together: (1) the **entity** (a person, a thing — same faces, same files) is one for the whole archive, found once; (2) its **names** are per user, like a phone's contacts. Kinship words («син», «батько») are a **relation** between the viewer and the person, not a name — the archive never glues them («батько-син»); a new user is offered the proper name used most («Олег»), names his relation himself (later, from a family tree, the archive may derive it: father of your father → grandfather). Names in different languages join because they sit on the same entity, not by translating words. **Heavy work once per file** (graphs, groups, faces, label growth); **per user only the cheap part** (names, tree, interest order, trust) — cost grows with labels, not files × users. **Personal spaces** are visibility filters on the same network (Олег has 300 files for him, 250 for his mother), not separate computations. **A label in the shared space is seen by all**, each under his own name and tree; another user's × hides it for him and is his weighed "not so" vote (trust per person), it never deletes it for the author; several users agreeing makes the archive propose it more strongly to others (Dawid–Skene: many annotators of different reliability). A label can be marked **personal** — others never see it, even on shared files. *(Superseded 2026-12-09 evening: kinship is not stored (item 12); shared vs private labels in a shared space is open — see "Answers to the documentation review (2026-12-09 evening)".)*
- **Same person in two archives: found by the same graphs, never linked across archives silently** (2026-12-09, user: "father" in one archive = a musician in another; a third user related to both; two families merging). Today only file-level federation is sketched (architecture.md, "Федерація між інстансами"). Linking entities between archives is Fellegi–Sunter's original use (linking registers): faces, names (with transliteration), identical files (hash), dates / places, and a third user's files as the bridge → a quiet "same person" proposal. Cases: (1) **merging two archives into one** = importing the other's export package as a batch: files stored once by hash, labels come with their authors as their own names, entity matches proposed; each user keeps his name for the person; what becomes shared is decided by each owner at merging — **first to build**; (2) **one user in two live archives** = federation, later: servers stay separate, entity "fingerprints" (face vectors, names), not files, are exchanged only with the consent of both admins; (3) a third user joining one archive bridges as in (1). Inside one archive entities link automatically; between archives never without consent (the link itself reveals something). **Cheap now, to avoid redoing later:** global ids (UUID) for labels, entities and users (label ids are plain integers today and would collide); every record keeps its archive of origin and author; merging entities = a "same as" link, not erasing one (undoable); the export package carries entities with per-user names and authors.
- **One window over several archives: the view is joined, the data is not** (2026-12-09, user: a work archive of a company + a family archive; daughter is «донька» in one and a marketer in the other; he wants one search box, no switching, one word → all he may see). The query goes to every archive **in his name with his rights there**; results come together, each with a **source badge** (Родина / Компанія) and a quick switch "all / work only / family only" (screen sharing at work). *(The switch is replaced 2026-12-16 by search that follows where he is in the tree — see "Several spaces in one window".)* No archive learns about the other. The link «донька = Олена, маркетолог» lives in **his personal layer**, visible only to him; the archive may propose it (by face) only from what he can see on both sides; names are not merged — one word finds both. **Who decides** — people, not the program: (1) each archive's **admin** decides whether its data may appear in a joined window at all (a company may forbid, like work mail in a personal app) and whether its previews may be cached on his device; (2) his **personal link** moves no data and needs no permission, unless the company forbids even proposals (e.g. employees' faces must not leave its server); (3) **actually moving data** between archives needs both admins and, for a person's own data, that person — default: never. Becoming the company's owner does not erase the boundary (he just becomes its admin); losing access to an archive makes his links to it go quiet, nothing stays copied without permission.
- **What a deletion is about: the name, a file, or the entity** (2026-12-09, user: "if I delete «батько», does the archive forget it is one person?"). Three statements: **× on a label** = about **his name** — his name goes (tree, cards, proposals; never offered to him again), the entity stays (identity was never decided by names but by faces / files / graphs), files stay findable; other users' names still find it in search (he dropped his label, not the knowledge); to see nothing at all there is «🙈 Сховати файли звідусіль». **Removing a file** = "this is not him on this file" → a weighed membership vote. **"Different people mixed here"** = a weighed split vote on the entity. The earlier "junk or duplicate" weighing still holds: graphs far apart → × also counts as "not together"; graphs close → × is only about the name ("not junk, no other label" is simply this case). **If everyone deletes their name**, the entity stays unnamed (like unnamed face groups), still helps the graphs, shows as a label to nobody; deletions of names never split it — only file votes or the graphs can. Stored: entity (global id); names as records user → entity → name, × marks the record "removed by me" instead of erasing it; file votes user → file → entity → yes / no.
- **Two sorts of labels: an individual and a concept** (2026-12-09, user: a gardener labels pictures «яблуко» (green, red, yellow), a painter labels «зелений» (green apples, pears, a fence) — what is the entity?). An **individual** (Олег, one particular bag, the 2020-12-26 shoot) exists by itself; files show it; identity comes from evidence (faces, serials, graphs); names are tags on it («батько» = «Олег» = «father»). A **concept / property** («яблуко», «зелений», «вишивка») is the set of files it fits, defined by whoever gave the examples. Overlapping concepts are not merged: the archive decides by files — **almost the same files** → one concept with two names («Сім'я» / «Family», «Шрайк» / «Shrike»), proposed quietly, each keeps his name; **one inside the other** → "part of"; **partial overlap** (apple / green) → two concepts with an "often together" link. No "green apple" entity is made by itself: it is an **intersection**, got by a query («яблуко» + «зелений»); it becomes a label only if someone makes it or keeps searching for that pair (then quietly proposed as a child label). A user concept that heavily overlaps an automatic one (painter's «зелений» vs the colour label) is proposed as the same concept — his examples then sharpen the automatic one. *(Superseded 2026-12-09 evening: no individual / concept split (item 12) — see "Answers to the documentation review (2026-12-09 evening)".)*
- **After a name is deleted, what stays is what rests on evidence independent of the name** — one rule for individuals and concepts (2026-12-09, user caught the earlier inconsistency). A person keeps existing on faces / files; a concept the archive's own models see (CLIP / vision recognise apples) stays as service knowledge, unnamed, not shown to the user who deleted it; a concept that rested only on people's examples and that the models do not see («files I like», a project) has nothing left and disappears. His × withdraws his examples, not what the archive sees itself.
- **A person label on a file has a role** (2026-12-09, user: «Олег» on a story Олег wrote, or on a photo of a cauldron he may have made — or set by accident). Roles: **depicted / author / made by / about / mentioned**; a user's label alone means "related to Олег", role unknown. The archive infers it from evidence: a face that matches → depicted; author in metadata or a signature → author; his name in the text → mentioned; a thing with no faces → stays "related", role unknown (made, owns, or accident — not guessed). **Guard: the face model learns only from files where "depicted" is confirmed** (a face is there and matches) — a cauldron never teaches it Олег's face. **Accident or real?** No face proves nothing (he may have made the cauldron); «?» appears only with evidence **against** (another time / place / outing, nothing ties the file to him, other users removed the label). Later, optionally, a role in one word («Олег · зробив»), never required. *(Superseded 2026-12-09 evening: no roles (item 13) — see "Answers to the documentation review (2026-12-09 evening)".)*

## Answers to the documentation review (2026-12-09 evening)

The user answered the review of contradictions between the documents, point by point. Where these items
differ from older entries, these items hold; the older entries are marked "Superseded 2026-12-09 evening".

1. **Top slices.** We give a starting template; then the archive promotes labels that cover much of the
   archive AND that the user actually opens (his clicks). Agreed later the same evening: size alone does
   not earn the start page (a slice covering half the archive filters little) — a slice is worth it when
   the archive divides under it into clearly different parts (under «Люди» — distinct people), and the
   user's clicks are one more vote. Exact measure: to be researched, no hand-set threshold.
2. **Display, not depth.** The data has no depth: links go any way. The start page shows a few wide slices;
   rarely used ones go under «Ще…»; under each only a few chosen narrower labels, never all of them (not a
   hundred people under «Люди»). It need not look like a tree.
3. **Only labels, no types or kinds.** An event is an ordinary label; «Події», «Люди», «Час», «Проєкти»
   are ordinary wide labels. No kinds (person / product / event …) and no "event or label" switch.
   A label becomes "wide" only by how much data it covers and how it is used.
4. **Links between labels: strength and an optional direction, no kinds.** "Part of", "made by",
   "often together" are not kinds of links. The archive derives links from its data; the user may add or
   remove a link and set its direction — e.g. byLEUS → Проєкти: byLEUS belongs to projects even when it
   grows bigger than all other projects together; a new label «Оля» linked at once to «Люди» and to a
   house. His links are one more weighed layer. Some links have no direction (two people).
   "Often together" stays only as a block on the label page and the file card ("files close by some
   criterion": shared labels, colours, time …), possibly judged against the labels of the opened file.
5. **Every related label is on the file in the logic; the card shows only the main ones.** Brand › line ›
   model › variant, colours, time are all known to the archive for the file (its own derived knowledge,
   stored with its own source, never as the user's). The card shows the main labels and a button
   «Показати ще мітки».
6. **Weights.** *(2026-12-14 and 2026-12-24: his statements are the base and are not weighed on the files they are
   about; the trust below only says how far they spread to other files, [layers.md](layers.md).)* Algorithms never act in the user's name. Statements of the user weigh more than the
   archive's; the archive's confidence stays below the user's learned trust in that area (he is at 90 →
   the archive at most 89). Starting trust in the user = pseudo-counts: as if he had made ~10 statements
   and 9 held; real data soon outweighs it. The archive's proposals start from their own evidence.
   An archive label the user explicitly confirms is equal to his own (stored as "confirmed").
   Visually set / confirmed / proposed labels look the same.
7. **The archive learns from his yes / no on its proposals, per area**: where he mostly rejects, it
   proposes more carefully; where he mostly accepts, more boldly. Same for merge / split proposals.
8. **One yes / no moves the neighbours.** A yes on one file raises the confidence of the same label on
   neighbouring files a little; a no lowers it. Neighbours come from the fused graphs (faces, colours, GPS,
   time, arrived together …). Example: he rejects «Таня» on a file from the folder «Таня» and sets
   «Таня фотограф» → on the folder's other files «Таня» drops and «Таня фотограф» rises. Proposals are
   asked about a few files more until the boundary is clear, then no more. Confidence near 0 → no longer
   proposed; very high → shown without ✓ / ✗ (still removable). Removing a label from a file by the
   archive: for now only a question (highlighted when the archive is sure); ~~silent removal only later,
   once the system has proven itself~~ *(withdrawn: the base rule of 2026-12-25)*. One mechanism for every proposal: add, remove, merge, split.
9. **"Not this" stays as a negative link** (−) hidden in service; whether to show such links — open.
10. **No automatic merge or split for now — only questions**, even for the same name in other letter case.
    At most 2–3 such proposals per session; an answered one is not replaced by the next. A folder named
    like a label gives only a low-weight proposal. Merge naming: a small label entirely inside a big one →
    ~~merged quietly~~ *(asked too, since 2026-12-12)*, the big one's name; otherwise ask, with the big one's name preselected (he may type
    his own). Overlap alone never merges: two Shrike variants can share files (two bags on one photo).
    ~~Later, when the system has proven itself, it may do sure merges / splits by itself.~~ *(Withdrawn: nothing merges by
    itself, 2026-12-12, and the base rule of 2026-12-25.)*
11. **Shape of a label on the graphs.** A label whose files are scattered over the archive with no pattern
    may hold junk — or the archive looks from the wrong side (another view may show the clump); two
    separate clumps → maybe a split (or kept together on purpose). How to build such views — research.
12. **No individual / concept split, no aliases, no kinship relations.** *(Aliases: superseded 2026-12-12, they live in the user's private label note — see "Label notes, slices and mentions (2026-12-12)".)* Relations (family and others) are
    derived from co-occurrence and text, never stored by hand. The same files do not make two labels one:
    «ваза» and «тьотя» may sit on the same photos (one user looked at the vase, the other at the woman);
    the archive keeps them apart and learns from later files that differ. Inside the archive hidden labels
    may help search, but the user never gets two names for one label. Open: in a shared space, shared
    labels (everyone sees and edits) vs private ones (only for oneself).
13. **No roles on a file.** The face model may look into files of labels linked to people; finding no face
    is evidence too (the photo is about something else — or the person sits with the back to the camera).
14. **More graphs are welcome when they add a view**: e.g. "arrived in the archive together"; the calendar
    graphs (decisions above); a separate graph for shared labels next to the per-label yes / no layer.
    Every graph votes in −0.99 … +0.99, never ±1.
15. **Sensitive / NSFW are properties of a label**, set on the label (settings / right click), with global
    switches (header or settings): "hide NSFW now", "keep sensitive out of export and shared links"; on by
    default. Replaces «🙈 Сховати» later. Exact design later.
16. **Search ranking (idea, open):** much data is not always more important — a few selfies may matter
    more than thousands of bag photos; link strength is per user (byLEUS → him is strong for him, weak for
    a relative, who should see his face and the brand first, bags below with one example on top).
17. **User session (idea):** active while he clicks; the end is noticed by a rare check of the last click,
    no constant timer; later the archive learns his daily rhythm and runs heavy work when he is away.
    Not built; one user now.
18. **Removing a label from files — three outcomes, all weighed:** the graphs find the files unrelated →
    a "not together" vote; most of the files carry another label → a duplicate, the rest are proposed to
    that label (item 8); related but no other label covers them → his name goes, the archive keeps its
    knowledge hidden and may bring it back only as a quiet proposal.
19. **Colouring labels by confidence** (green … yellow … red, on the file or averaged on the labels page) —
    idea, undecided.
20. **Spaces and visibility** — research how other programs do it, when the user says so.
21. **Order of work:** fix the old event mechanism (his "no" is lost with an emptied event) → label schema
    rework → the "same thing" question and label votes → series. **Cancelled (user, same evening): HANDOFF
    task "reorder the levels" (outings first by time only)** — his bodycam example (a photo every 2 minutes,
    no pauses) cannot be cut by time; events and series come from all graphs together, time is one vote
    among them (colours, GPS, faces, look …).

- **Worked example: a body camera and a café — how many graphs together find events and series**
  (user, 2026-12-09 evening, in full; the reason the task "outings first by time only" was cancelled, item 21).
  - *The body camera.* A camera on the body takes a photo every 2 minutes, nothing else, for days; one day the
    user drops the whole pile into the archive. The **time** graph sees an even stream with no pauses — it cannot
    cut it at all. The other graphs cut it, each its own way:
    **colour** — at night the frames are dark (or grey / green with night vision), by day colourful; in a forest
    green, in a city grey (asphalt, houses); at a birthday coloured balloons (blue for a boy, pink for a girl); at
    a funeral many people in black; **GPS** — different places; **people present / faces** — different people;
    **look** — different scenes. Together they say where one event ends and another begins: the night frames can
    be one event "sleep on such a date", or all the dark frames of a month joined as "nights of that month / that
    season".
  - *The café — a series, not an event.* The person drops into the same café every few days (at about the same
    hour, or not). Between the visits lie many unrelated pictures. Still the visits are alike: the café's colours
    do not change (say, a brown interior, while brown is rare elsewhere in his archive), the furniture is the
    same, **GPS** is the same, the barista's face is one of two — and even when a face is not recognised, the
    barista's apron is the same. A graph sees "very alike a day ago, and four days before that". That is not one
    event; it is a **series**: a set of data that says something very similar keeps happening.
  - *Time is several graphs, not one.* Hour of day, day of week, day of month, month, season (summer / winter),
    year — each its own graph: some files are alike by day of week ("every Monday"), others by year ("every
    year"). More views → more certainty about how alike files are.
  - *Every graph votes from −0.99 to +0.99, never ±1.* The time graph may say "the same" (same hour) while others
    say "different" — the sum decides.
  - *"The same thing" later by a model of its own:* a model may one day look at the files of a label (e.g. the bag
    «Шрайк»), learn what they share and go find that thing elsewhere by eye — like today's models that find a
    person and then tell people apart by face. Until then the other graphs carry it.
  - *The face model and labels:* if a label (e.g. «Олег») usually sits on files with people, the face model may
    look into a file where the label was just put without a person; finding no face is evidence too (the label is
    about something near the picture — Oleg made or bought the thing), and a person seen with no face found can be
    someone sitting with the back to the camera. Many graphs with different views, and the truth on their
    crossing.
  - *"Arrived in the archive together"* can be one more graph (the moment the files entered the archive).
  The user's expectation: the archive finds both events and series this way, even with many other pictures
  between them, and the archive must be built so that it can.
- **Proposed, not decided: keep the math while it is enough** (2026-12-10, discussed with the user). The fusion is
  a weighted sum of votes with learned trust (Fellegi–Sunter, Dawid–Skene, label propagation, graph clustering) —
  a distant relative of one neural layer, but every weight is explainable and it learns from hundreds of the
  user's answers, not tens of thousands. AI stays the "eyes" (CLIP, faces, OCR; later a language model for the
  meaning of names and captions — «Таня фотограф» ≠ «Таня»; "father and son at the party"), each one more voter.
  When thousands of recorded decisions exist and the sum of votes stops being enough, a trained model (gradient
  boosting, later a graph neural network) may replace the sum — decided by the archive's own tests, not by feel;
  the price is part of the explainability. The data for it is recorded from now on ("Every user decision is
  recorded with its context").
- **Fast label search: SQLite indexes, no structures of our own** (2026-12-09, user agreed). SQLite indexes are
  B-trees (prefix search: «D» → «Dan», «Dave» — the «+ мітка» hints), Python dicts are hash maps (exact
  lookups: file by SHA-256); FTS5 already finds a label by any word of its name. To lay into the label-schema
  rework: (1) an index on a **normalised name key** (lower case, transliterated by sound) so «Шрайк» finds
  «Shrike»; (2) an FTS5 **trigram** index so a typo («Шрйак») still finds the label; (3) for "similar look"
  (CLIP vectors) an approximate nearest-neighbour index (HNSW) once brute force gets slow — not needed at
  ~5000 files; (4) the links between labels as one table (from, to, strength, direction, who set it) with
  indexes on both ends.
  Fuzzy search (user asked, 2026-12-10) = (2) the trigram index finds candidates, then the few candidates are
  ranked by edit distance (Levenshtein). A **trie** (prefix tree) is not built now — the SQLite index already
  answers prefixes («Ni» → «Nick», «Nina»); **it is the next step if autocomplete ever feels slow to the user**.
- **Spaces are a separate entity, not labels** (2026-12-10, user, after the research in `docs/research.md`,
  "Spaces, sharing and hiding"). Labels say what is in a file; spaces say who sees it — mixing them lets a renamed
  label open private files to everyone. A file may be in several spaces without copies (unlike Apple, where it
  moves).
- **Two levels of a label: shared and own** (2026-12-10, user). Shared — everyone in the space sees and edits it;
  own — only its author sees and edits it. (Nextcloud's middle level "everyone sees, only I edit" is not taken.)
  Open: which level a new label gets by default (proposed: shared when made in a shared space, own in the
  personal one).
- **Space switch** (2026-12-10, user): with exactly two spaces (mine and one shared) a switch in the header —
  «моє / спільне / усе» (as Apple and Synology). With three or more spaces a separate, convenient setting is still
  to be designed. *(Superseded 2026-12-16: no header switch; search covers the space he is in, or all
  spaces at the common root — see "Several spaces in one window".)*
- **Every user decision is recorded with its context** (2026-12-10, user agreed). Reason: the combining math
  (weighted votes, learned trust) may later be replaced by a trained model, and the data for it can only be
  caught at the moment of the decision. The same records feed learned trust per area, "one yes / no moves the
  neighbours" and learning from accepted / rejected proposals now. Each record: who, when, what (set, confirm,
  reject, remove, merge, split, rename, link labels, set a direction); on what (files, label — by global id);
  whether it answered an archive proposal and the archive's confidence then; a snapshot of the graphs' votes at
  that moment and the model versions; proposals shown but left unanswered (2–3 per session, cheap).
  Today the journal keeps only "mark: file, label, sign"; a proposal's row with its confidence is deleted after
  the answer and only a per-label yes / no counter survives — so the archive's opinion is lost. Goes into the fix of
  the old event mechanism (same code in `web.py`); global ids come with the label-schema rework.

## Прийнято раніше (перенесено з «Відкритих питань»)

- story-probe: розбір розповіді порціями (≈20 файлів) + окрема нотатка з віднесених файлів; потоковий вивід з прогресом; кеш кожного запиту до LLM. Причина: один великий запит довго мовчить і ризикує не влізти в контекст.
- Результат обробки — один запис на файл+модель (ключ за вмістом), параметри якості в записі; гірші варіанти позначаються degraded і йдуть у чергу переробки, а не переробляються при кожному запуску.
- story-probe: перед класифікацією — картка розповіді (тема / належить / не належить / назви з варіантами); згадки назв шукає код з транслітерацією.
- Розповідь завжди супроводжується доданими/виділеними файлами — вони опора для розуміння; зайві серед них система позначає й питає. Конвеєр: картка → CLIP → LLM → друга перевірка зором для сумнівних.
- Система не ставить питань: вирішує сама, сумнівне позначає «Невпевнено», яке знімається само після кількох підтверджень (тепер «Невпевнено» — стан мітки, «?» біля неї, а не окрема мітка). Архів — база знань, не співрозмовник.
- Мітка на файлі має джерело (сигнал/модель/розповідь/приклад/користувач), знак (так/ні), впевненість, лічильник підтверджень і прапорець «залізобетон» (лише від користувача).
- Усе зчитане з файлу (дати, GPS, шаблон назви, папка, гама, CLIP, OCR, опис) — одразу мітки-сигнали; групи/події — за схожістю сукупності сигналів, не «одна папка = серія».
- Розповідь — опційна; додані/виділені файли — опора; користувач може задати ролі прикладів («це логотип, це кіт — шукай логотип»).
- Виправлення користувача запускають перевірку пов'язаних файлів лише через фонову чергу з пріоритетами й лімітом.
- Ядро v1 одразу обробляє документи (PDF, TXT, MD, HTML, DOCX, ODT, RTF, CSV, XLSX, EML), не лише фото; відео — пізніше.
- Файли будь-якого формату приймаються одразу: назва, шлях/папки, метадані ФС, тип за сигнатурою, дешеві вбудовані метадані → мітки-сигнали, участь у пошуку й групуванні; мітка «Вміст не розібрано» → фонова черга, коли з'явиться читач.


## Stage 1 authorized (2026-12-11)

After reviewing the first-stage proposal, the user approved preserving rejected event memberships
across recounts and picture versions, reporting failed recounts, attributing derived parent labels to
the archive, and recording the context of label decisions. A browser session records offered
proposals and the answers received. The existing event overlap rule and label weights are reused.


## Stage 2 authorized (2026-12-11)

The user approved the label schema stage on a copy first, with new labels shared in a shared space
and owned in a personal space. The installed app still has one personal space. Migration preserves
the original IDs for old journal entries and records their UUIDs alongside them. Compatibility
tables let the current event worker and technical readers continue to operate while the label list,
name search and links use UUIDs. An existing working archive requires explicit migration after the
review of its copy. Applying the migration first saves a dated SQLite snapshot.

The migrated hierarchy links use the bounded maximum of 0.99 because the links were explicit
assignments. Their source distinguishes a user's assignments from the archive's hierarchy. A
zero-confidence legacy membership retains its sign using the smallest positive normal float and
keeps its original confidence separately.


## Stage 3 review authorized (2026-12-11)

The user approved research and implementation of the graph-based outing review. Each stage
ends with one commit containing its code and updated documentation. The archive update command
is provided only when the user asks for it. Switching the Events page remains a separate
decision after comparing results on the archive.

The review exposes a single event level and a comparison of candidate signals. The time graph
uses the fitted tail of the shorter pause modes for long gaps. That level has one bounded vote
alongside the other graphs. The previous pause-based view is available during the comparison.
[Bench results and implementation details](fusion-graph.md#stage-3-outing-review-2026-12-11)


## Stage 4 approved (2026-12-11)

The user wants many graphs to take part throughout the archive. Reuse a graph in each question
where its evidence applies, learn its weight for that question, and let it abstain when facts
are missing. Graphs carrying the same evidence share a vote. Stage 4 adds “the same thing”
with date-independent candidate lookup. Time remains one learned vote. Shared labels are
one graph, use explicit placements and confirmations, and select the narrowest shared label
before applying rarity. See [Stage 4 same-thing review](fusion-graph.md#stage-4-same-thing-review-2026-12-11).


## Interactive graph map approved (2026-12-11)

Before stage 5, add a separate 2D review of the archive. The user can display one measurement
graph, an existing question graph, or a joint view. Independently, the user can lay out files
by any of those graphs or follow the selected display graph. The joint view includes
measurements and the evidence used by the question graphs, with one contribution per evidence
family. Hover or tap for a preview. Select an anchor and a second file to see the individual
measurements, their learned votes for each question, and the combined result. This work gets
its own commit. The user requested the update command for that commit. The user also requested
a more saturated red and green, one neutral colour around zero, and clear breaks in the colour
scale so strong and moderate votes remain distinguishable across the full map.
[Map design and controls](fusion-graph.md#interactive-graph-map-2026-12-11)

## Stage 5 approved (2026-12-11)

The development archive previously recorded some automatic label assignments as if the user had made them,
including in the journal. That history does not identify which claims the user actually made. On the first
upgrade of an existing archive to schema 6, treat its ordinary label memberships as historically unverified.
Keep label assignments, rejections and journal entries. Start learning from new explicit assignments,
confirmations and rejections. A fresh archive starts recording provenance with its first assignment.

The temporary part is the historical reset in `skrynia.db._establish_label_baseline`. Remove that upgrade step
when pre-6 databases no longer need direct upgrade support. Keep the provenance columns, the historical state
for upgraded archives, and the verified-statement view. Existing archives run the reset once, and further
upgrades preserve the new confirmations. Stage 5 was authorized as its own code and documentation commit.

## Відкриті питання

- Ліцензія: MIT чи AGPL (схиляюсь до MIT). Поки код пишу сам — змінити легко.
- Свій розбирач чи шар поверх Paperless/Immich — після етапу 0.
- Двостороння синхронізація: хто головний, що робити з одночасними змінами.
- Чи може адмін напряму прибирати чуже зі спільного (пропозиція: так, в архів).
- Домен: `.pp.ua` чи workers.dev.
- Посилання для сторонніх: формат, терміни, захист.
- Механізм прибирання («Забуте»), квоти.
- Назва проєкту (робоча — «Скриня»).
- Відповіді на питання: зберігати в архів автоматично чи лише за запитом.

## Visible progress for the label migration (2026-12-11)

The user's `migrate-labels` preview ran for more than 20 minutes of CPU with no output, so it could not be told
apart from a hang. `migrate-labels` now prints the archive size and row counts first, then every step as it
starts (`[N/M] …`) and ends, with the step's own and the total elapsed time. A SQLite progress handler prints
"ще триває «…»" every 10 seconds inside a long statement, so the last line on screen always names the running
step. The snapshot and the dated backup are copied in 64 MB chunks with the megabytes copied. Output is
flushed on every line, and the console is set to replace characters it cannot show. `skrynia/progress.py`;
the web page and tests use a silent reporter. The user asked for this before any speed-up, so that his real
run shows where the time goes.

## Label migration: view alias fix, schema 7 (2026-12-11)

Cause of the slow `migrate-labels`: the projection views used the table alias `old`. Inside a trigger,
`old.rowid` in a view resolves to the trigger's OLD row, so the filter `legacy_rowid=NEW.rowid` in the
`legacy_file_labels` triggers matched every row. Each change to one legacy membership re-projected all
memberships (and fired the attribution trigger for each), so the one-time step that marks old memberships as
historical grew with the square of the row count: 3,000 memberships took 34 s, 10,000 did not finish in
5 minutes. The same fault made a deletion of one legacy membership delete every projected membership, which is
why the preview's own check ("бракує початкових призначень міток") failed on archives with suggestion rows on
service labels.

The views and the attribution triggers now use the alias `lg`. Schema 7 recreates them in archives that were
migrated with the old definitions and re-projects memberships to restore rows a deletion removed. The migration
produces the same rows; all checks in `_report` are kept. On a synthetic archive of 50,000 files, 504,559
memberships, 150,000 journal entries and 10,000 decisions (349 MB), the whole preview takes 17 s. Not yet
measured on the user's archive. The preview still copies the whole database, including embeddings: a 349 MB
copy takes under a second, so skipping blob tables is not worth the extra code for now.
Regression tests: `tests/test_label_migration.py` (one change touches one membership; schema 7 repairs old views).

`migrate-labels` now also reports the user's statements from before schema 6 ("Твоїх позначок до оновлення"):
they are kept in `file_labels` with `user_id`, source `set`/`confirmed` and attribution `historical` or
`archive`, but not counted as verified. The user read "Твоїх позначок: 0" on his archive as a loss. The
`decisions` table was added on 2026-12-11, sixteen minutes before the label migration blocked older
archives, so an upgraded archive has no recorded decisions; earlier actions are in `journal`.

## One page for discoveries before stage 6 (2026-12-11)

The user wants to notice when only two of 22 expected files were found or when 50 unrelated files
were collected together. Events, series, places, things and people should all appear as labels.
Use one home page with recent assignments, counts, previews, all members and label actions.
The archive performs routine updates itself. Keep forced recalculation available for diagnosis.

## Duplicate suggestions only (2026-12-11)

A smaller product shot with an infographic was trashed as a duplicate of another shot without the overlay. Similarity, dimensions and even pixel equality may group files for comparison. Only the user chooses which individual file goes to trash. Preserve all memberships during review. Earlier trash decisions remain recoverable.

## Spaces and devices (2026-12-11)

Agreed in the voice conversation of 2026-12-11. Details, the assistant's unconfirmed proposals and the places
where this meets older entries: [spaces-and-devices.md](spaces-and-devices.md). Older entries stay as they are
until those open questions are answered; only the Syncthing line above is marked (and, after the evening call,
the trash and Google sign-in lines).

- **A space is an ordinary folder** that Скриня opens in place, like an Obsidian vault. The folder is the source
  of truth: the user adds, deletes, moves and renames files by hand with any program. Скриня is a wrapper for
  labels and search, no lock-in.
- **User folders hold only real originals.** Previews live only in Скриня's cache.
- **Keepers are set per space.** Without keepers every device holds a full ordinary copy, synced by any tool.
  With keepers, keepers hold full copies and the other devices are travellers that fetch what they need. A
  shared space always has one or two keepers. A traveller never drops a file until a keeper confirms having it.
- **Offline-first, no central server.** Every device works alone; actions never wait for the network; transfer
  runs in the background with a "send now" button; a newly added file is not removed from the device at once;
  what is on the device shows first.
- **"Free space on this device" and "delete from the collection" are separate explicit actions.**
- **Space settings in a hidden folder inside the space**, like `.obsidian`. Some files are excluded from sync.
- **Transfer between devices is built into Скриня**, not tied to Syncthing or any other tool. Each device
  decides which spaces it shares; a new device downloads only what the user picks: structure and previews first,
  file content on open. Relays must not tie users to the author's server. Proven libraries, no homemade crypto.
- **Adding a device**: from a device already in (a few words and a QR code, approval at once) or by logging in
  on the new device. A login must be approved on a device already in; before that the new device gets only the
  names of the spaces. A "your devices" list marks the current one. The account is optional, as in Obsidian.
  In a shared space you invite a person, who then adds their own devices.
- **Versions on keepers**, synced append-only to the second keeper by default. ~~Each keeper prunes old versions
  on its own timer.~~ *(Corrected on the evening call, 2026-12-11: old versions follow the trash rule below.)*
- **Encryption** is discussed last, as its own point. *(Decided 2026-12-12, see "Encryption" below.)*

## Trash, roles and Скриня versions (2026-12-11, evening)

Agreed on the evening voice call. Details: [spaces-and-devices.md](spaces-and-devices.md), 1.4, 1.8, 1.10–1.14;
places where this meets older entries: section 4, items 7, 9, 10.

- *(The first two sentences of the next point were replaced 2026-12-25: the trash empties itself after 30 days unless he
  chooses otherwise, see "The trash empties itself".)*
- **Trash**: deleted files go to the trash of the space, which is never emptied by itself. A timer that empties
  it is only a setting the user turns on. Without a timer, files stay while there is enough space; when space
  runs out, the oldest go first. Old versions on keepers follow the same rule.
- **Trash size watch**: Скриня compares the trash with the main data of the space and, when the trash has grown
  too large, suggests turning on the timer or emptying it by hand, so the device does not fill up over the years
  with files nobody sees. A soft reminder when the trash reaches a large part of the archive (proposed: half), a
  stronger one when the trash is bigger than the archive.
- **Trash timer has no minimum**: any number of days. The record of a deletion (a few bytes) is kept longer than
  the file, so a device that was offline cannot bring a removed file back.
- **Roles in a shared space**: all members equal for now. Later roles with settings: admin (anything), member
  (limited access), viewer. Someone who opens a document shared by link is a viewer.
- **Different Скриня versions on devices**: a format version number in the MD files and in the sync protocol;
  an older version keeps fields it does not know instead of dropping them.
- **First download of a large archive**: the network is the user's setting (Wi-Fi only, or Wi-Fi plus mobile
  data; on a computer wired first, then Wi-Fi, then other connections). Structure first, then light files, then
  larger and larger. Only what the user opens is fetched; free space is no reason to download the rest. No
  previews up front for now.
- **"Keep offline"** is a setting of the device. On a traveller a pinned folder is downloaded in full and never
  evicted; offline changes queue for the keepers; if pinned folders need more than the free space, Скриня warns
  and drops nothing. On a keeper it means nothing.
- **Conflicts between offline changes** (agreed in principle): labels merge; two different edits of a
  description or a file keep both versions and the person chooses; an edit beats a delete and the file comes
  back. Never overwrite silently. This holds for files deleted by hand too: the file comes back as a new version.
  *(Changed 2026-12-19: two edits no longer keep both versions side by side and nobody is asked. The folder holds
  the newer one, the other goes to the keepers' history and comes back with one click; "never overwrite silently"
  now means "nothing replaced is lost". See "Switching spaces, the all-spaces view, and file versions as
  history".)*
- **Google sign-in is not part of Скриня itself.** It needs our own server, so it comes only together with the
  paid services (cloud keeper, relay), not before. Скриня itself pairs devices by QR code or words.
  *(2026-12-28, a direction: a space's own keepers run its sign-in, with no Google. See "Each space has its own
  sign-in, run by its keepers".)*

## Recognition, subscription, voice and settings (2026-12-11, evening)

From the evening voice call. Details: [spaces-and-devices.md](spaces-and-devices.md), 1.15, 1.16; proposals on
where search and models run and on losing a keeper: 2.10, 2.11.

- **Recognition quality depends on the model and the hardware, not on time.** Phone-only users get simpler
  labels; a computer without a good graphics card does not improve them. Скриня picks a model by the device's
  hardware and tells the user honestly what his devices give.
- **Phones run heavy work by default only at night on the charger.**
- **Paid processing on our servers is a subscription.** After unsubscribing, processing stops and what was
  processed stays. Buying a month now and then is accepted as a way round (tentative).
- **Voice notes**: text on the phone at once; later improved by a stronger own device or by our server with a
  subscription and consent; ~~a «покращено» mark with a way back (tentative)~~ *(since 2026-12-25 the better text is only
  offered and he takes it, see "The base rule")*.
- **Plan point: show only the settings that work on the user's current devices and subscriptions.**

## New files, device roles and a lost keeper (2026-12-11, evening)

Details: [spaces-and-devices.md](spaces-and-devices.md), 1.17, 1.18, 2.10.

- **A new file is visible to everyone once it reaches the first keeper**; the second copy is for reliability only.
  A quiet «поки одна копія» mark until then (tentative).
- **Lost keeper**: "not seen for N days" on other devices; the owner presses "gone for good"; a replacement takes
  the role only after it has a full copy.
- **Device roles are switched in settings, also remotely**: from any own device in a private space, by admins in a
  shared space. A device becomes a keeper only after it has downloaded everything. Space check and "the last
  keeper stays" are tentative.
- **Playful labels while a traveller becomes a keeper**: a draft list of variants, to be reworked.

## Shared and private labels, "save to mine", links and guests (2026-12-11, evening)

Details: [spaces-and-devices.md](spaces-and-devices.md), 1.19, 1.20.

- **Shared and private labels and captions are separate MD records**, each in its own space's service folder;
  private ones never leave the private space.
- **Interface sketch (draft)**: own and shared labels in different colours, a label that is both split diagonally;
  identical captions shown once with «і мій теж», different ones on separate lines; no two-coloured text.
- **Any member of a shared space may save any file to their own space**, with shared labels and captions plus
  their own private ones, never other people's private ones.
- **A link shows plain files** with download and copy-link buttons, no labels or captions. **An invited guest** is
  a reader with the full interface and may save files with shared labels and captions.

## Stage 6 approved (2026-12-11)

The user approved implementing recurring series on the existing findings page. The implementation
uses the café benchmark and keeps the visits visible inside the proposal. Naming it applies an
ordinary label. The scoring assumptions and benchmark are in the Stage 6 section of
[the graph design](fusion-graph.md#stage-6-series-of-outings).

## Before stage 7: review automatic events and support wiki-link aliases (2026-12-12)

On «Знахідки», review the current visible files of an event, confirm all or selected files,
or reject the proposal. A new file in an already accepted event requires its own decision.
Schema 9 also applies this distinction to existing archives. The graph retains its evidence
and the label retains its UUID. File cards, text search, and slices use applied memberships.
Explicit file statements survive with their original signs. A recorded rename retains the
membership in the decision snapshot, or the known members at the journal timestamp for
older renames. An automatic title supplies no evidence of acceptance. Previously adopted
files with recorded decisions keep their user label and are excluded from repeat offers.

The label input accepts a canonical name, a registered alias, or an Obsidian wiki-link.
Entering `[[Шрайк|Shrike]]` registers the display name for the current user and marks the file
under the existing UUID. More aliases can be added on the label page. Search presents the
canonical name and the matched alias. Searching the canonical spelling shows just the name.
Renames preserve aliases. Ambiguous aliases require a canonical target. Obsidian distinguishes
a link's display text from the target note's list of aliases. See [Obsidian aliases](https://help.obsidian.md/aliases).

For the planned Markdown profile, keep one canonical target in a frontmatter list on the file
and the alias list on the label profile. Use the pipe form for a particular displayed link.

```yaml
# file profile
labels:
  - "[[Шрайк]]"
```

```yaml
# label profile for Шрайк
aliases:
  - Shrike
  - Сорокопуд
```

Current storage is SQLite. Writing Markdown profiles to disk belongs to the planned storage migration.

## Label notes, slices and mentions (2026-12-12)

Details: [spaces-and-devices.md](spaces-and-devices.md), 1.21–1.23; the build: [rust-core.md](rust-core.md),
"The label filter and slices".

- **The filter is the base of the interface**: labels with «і / або / без», plus kind, date, people and place.
  Скриня should not turn into a copy of Obsidian.
- **A saved filter is a slice** («зріз», like Obsidian Bases), a small file of its own in the space's service
  folder. Embedding slices in notes comes later.
- **Each label has its own note** with its aliases in the frontmatter and a free description. The user types a
  plain word; brackets exist only in the files.
- **Label notes, aliases and links between labels are private**: they live in the private space's service folder
  and never sync. *(Corrected 2026-12-15: the label folder is inside the space and travels with it to the user's
  own devices; it never goes to other people's spaces. See "What travels with the space" below.)* Aliases are never carried over. Sharing a label writes a new clean label file into the shared
  space; only links among labels shared together go along.
- **A slice can be dragged into another space** as a one-time copy of the files that match; a repeat copies only
  what is new, through the existing duplicate check.
- **Notes are read with `pulldown-cmark`** (byte offsets, so links are patched in place); frontmatter separately;
  one small notes library for Скриня and bagLING that builds for WebAssembly. Comrak and markdown-rs rejected.
- **In notes the user can mention people who share a space with him**, and attach his own private label to such a
  person. Mentioning a space in a note is not needed.

## One program, one branch (2026-12-12)

- **Rust becomes the single program** (from the call, relayed through the project chat). The Python code stays in
  the repository as the reference the Rust core is checked against, but new work goes into Rust.
- **All work lives on one branch**, `docs/initial-design`: the Rust core (`claude/rust-core`, PR #2) was merged
  into it together with Codex's schema 9.
- **Rust upgrades an archive only when asked.** It opens schema 9 only; a schema 8 archive is upgraded by
  `skrynia-rs upgrade` or the window's «Оновити архів» button, after a copy of the database is written next to it.

## Voice story of an import batch (2026-12-12)

Build: [rust-core.md](rust-core.md), "The voice story of an import batch".

- **After an import the user can tell what the event was.** The story is its own note in `Розповіді`, linked to
  the import batch; the original recording lies beside it and the note links it as `![[….wav]]`.
- **Only the tidied text is kept**, no raw transcript.
- **Tidying is punctuation and readability only**: commas and full stops, sounds of thinking («е», «ну») and
  words said twice go. Meaning, words, word order and paragraphs never change, and there is no rewriting for
  style («нам не треба стилістично текст прикрашати»). It is done by fixed rules, and tests check that the
  words stay in their order. *(Spelling of his own names, a step of its own before the tidying: planned
  2026-12-25, see "Voice recognition learns his own words".)* A story he typed is tidied the same way when it is saved
  (2026-12-26, asked about it: «так і повинно бути»).
- **What was said only proposes.** Dates, places, people, events and aliases heard in the story make cards
  ("these photos are one event", "these fit event X"); nothing is joined until the user says yes, and only the
  photos he ticks. A no and the unticked photos are remembered.
- **Voice notes go first in the background queue**, before photos and videos («нотатки легкі»).
- **Battery**: as in "Background work and battery" below. The setting is «працювати й від батареї» on the
  archive tab; stories and voice notes run on battery too.
- **Matching words to pictures (CLIP)** stays in the plan.
## Encryption (2026-12-12)

- **Only transfers are encrypted**: files moving between devices, keepers or servers.
- **Stored files stay plain** in ordinary folders on every device and keeper, so standard apps open them as they
  are; Скриня holds no keys to anyone's stored data. Protection at rest is the device's own (screen lock, disk
  encryption). The user: «коли файли лежать на чийомусь вже девайсі, сервері… шифрування не буде, бо фактично ми
  свій архів робимо чисто обгорткою навколо звичайної папки».

## Background work and battery (2026-12-12)

- **By default background work runs only while the device is plugged in to power**: downloads, recognition,
  indexing. The user: «за стандартними налаштуваннями він завжди буде все це робити тільки коли пристрій до мережі
  під'єднаний.»
- **A setting allows it on battery** (relayed from the same call).
- **Voice notes are the exception**: they are always transcribed, on battery too. The user: «Голосовий від буде
  працювати постійно нормально.»

## Labels have no types (2026-12-12)

- **Labels are just labels.** The user: «"Я Люди" і "Я Події" - ми ж відмовилися від типізації міток» and «Всі
  мітки повинні автоматично втратити тип і стати просто мітками». No type or branch is shown anywhere.
- The old role stays in the archive only for the event engine and the proposal rules; it is never shown.
- Labels left with the same name are offered as a merge the user confirms («Об'єднати» / «Це різні»); nothing
  merges by itself, and colour variants are never candidates (rule of 2026-12-12).

## The filter is one formula field (2026-12-12)

- The user chose the formula field over condition rows and frames: labels and «і», «або», «не», brackets as
  chips in one field, a list of choices while typing, a palette beside it.
- No "reads as" line. The user: «саме поле і являється таким полем читається як, бо там зразу все це видно.»
- Only found files are shown, and «Нічого не знайдено» when there are none. The user: «Не знайдене мене не
  цікавить.»
- No extra buttons beyond the palette (his standing rule).
- Slices live in the «Пошук» tab as chips above the field, not in a tab of their own, a left column or browser-like
  tabs. The user: «не як вкладки в тому ж Google Chrome… а швидше як чіпи». The first chip is «Усі файли».
- A label chip starts with «#», a slice chip with a magnifier. The user: «якщо у мітки на початку чіпу стоїть
  решітка, то у пошукового запиту у зрізу буде на початку стояти лупа».
- Only the most used slices and labels sit above the field; a «Ще…» chip at the end opens all of them in a panel
  with its own search, under the chips on a computer and as a sheet from the bottom on a phone, with no separate
  window. The user: «в кінці списку цих найвикористовуваніших міток і пошукових запитів. Далі буде чіп, типу, з
  трьома крапками».
- A new slice gets a short name from its first labels, which the user can change before saving; renaming later is
  a double-click on the chip.

## The old app's pages move into the window (2026-12-12)

- **Port everything but the experiment** (the user, on the call: «інше переносить»). «Діагностика
  експерименту» is not carried over: "the experiment was just an experiment".
- **Setup installs from files the user downloaded.** Nothing is downloaded or checked on the network when
  the program starts (the old app checked Hugging Face on every start). Downloading inside the setup step is
  left for later.
- **Same rules as before.** Every label change in these pages is the user's own act or a proposal he
  confirms; the trash is never emptied on its own *(replaced 2026-12-25, see "The trash empties itself")*; the user's
  writes go first in the writer's line.

## Device check and the choice of models (2026-12-12)

The user: «автоматичні тести нового пристрою, аби автоматично обирати підходящі ллм/ші/алгоритми для завантаження
і подальшої обробки документів».

- **Скриня checks each device itself**: what it has (processor and its features, memory, graphics card and its own
  memory, free disk by the archive, battery) and a speed test of a few seconds on tiny inputs bundled in the
  program (matrix work on one and all threads, decoding a photo, writing and reading the disk, and a tiny ONNX
  model on the processor, CUDA and DirectML). No model is downloaded for it.
- **From that it proposes, job by job**, which model size, precision and place (processor or card, how many
  threads) and settings fit: speech, dictation, text on photos, faces, speakers, video frames; search by meaning
  and a language model are shown only for reference until they are in the program.
- **The test only proposes.** Where the models run changes only when the user presses «Прийняти» (all or one
  job) or picks another option. Nothing switches silently; a re-test that proposes something else is again only
  a proposal. This follows the project rule that nothing changes without the user («користувача вважаємо
  розумнішим за алгоритм»).
- **When it runs**: on the first opening on a device Скриня has not seen and when the hardware changes (the
  device's fingerprint: system, processor, threads, memory, graphics cards), never on battery and never while
  the window may not write to the archive yet; any time from the «Пристрій» tab or `skrynia-rs device test`.
- **Per device, in the data folder**: `<data>/.skrynia/device/<machine>.json` holds the last check, the proposal
  and what the user confirmed, so a laptop and a desktop on one archive each keep their own choice.
- **Before anything is confirmed the models run as they did** (the card where there is one, the processor
  otherwise). A confirmed place is strict: a model told to run on DirectML that cannot start there reports an
  error rather than quietly falling back to the processor.
- **On an NVIDIA card DirectML is the default** on Windows: it needs only the DirectML build of ONNX Runtime.
  CUDA can be faster but needs CUDA 12 and cuDNN; the test measures it when they are installed. Pascal cards
  (GTX 10xx) get full precision, since half precision is slow on them.
- **Planned, not now (the user, 2026-12-14: «Так і зробиш, документуй документацію на майбутнє»; «За
  замовчуванням Куда, якшо вона буде кращою для пристрою»):** on an NVIDIA card (his GTX 1070) Скриня gets the
  matching CUDA and cuDNN runtime itself, in the explicit setup step where models are downloaded (one button,
  into the data folder), and the device test measures it. **CUDA becomes the default on that device whenever the
  test finds it better there; DirectML is the fallback** when CUDA is not available or not better. Until this is
  built, DirectML stays the default because it needs no install. The user never installs anything by hand and
  never sees a version number or a path (rule of 2026-12-13). CUDA gains most on the big models (speech, search
  by what is in a picture), little on PP-OCR.

## A working app, from one branch (2026-12-13)

The user, after updating and not seeing half of what was discussed: «мені потрібен робочий застосунок, а не фвг зна
шо».

- **The working branch is the app.** Finished work lands in `docs/initial-design` (merged or pushed there) before it
  is called done, so updating the branch (`Запустити Скриню.cmd`) brings every finished feature. Work does not sit
  in open pull requests or side branches waiting.
- **Done means it runs.** Before work is reported finished, the window builds, all Rust and Python tests pass, and
  every page discussed is reachable in the window, checked on a real screenshot of it.
- **It has to look like one app**, not a pile of controls: familiar patterns, no extra buttons, one visual language
  across the pages (the user: «поки він не почне виглядати як додаток, а не як купа напханих елементів
  інтерфейсу»).

## Near-duplicates: two answers, and the archive learns from them (2026-12-13)

The user agreed to two separate answers on a group of similar files and to learning from them, without a button
that resets the learning («Не треба скидати навчання, інше роби»).

- **«Зберегти дублікати»**: these are copies, kept on purpose. The group goes to «Погоджені» and counts as
  intentional duplicates (this is the old «Це навмисно»).
- **«Це не дублікати»**: the search was wrong. The files stay as they are. The group leaves «Пропозиції», goes to
  no other tab and takes no room in the figures. The exact set is remembered (`meta` key `dups_different`, not a
  schema change) and never proposed together again: a later real copy of one of the files makes a group with
  that file only. A toast can take it back at once; later «Знову шукати дублі» in a file's «…» menu does.
  Files with the very same pixels get no such button.
- **Learning.** Each pair of a group gets six features (how alike the files look, seconds between the shots, the
  same camera, the ratio of file sizes, the ratio of pixel sizes, whether one was saved by another program). A
  logistic regression turns them into how sure the archive is that the pair is a copy. «Зберегти дублікати» and
  putting a file of a group in the bin teach "copies", «Це не дублікати» teaches "different"; it trains again
  after every answer, on this user's answers only. Until 20 answers the hand-set default weights are used, which
  keep every group the search finds. Only groups the model is sure enough about (≥ 0.5) are proposed, the surest
  first. Answers and weights live in the hidden service folder, `.skrynia/dups/learning.json` (since 2026-12-25 in the
  database: the answers with his other answers, the weights apart, [layers.md](layers.md)). Nothing is ever deleted or
  merged by itself.

## Dictation works like Telegram's (2026-12-13)

The user looked at how Claude, Telegram, ChatGPT, Apple, Gboard and Wispr Flow do voice input (notes:
`notes/voice-input-research.md` in the project files) and picked «Як у Telegram».

- **Live text.** Words appear as they are said; the newest are grey until the accurate reading confirms them.
  Confirmed text never changes.
- **What he touched is his.** The model rewrites only its own grey tail at the end. Words he typed into, or
  typed into the tail, are his and never rewritten; nothing is offered beside them, no buttons. New words always
  go at the end, never into the middle of his text.
- **Cleanup** stays punctuation and readability only (decided 2026-12-12); no automatic removal of filler words.
  *(Spelling of his own names: planned 2026-12-25, see "Voice recognition learns his own words".)*
- **Only he stops.** Silence never ends the recording; paragraphs are made once, after stop.
- **Language.** Shown and changeable during recording, kept for the next time; with «сама» each phrase finds its
  own language (not locked after the first phrase). A pick while speaking reads the current phrase again.
- **No voice commands.**


## Photo descriptions: the model is chosen before any download (2026-12-13)

The user asked for a way to pick the description model that downloads nothing first, never answers «no
choice», lets him take another model or add his own, and survives the models changing over the years.

- **Fit from size, not from a test run.** Each model in `skrynia-describe/catalog.json` shows «Піде добре»,
  «Буде повільно» or «Не влізе» and hours per 1000 photos, worked out from its download size and the
  device probe (as LM Studio does). Nothing is downloaded to decide.
- **Always a choice.** The smallest model (Qwen3-VL 2B) runs on the processor of any computer; a model that
  does not fit is shown greyed out, never hidden. The recommended one is preselected (on a GTX 1070:
  Qwen3-VL 8B, Q4_K_M), the rest are in the same list.
- **The list changes with the program.** The catalog is a small file shipped with each version. «Додати
  свою…» takes a Hugging Face name or link; the program reads the repository's file list, picks a 4-bit
  GGUF and its picture part (mmproj), and refuses a model that cannot see pictures.
- **One button installs** llama.cpp's server (pinned build, Windows for now) and the chosen model.
- **Descriptions without the archive's context.** The Rust job sends the picture alone: descriptions
  written with folders, events and neighbours' descriptions made frames of one folder read alike (see the
  third-tier note of 2026-12-08). The descriptions the Python archive wrote (step `describe`, version 1)
  are kept and searched.
- **The language is checked in code** (Russian letters, CJK, too much Latin); a bad answer is asked once
  more, and a still-bad one is kept with a `мова` mark.
- **The model leaves the card when idle.** It runs only while photos wait, on mains power (or with «працювати
  й від батареї»), and stops on pause, so games and other programs get the card back.

## Moving the old year/month folders: one button in the window (2026-12-13)

The user ran the one-time script «Перекласти в корінь» many times and it kept failing («задовбався його запускати
250 раз»). He asked for one round that just works with one press. The critic's list is in
`notes/ux-loop/flatten-critique.md` (project files).

- **One button, in the window.** While the open archive has files in old year/month folders, a bar at the top of
  the window says how many and offers «Перекласти». No path to type, no «так», no build. The bar shows
  «Перекладаю: X з N» while it works, then what came of it, and is gone once nothing is left. The
  `Перекласти в корінь (один раз).cmd` file now only opens Скриня.
- **Nothing breaks if it is cut off.** The whole plan (each file and its new name) is written to `meta`
  (`to_root_plan`, `to_root_at`; not a schema change) before the first file moves. Files move 300 at a time,
  and each group's paths change in the database in one transaction right after. Every file is looked at where
  it is now: at the old place (moved), already at the top with the same content (only the database follows;
  this also mends an archive left half-moved by the earlier script), or gone (left as it was). The next
  opening finishes a run that was cut off, by itself.
- **A held file does not stop the rest.** A file another program holds is tried a few times, then left in its
  folder. The answer says how many, and the next opening moves them without asking again (`meta` key
  `to_root_wanted`).
- **Names.** Own names first; only then ` (2)`, ` (3)`, never a number that is another file's own name.
  Paths are matched by file id and volume, so `\` in old paths is no trouble.
- **Folders.** `Thumbs.db`, `desktop.ini`, `.DS_Store` do not keep an emptied year/month folder. A folder with
  anything else in it stays, and the answer names it («У папці 2025 › 03 лишились твої файли»).
- **Background work** is held while files move (not shown as the user's pause) and goes on afterwards.
- **An archive moved to another folder or disk** still names its old originals' folder. When that folder is gone
  and `Оригінали` next to the archive holds the same files (sizes of the first few, content of one), the
  archive is pointed there when it opens. A copy whose recorded originals still exist elsewhere is refused in
  plain words, as before.
- **Schema 8** is one press too: when such an archive has old year/month folders, the window says so and its
  «Перекласти» makes a full copy of the base, brings the archive up and moves the files, with the same bar.
  Without old folders it is the plain «Оновити». The command line's `to-root` does the same. An older archive gets one plain sentence that it does not open here yet.
- Old files still go into one main folder under their own names, as decided. New files keep the folders they
  came from. The old Python app still files new imports by year and month, so the bar will come back if it is
  used to add files.

## 2026-12-13 — Selecting files: frame and labels of the selection

The user: dragging the left button over files did nothing; with files selected he could only add a label,
never choose one to take off.

- **Click stays as it was**: a click selects one file, a double click opens it (Quick Look), Ctrl/⌘ and
  Shift as before, arrows move the selection. A first try at «a click opens» (Google Photos) was undone
  the same day; the user: changing such a basic thing needs his word first.
- **The frame** starts on any empty place of a page with one list of files, or on a tile; tiles it touches
  are selected; Ctrl adds/takes away, Shift adds; near the top or bottom edge the list scrolls; Esc undoes.
  The click that ends a drag neither selects nor clears. A click on any empty place of the page clears
  the selection.
- **The selection bar lists the labels the selected files carry** (core page `selection_labels`): «×»
  takes one off (a «не» mark, «Повернути» undoes), «+» puts a label only some have on the rest, «3 з 5»
  says how many have it. Any label, not only the page's own. Files stay selected after a change, so
  several labels can be changed in a row; the page shows its files anew once the selection is let go.
- The same bar (labels, «Додати мітку…», «У кошик») now also shows in a folder.

## Interface rules and fixes from the 2026-12-13 chat

The user asked that everything agreed in chat be written here, so that the interface is checked against the docs
and nothing else (14:05). This entry collects what was agreed in the chat on 2026-12-13 and not yet written down,
and the fixes he asked for after testing the window that day. Where it differs from an older entry, it says which.

### Standing rules

- **Over all of these stands the base rule:** Скриня never changes his data by itself ([architecture.md](architecture.md),
  "Базове правило", 2026-12-25).
- **No paths, commands or installs shown to the user.** The user: «я дурний користувач, які нахрен шляхи і
  команди?» Either one press installs a thing, or the window says plainly that it is not available. This replaces
  «Setup installs from files the user downloaded» (2026-12-12): the setup step downloads what it needs with one
  press, and nothing is downloaded outside that step. Where he needs to know where a file lies (duplicates, the file
  card), the folder is said in his own words, «Фото › 2020 › Карпати», never a disk letter, a slash or a full path.
- **A basic behaviour changes only with his word, and the window says it once.** What a click, a double click or
  the wheel does is not changed without asking him first (the click was changed and put back on 2026-12-13). When
  such a change is agreed, the window shows one line the first time, for example «Тепер файл відкривається одним
  кліком». The user: «І ти навіть не сказав, що він тепер інакше працює».
- **A tab is never blank.** Its title, icons and layout show at once, and the data fills in. Tabs are prepared in
  the background while the window is idle, so switching is instant.
- **Back and forward work everywhere**: in every tab, screen and menu; by the window's own arrows, Alt+← and Alt+→,
  the mouse's side buttons and touchpad swipes. Going back returns to the same place in the list, not to the top.
- **Nothing applies by itself** (2026-12-12): every label added, merged or deleted by the archive is a proposal he
  confirms. «користувача вважаємо розумнішим за алгоритм». A colour variant (Shrike red) and its model (Shrike) are
  different labels and are never offered for a merge.
- **No extra buttons; familiar patterns** («не треба вигадувати велосипед»), as already recorded.

### The look: «Темна кімната»

He chose the «Темна кімната» design on 2026-12-13 (13:46): «майже в усьому беремо дизайн темної кімнати». The full
description with pictures is in `notes/design-loop/final/SPEC.md` (project files). In short:

- **The sidebar has two states only**: narrow (icons only, the name as a tip on hover) and wide (icons and names). It
  is switched by dragging its right edge and snaps to the nearer state; no button. The state is kept between runs.
  «Параметри» sits at the bottom.
- **A second panel** beside the sidebar in two tabs only (his ask 13:53): in «Папки» the folder tree, in «Мітки» the
  list of labels with a search of its own. It is about 240 px wide and can be collapsed; its width and state are
  kept. Other tabs have no second panel. The tree was there before (design-review.md) and is not to be dropped.
  *(Superseded 2026-12-24: one «Файли» tab with one panel that has two tabs, «Теки» and «Мітки» — see "Folders and
  labels on one page" at the end.)*
- The rest as in SPEC.md: floating search with slice chips under it, large month names, an even grid without
  captions, years in a strip of their own at the right, the file on black with «Відомості» at the right, the label
  page with a cover, findings as cards with «Так» / «Ні», a light and a dark theme.

### Looking at files

- **The file view's arrows stay put.** ‹ and › sit at the same place at the left and right edges of the view, half
  way down, whatever the shape of the picture. The user: «мені треба не на фотки дивитися, а на де ж там кнопка
  перемкнути далі… і знову грати в снайпера».
- **The wheel in the file view** (his proposal): over the strip of small pictures at the bottom, or over the black
  around the picture, it goes to the previous or next file; over the picture itself it zooms around the pointer.
  After the wheel has moved to another file, it keeps moving between files until the pointer has really moved or
  the wheel has rested for a moment, so a wide picture that lands under the pointer does not start zooming. He
  named this risk himself: «Це явно буде баг, так не повинно працювати».
- **The scroll strip at the right of the grid** works like any scroll bar: a press anywhere goes there, dragging
  moves the grid, the wheel over it scrolls. The years beside it are labels on it. «Прокрутка… працює через одне
  місце» is the bug this fixes.
- **«Усі файли» keeps the place.** Pressing it while it is already open changes nothing. Coming back to it from
  elsewhere returns to the same place in the list.
- **«Нотатки» opens on the list of the archive's notes**, newest first, the way «Мітки» shows labels and «Дублікати»
  shows duplicates. The user: «вкладка нотатки звучить так, наче… покаже всі нотатки зі скрині». A note opens with
  the cursor in it, ready for typing, and the microphone sits in the same field (2026-12-12 notes keep themselves).

### The search field

- **A chip closes with a large ×** at its right end, always at the same place on the chip, at least 24 px. The
  user: «Я тобі що, снайпер?» Backspace in an empty field removes the chip before it, as recorded.
- **A label above the field switches on and off.** The first press adds it to the formula and shows it as chosen;
  the second press takes it out. The same in «Ще…».
- **A saved slice can be taken back**: after «Зберегти зріз» a short note «Зріз збережено» with «Скасувати»; a
  slice chip's «…» has «Перейменувати» and «Видалити зріз». The button shows only when the field differs from the
  slice that is open.
- **A press on a label chip opens no panel.** The panel with the label's aliases («Шрайк · 4 файли · Закрити ·
  Інших назв ще немає») is dropped: he read it as «4 файли закриті, інших назв немає». This replaces «Clicking a
  label chip opens its panel» in rust-core.md. The aliases live on the label page.

### The label page

- **One page per label** (2026-12-08 hide toggle, 2026-12-09 tree block and item 15, the «Темна кімната» label
  screen): the cover and the label's files, its place among other labels, and its settings in plain sight, not
  hidden in a menu:
  - «Чутливе» (its files are kept out of export and shared links, their text is masked);
  - «18+» (its files are hidden while «Ховати 18+» is on);
  - «Показувати файли мітки скрізь» on or off, a visible switch. It replaces the menu item «Сховати з усіх файлів»,
    which he could not understand («де ж тоді перемикач показувати, не показувати?»).
- **«Інші назви»** are the label's aliases. On the page they sit under one plain line: «Слова, за якими теж
  знайдеться ця мітка. Їх бачиш лише ти.» They are edited in place on the page, not in a popup at the side.
- **Renaming** happens in place, in the same size and font as the name; only the name can be selected.
- **«Об'єднати з іншою міткою» offers existing labels only**, picked from a list with search. A name that is no
  label is not accepted. It never creates a label, so a merge can never become a rename. Merging into the label he
  typed by mistake was the bug he hit.
- **«Період»** (2026-12-08: a label's «з … по …» stops proposals outside it) must say what it is, or go. He read it
  as: «Що за період? Це що, місячні зберігати?» Open question for him: keep it as «Коли діє мітка: з … по …» with
  one line saying that outside these dates the archive does not offer the label, or drop it.
  *(Answered 2026-12-14: dropped, see "His answers of 2026-12-14".)*

### Duplicates and similar files

His words (14:03): «Покажи, що вони однакові… дублікати – це дублікати, а схожі так і назви схожими… Нормально це
зроби під один формат». This replaces the naming and the display of 2026-12-08 «Дублікати — один список». The
answers and the learning of «Near-duplicates: two answers» stay as they are.

- **«Дублікати»** are files that really are the same. The group says why: «Вміст збігається байт у байт» or «Ті
  самі пікселі, відрізняються лише дані файлу».
- **«Схожі»** are versions and frames of a burst. The group says why: how alike, «та сама камера, 2 с між
  кадрами», «зменшена копія». They are never called duplicates: not in a heading, not in «Невпевнено», not in the
  figures. Room taken is counted for each part on its own.
- **One card for every group**, on every tab and in «Невпевнено». Under each file: the name; «Папка: Фото › 2020 ›
  Карпати»; the date and where it came from («Знято 12 травня 2020»); the size; for photos and videos the width ×
  height in pixels, and for videos how long. What differs between the files of a group is marked. A bare year
  under a picture is not shown: «2020» there was the name of a folder and read as a date.
- Kept as agreed: the tabs «Пропозиції», «Погоджені», «Видалені»; «Зберегти дублікати» and «Це не дублікати»
  (the second not for files with the same pixels); learning without a reset; one group per content; a new copy
  brings its group back to «Пропозиції»; no "new" badge; the date added shown, newest first; «дублі X ГБ, з них
  навмисних Y».

### «Розповіді»

His complaint (13:45): the stories stand in one long column, the «Розкажи, що це за подія» button takes a sliver of
the screen and scrolls away, and nothing says what a "подія" is here.

- The page is not one long column. It is laid out like the other pages of files.
- The button to tell a story can be reached at any moment, on each batch, not only at the top.
- One plain line says what a batch or event here is, in his words of 2026-12-12 (a batch of files added together,
  described by voice).

- Built (round 3, 2026-12-13; pushed 2026-12-20 with one click to open): every import is a card in a grid, grouped by years and months, with the line «Кожна
  картка — файли, які ти додав за один раз…» under the title and the chips «Усі» / «Без розповіді». One click
  or Enter opens a card. Each card has a microphone that opens it and starts telling;
  an opened import keeps its header (back, title, «Розказати про ці фото») on top while all its files scroll
  under it. The word «подія» is not used on the page.

### Round 3 of the UX loop (2026-12-13, built; pushed 2026-12-20 under the one-click rule of 2026-12-15)

- **«Повернути» after every merge of two labels.** Whichever way two labels are merged (a finding, «Можливо, одне й
  те саме» on «Мітки», «Об'єднати з іншою міткою…» on a label page), the note that says so has «Повернути». It
  brings both labels back as they were: ids, names, aliases, settings and exactly their files. It is refused,
  with a plain line, once the kept label was changed again after the merge, so later work is never undone.
- **«Що нового».** When an update changes how something basic behaves (clicks, keys, layout), one line on top of
  the window says so in plain words until he presses «Зрозуміло». Each line is shown once.
- **One click opens, in every list of files and cards** (applying «One click opens a file on every device»,
  2026-12-15): tiles, «Знахідки», «Дублікати», «Розповіді», «Нотатки». Ctrl/⌘-click, Shift-click, the frame and a
  long press on a touch screen select. «Що нового» says it first: «Тепер файл відкривається одним кліком…». The
  2026-12-13/14 fixes for a double click under the selection bar are gone with it.
- **The one-time offer to move old «рік/місяць» folders** shows only on «Усі файли» and «Папки», has «Не зараз»,
  and disappears once the job is not needed.
- **Дублікати**: «Зберегти дублікати» on every group and «Це не дублікати» on groups that are not exact copies; each
  heading once, with its count; what differs between two files is said in words («інша дата», «інший розмір»),
  never by a bare sign; the folder is shown whole from the archive's own folder; a thumbnail opens on one click.
- **The viewer's panel**: labels look the same as everywhere («#Море»); the other files with the same labels are
  «З тими ж мітками: N файлів». «Відкрити в іншій програмі» keeps its icon until «Переглянути в» / «Редагувати в»
  (2026-12-15) is built; that is its own work, not this round.

### More fixes from testing the window (2026-12-13, 14:20)

- **Models are chosen in one place.** Each thing Скриня can recognise (text on photos, faces, speech, voices,
  photo descriptions, video and sound) is one row in Settings. The row shows the chosen model with its size and
  how it will run on this computer, and has one «Встановити». The device check's proposal stands first, marked
  «рекомендовано», and every row offers a choice, not only photo descriptions. «Пристрій» only shows what was
  measured. The block gets a name that says what it is (not «Можливості»), and each row says in one line what
  appears once it is installed.
- **Every input can be left.** «Додати свою…» and any other field that opens in place has «Скасувати». Esc, a
  click elsewhere and another tab close it too. A failed attempt never leaves the user stuck. The user had to
  restart the program to get out of it.
- **Nothing on «Пристрій» is accepted unless he presses it.** A list he has opened is never rebuilt under him.
  A choice is a set of options plus «Прийняти», not a dropdown that applies on change. The button says what it
  accepts. This restates the 2026-12-12 rule, which the window broke: «я просто з відкритим вікном вибору сиджу,
  воно типу обралося».
- **A finding is answered inside it.** Every finding, opened or in the list, has «Так» and «Ні» (and «Так, лише
  вибрані»). Its heading is one plain question that says what the archive thinks («Схоже, це та сама сумка на 3
  зйомках»). It opens at once, without counting every other finding again. After an answer the list stays where
  it was.
- **The graph map shows what really votes.** Colours and numbers on the map are the learned vote of the level a
  pair falls in, not the level's position on a ±99 scale. A graph with two levels must not look like «certain
  either way» (2026-12-09 item 14: every graph votes in −0.99 … +0.99). While the map builds, a visible spinner or
  progress bar shows. Names: «що це» becomes «тип файлу» so it is not confused with «вигляд»; «формат» becomes
  «формат і розмір»; files a graph knows nothing about are labelled so. A click on a point previews it; making a
  point the anchor is a separate act, with one line saying what the colours then show.
- **Settings say what each part is for**: «Фонова робота» (Скриня reads text, faces and speech in the background),
  the archive's folder, «Нові файли класти в» (where files he adds are put).
- **One size for the buttons of a bar**: the round «+»/«×» button has the same backing and icon size as the
  buttons next to it.

### Proposals from the archive (the user's test report, 14:28)

The user: «якщо у нас всі мітки одного типу мітка, то прибери оці… Це та сама річ на різних зйомках, це серія
відвідувань… Фотосесія чорного рюкзака. Так це подія? Ні… ми від подій відмовилися… Що з даними станеться, якщо я
натисну «да» чи «ні»?»

- **A proposal is only ever about a label.** «Знахідки» and every other place ask one of these and nothing else:
  put a label on these files, take it off some, join two labels, or keep files apart. No proposal names a kind of
  group: no «подія», «зйомка», «серія відвідувань», «та сама річ на різних зйомках», «відвідування». This follows
  «Labels have no types (2026-12-12)»; the event engine may still group inside, but its words never reach the window.
- **Every proposal says what «Так» and «Ні» do to his data**, in one line under the question, before he presses:
  «Так — на 99 файлів стане мітка «Рюкзак». Ні — нічого не зміниться, і це більше не пропонуватиму.» If the
  answer adds a label, the line names it.
- **The label a proposal adds has a short name he can edit before «Так»**: an existing label of these files when
  there is one, otherwise a short noun from what the files share («Рюкзак», a folder name). Never a long made-up
  phrase like «Фотосесія чорного рюкзака», and never a name that would repeat as «…2», «…3» for the next set of
  the same thing: the next set is offered the **same** label.
- **No parts he cannot change.** A proposal does not show its files cut into «відвідування 1, 2, 3». If the files
  really fall into separate parts, each part is its own proposal with its own label, or the parts are not shown.
  What he sees is exactly what «Так» will write.
- **His own labels win.** Files he already labelled are not re-split or re-asked under another name (2026-12-09:
  only his labels vote).

### The selection bar is the same everywhere

The user, with 6 documents selected: «тільки кнопка «Додати мітку», а не «Прибрати мітку», а не «Видалити файли».
На ПКМ теж нічого такого нема.»

- **Every place that lets him select files shows one and the same bar**: «Вибрано N», the labels the selected files
  carry with «×» each (and «+» for «3 з 5»), «Додати мітку…», «У кошик». A page may add its own buttons after these
  («Так, лише вибрані», «Відновити»), never replace them. This restates the 2026-12-08 entry «Select many files
  anywhere» and the 2026-12-13 bar entry, which the finding pages and others did not follow.
- **When the selected files carry no label, the bar says so** («Міток немає») instead of showing nothing, so he
  does not think removing was taken away.
- **The right-click menu offers the same**: «Прибрати мітку ›» with the labels the selected files carry, «Додати
  мітку…», «У кошик», besides «Відкрити».

### One window to look at a file (the user's report, 14:35)

The user: «зробив 2 окремих майже ідентичних вікна… для швидкого перегляду, швидка інформація, швидкі дії. А окремо
вже, якщо користувач захоче прямо редагувати… не для кожного файлу.»

- **One viewer for every kind of file**: photo, video, audio, note, PDF, DXF and anything else. It shows the file,
  its quick facts (date, size, W×H, folder, labels, text and speech found in it) and every action «Усе про файл» had:
  add and remove labels, «Знайти схожі», «У кошик», «Відкрити в іншій програмі» (*since 2026-12-15 two split buttons «Переглянути в» and
  «Редагувати в», see "Opening a file in another program"*), the strip of nearby files.
- **«Усе про файл» as a second page goes away.** Whatever it showed that the viewer lacks moves into the viewer's
  side panel. Links that led to it («Усе про файл…», the graph map's button) open the viewer.
- **Editing is a mode inside the same viewer, only for kinds that need it** (a note's text; later, pointing at a
  face on a photo). The mode hides the other buttons while it is on; there is no separate editing window.
- **Adding a label in the viewer works as anywhere else**: the same field with suggestions as the selection bar,
  «Enter» or a visible «Додати» puts it on, «Esc» or «Скасувати» leaves it. Removing is «×» on the label.
- **Nothing of the archive's inner markup shows**: no brackets, link marks or ids in «Що на фото» or any text.
- **Closing the viewer or going back returns exactly where he came from** (the same page, scroll place and
  selection), never to another tab or page.

### Every round is checked against the basic scenarios

The user: «щось лагодиш одне, при цьому ламаючи інше.»

- The list of basic scenarios that must always work is kept in the repository (docs/ui-scenarios.md). Every
  change to the window is checked against the whole list, not only against what it changed; a change that breaks
  a scenario is not pushed. As many scenarios as possible run as automatic window tests.

### How a merge or split proposal looks (the user, 15:30)

The user: «злити або розділити мітку зразу ж показувати, яка мітка була, які мітки пропонуються. І щоб прям наочно
було видно, які частини файлів були разом, стануть окремо чи були окремо, стануть разом… на екрані два набори
файлів… кожен набір підписаний окремо… Якщо у двох міток набори майже сходяться… поєднати в одну. Так не треба» (two
different labels are not merged).

- **One plain line says what is proposed**: «Розділити мітку «A» на «B» і «C»?» or «Злити «A» і «B» в одну?», with
  «Так» and «Ні» and the line that says what each does to the files (addition c).
- **Both file sets are on one screen at once**, side by side or one above the other, each with its caption:
  - split: the label as it is now («A», all files) and the two proposed parts («B», «C»), each set showing its files;
  - merge: the two labels as they are («A», «B») and the result («A», one set).
  He sees which files were together and will be apart, or the reverse, without opening anything.
- **The proposed names can be edited before «Так»**; for a merge he picks which name stays (2026-12-09 entry).
- **Files that belong to only one side are marked** (in a merge: files only in «B»; in a split: files that fit
  neither part), so the difference is visible, not only the counts.
- **A merge is proposed only when the two labels hold nearly the same files.** Two labels on different files are
  never offered as a merge (2026-12-09: «Merge only when two labels really repeat each other»); colour variants of
  one model never are.
- He can select some files in a set and answer for them only («Так, лише вибрані»), as on every proposal.

### Words for what the archive compares (15:16)

- The window never says «граф». Where it must speak of what the archive compares (the overview's «Голоси ознак»,
  the map of links), it says «ознака» (time, place, camera, look) and «група файлів». See the entry below,
  «Nothing but labels reaches him».

## The archive's job with labels: four checks, and nothing for files he already named (2026-12-13)

The user (14:46): «скриня не повинна пропонувати групувати файли, які вже згруповані… Скриня повинна сама шукати,
якому файлу не вистачає мітки, який файл навпаки з зайвою міткою. І оце об'єднувати, розділяти готові мітки.»
This restates the 2026-12-08 entry «"Точно так" — не 100%» (propose alike-but-unlabelled, doubt labelled-but-unlike),
the 2026-12-09 entry «The archive reviews labels from time to time» and plan stage 7, which the engine did not follow.

- **The main output of the engine is four kinds of label proposal**, all as questions he answers:
  (1) a file **lacks** a label its neighbours carry (look, time, place); (2) a file **carries a label it does not
  fit** (scored without that file itself, Confident Learning style); (3) two labels **repeat each other** → join;
  (4) one label's files **fall into two clear clumps** → split. Colour variants of one model are never join
  candidates (2026-12-12).
- **Files that already share one of his labels get no grouping proposal** (no new label, no "event", "same thing"
  or "series" over them). The one question left about them is (1): add that label to the few that lack it.
- **New groups are proposed only for files with no shared label**, compared as whole shoots, not single pictures.
- **Time, folder, format and camera are separate graphs and stay separate** (the user, 15:16: «вони кажуть різні
  речі»: a stretch of time, a place in the file system, a phone model). They say the same thing only on a pair that
  came in one import, in one folder (his 99 photos). So the archive discounts a graph only on such a pair, where it
  repeats the import (folder, format, camera, and a date that is only the copy date), never in general. Once his
  «Так/Ні» answers are enough, the weights are learned from them (a small model over the graphs' votes, which
  learns by itself which graphs repeat each other). Methods and libraries: notes/graphs-approach.md.
- **Nothing but labels reaches him** (15:16): no «зйомка», «серія», «подія», «річ», «відвідування» on cards, in
  titles, on the graph map or anywhere else he sees; graphs stay inside. He sees only: these files seem related,
  add a label; this file seems to lack label X; this file seems to have an extra label X; join or split labels.
  Restates «A proposal is only ever about a label» (14:28).
- **Being in the same place never makes files "the same item"**: the item check (files that show the same content
  in separate shoots) never uses place, so 20 landscapes from one spot are not offered as one item. Files from one
  place on separate days may still be offered as related, with a label name taken from his labels or the file
  names, never an item's name. Without his labels the archive cannot tell an item from its background, so the main
  road to "the same item" is his labels (a file lacking X).

## The four label checks are built (2026-12-13)

Built in the Rust core (crate skrynia-graphs, module labelcheck; cards in the findings page, answers in
skrynia-review). Measured on the simulated archive, 3 seeds: missing label 100 % right, 89 % found, none on
landscapes, screenshots or the party; extra label 4 of 4; merge 1 of 1 and none wrong; split 1 of 1 and the model
label left whole; a client's order label (files of many things) gets no card.

- **Missing label**: votes of the nearest labelled files by look. Proposed only when the vote is as strong as the
  label usually is for its own files and the file is as close to the label's files as they are to each other, so
  a shared background or place alone never proposes a label.
- **Extra label**: a small clump of a label's files that looks like another label and not like the rest of its
  own. A clump that one of his sub-labels already names is left alone.
- **Merge**: only when the two labels hold nearly the same files (the user, 15:30). Never for a colour variant and
  its model, never again for a pair he called different.
- **Split**: only when the label falls into two clearly separate parts and his sub-labels do not already name them;
  after his «Ні» it is not asked again until the label grows by a fifth.
- **His answers set how strict each check is**: many «Ні» to one kind of check make it ask less often.
- Every check is a proposal; nothing changes until he answers.

## Many signals, one rule for making them (the user, 15:37; agreed 15:58, built 2026-12-13)

The user: every metadata field (exposure, camera model, …) is its own graph, and this should have worked before; do
not copy his examples as a hand-made list of graphs; one graph with several mechanisms, separate graphs, or both;
avoid specifying them by hand each time. And (his words, recorded as he asked): a birthday may be moved a month to
a holiday; the date mechanism then says "different dates", the yearly mechanism says "one year apart", the people
mechanism says "the same person", and together that is a hint.

- **Found in the code:** exposure, aperture, ISO, focal length, white balance, lens and flash are not read from the
  file at all (only time, camera, software, GPS, rotation); the «формат» graph mixes the file type and the
  resolution; the calendar comparisons exist only in the series search, as a hand-made list of exact matches.
- **Recommendation (not built until he agrees):** one graph per field, made automatically for every field the
  archive reads. Inside each graph, the ways to compare come from the field's type, the same for every field of
  that type (Splink comparison levels; Deep Feature Synthesis): a category compares same / different / unknown with
  a rarity adjustment; a number compares same / near / far on a ratio; time compares closeness at several scales
  and the calendar cycles (time of day, day of week, day of year, step in years) as circular distances; a vector is
  calibrated on random pairs of the archive; text compares same / same stem / next number / similar letters. (The
  earlier idea that a cycle votes only when the two times are far apart is dropped: the user, 15:58, wants every
  scale to vote; see the next section.) Weights are learned (from the archive first, then from his «Так/Ні»), so a useless comparison falls to
  about zero by itself.
- **Recurring things** (birthdays, holidays, yearly trips) are found between groups of files, not single pairs:
  each group has a fingerprint (day of year, year, day of week, people, look, place); every comparison adds a weak
  vote and a missing one adds nothing, so a date moved by a month only loses one vote (as the Kodak recurring
  events method scores its signature). A label packed into one week of one year is a clear sign; a label spread
  over all years (a person's name) says almost nothing about recurrence. What he sees is only a label proposal:
  these files seem to lack the label that the same kind of group carries in other years.
- Sources and details: notes/graphs-approach.md, section 8.

## All graphs vote, and three known methods put the votes together (the user, 15:58–16:07; built 2026-12-13)

The user: every graph votes, one per metadata field, one per time scale, one per label; agreement between
different witnesses rightly adds up (ten shots of one bag in one folder at one time are surely one set; a PNG edit
or an unrelated note among them should come out as the odd one); no hand rules about which graph may vote; which
graphs repeat each other is learned. He asked for the methods people already use and for all three combined: per
field agreement (as record linkage does), fusion of several similarity graphs (as is done for patients with tests,
scans and genes), and learning from his «Так/Ні».

- **The combined design** follows Affinity Network Fusion (Ma & Zhang 2017, a simpler form of Similarity Network
  Fusion, Wang et al., Nature Methods 2014): one similarity graph per view, fused with weights that are learned
  from labelled examples, then a short walk over the fused graph's neighbours before the files are grouped.
  In the archive:
  1. **Each graph votes** as in Fellegi–Sunter record linkage (Splink): its vote at each level is log(how often
     that level appears for files that belong together / for random files), learned from the archive. Votes add.
  2. **Each vote counts by a share** between 0 and 1 (weighted naive Bayes, Zaidi et al., JMLR 2013). Before he
     answers anything the share comes from the archive: a graph whose vote rises and falls with others' (same day,
     same month, same season …) is the same witness heard again, so its share is 1 / (1 + its positive
     correlations with the others). No graph is named in any rule.
  3. **Shared neighbours** (the SNF/ANF step): each file keeps its ten closest files by the fused vote; a pair whose
     neighbourhoods overlap gets support from a two-step walk. That support is one more graph, «спільні сусіди»,
     with its own learned vote and share (as collective entity resolution adds neighbourhood similarity,
     Bhattacharya & Getoor 2007).
  4. **His answers** fit the shares by logistic regression, pulled toward the archive's own shares, as the dedupe
     library learns field weights from a person's yes/no on pairs. Every «Так» / «Ні» on a label proposal is kept as
     pairs of files (the file against a few files that carry the label; «add a label» to a group: pairs inside the
     group). From ten answers on, they count.
  5. **Graphs that vote almost the same on almost every pair** (correlation ≥ 0.95) are reported with the result:
     either his labels lie on the same files, or the same data is read twice.
- **New graphs:** exposure, aperture, ISO, focal length, white balance, flash, lens, exposure mode, metering and
  exposure bias are now read from the camera's data; «формат» is split into file type, resolution and file size;
  the calendar votes at every scale (hour of day, day of week, day of year, month, season, year, decade); each of
  his labels on at least two files is a graph. Each field's comparison comes from its type (number: same / up to
  1.2× / up to 2× / further; name: same and rare / same and common / different).
- **On the test archive** (three simulated archives, notes/graphs-quality.md): the old eight graphs found shoots
  with F1 95 but split nothing by day. With every graph and no answers the archive groups by day (F1 against
  days 90, against whole shoots 60): many graphs together say "same day, same light", and only he can say whether
  a three-day import is one set or three. With 150 of his answers it learns his meaning (F1 against shoots 88).
  Pairs shown as surer than 99 %: 45 % before, 31 % now, and those are right 100 % of the time (98 % before). The
  four label checks do not use these votes and are unchanged.
- The old eight graphs and plain adding are kept only for the check against the Python program.
## The same file twice: asking when adding, copies and links (the user, 2026-12-13 16:13)

The user (his words, shortened): Скриня is a shell over an ordinary folder, so when he adds a photo that the archive
already has, it asks as an ordinary system does: «Пропустити, замінити, зберегти обидва». The first file stays
untouched; the second gets «(2)» in its name. If the files are only similar, it says they are similar and what
differs. If two identical files lie in different folders, it asks him: keep one, or both; renaming makes no sense
there, they already lie in different folders. A name clash happens only when he moves a file between folders. Use
the copies and links decided before (the 2026-12-12 call: a copy is a real copy; a link is Скриня's own small file
that Скриня shows as the file itself, every place of the file marked equally, the original too).

**How others do it (checked 2026-12-13):**
- Windows 8 and later: a short choice (replace / skip) and a detailed one that shows both files side by side with
  picture, date and size, the newer and larger marked; no choice is made for the user, an unanswered file is
  skipped and nothing is lost. «Keep both» names the new one `name (2)`. macOS Finder: Keep Both / Stop / Replace,
  «Apply to all». GNOME Files: Skip / Replace, rename under «more», «Apply this action to all files».
- Lightroom Classic skips suspected duplicates on import (same original name, capture time and size); Apple
  Photos asks «Import / Don't import» for items already in the library; digiKam renames or asks; Immich shows
  duplicates afterwards and the user picks what to keep, nothing goes on its own.
- Obsidian silently adds a number when a note is moved into a folder with the same name. Git LFS keeps a small
  text pointer (`oid sha256:…`, `size …`) in place of a file: the model for Скриня's own link.
- Sources: learn.microsoft.com «Designing the Windows 8 file name collision experience»; helpx.adobe.com
  Lightroom Classic import options; docs.immich.app duplicates utility; bugs.kde.org 389195;
  forum.obsidian.md topic 5171.

**The rule:**
1. Adding a file runs as before for every file with no clash. The files with a clash are not put in the archive
   yet; when adding ends, one window lists them, one question per file, with both files in the one card format
   (name, folder in words, date, size, W×H, what differs marked). Nothing is chosen for him; closing the window
   skips the rest, and nothing is lost: the source is only read.
2. **The same name in that folder, other content** («Там уже є файл з такою назвою»; the card says «Схожі» and
   what differs when the pictures look alike): «Пропустити» / «Замінити» / «Зберегти обидва». «Замінити» puts
   the old file in the bin (it can be put back from «Кошик»), the new one takes its name. «Зберегти обидва»:
   the old file stays untouched, the new one is `назва (2)`.
3. **The same name, the same content** («Цей файл уже лежить тут»): «Пропустити» / «Зберегти обидва» (a
   second copy, `назва (2)`). No «Замінити»: there is nothing to replace.
4. **The same content in another folder of the archive** («Такий самий файл уже є в архіві: Папка: …»):
   «Не додавати» (only the one already there stays) / «Зберегти копію» (a real second file in this folder) /
   «Додати посиланням» (Скриня's link here, the file itself stays where it is). No renaming: the folders differ.
5. **The same content waiting in the bin** («Такий самий файл лежить у Кошику»): «Пропустити» / «Дістати з
   Кошика сюди» (the file leaves the bin and lies here, under this name).
6. A «Так само для решти» switch answers the rest of the same kind the same way.
7. **Moving inside the archive** (when moving between folders is built): the same question as rule 2 or 3 at the
   moment of the clash. In Explorer the system asks by itself; Скриня never overwrites a file.

**Copies and links:**
- A copy is a real file on disk, read-only like every original, with its own name. The archive keeps one record of
  the content and remembers every place (`extra_places`, a table added beside schema 9 without changing it).
- A link is a small text file next to the others, named `назва.jpg.skrynia`, readable by a person: the first line
  says it is Скриня's link, then `name`, `oid sha256:…`, `size`, `where` (the folder the file lies in). Скриня
  shows it as the file itself and opens it as the file; outside Скриня it is a small text file and the real file
  stays where it lay. Every place of a linked file carries the same small arrow mark, the real one too: the places
  are equal in his eyes.
- Removing a copy or a link from a folder removes only that place: a copy goes into the hidden bin folder on disk
  (never emptied by itself; *since 2026-12-25 a copy leaves it as any file there does*), a link file is only a pointer. The real file stays.
- Files added before this rule keep how they were shown («та сама, що в …»); only new additions ask.

**Not decided yet (ask him before building):** links between spaces and devices. (Links when the real file goes to
the bin: decided 2026-12-14, below.)

**For the «Дублікати» page (built by the page's own builder):** a copy or link he made on purpose is not a duplicate
to clean: it belongs in «Погоджені» with «навмисна копія» / «посилання», never in «Пропозиції».

## Links when the file itself goes to the bin (the user, 2026-12-14 05:53)

His words: «Якщо звичайне посилання, то тоді треба давати діалог користувачу при видаленні такого файла. Типу
пропустити цей файл. Відповідно, ми ж можемо обрати один файл без посилання, інший файл, котрий має посилання на
нього, видалити їх разом і відповідно програма один з файлів видалить без проблем, а про інший файл видасть діалог.
Пропустити файл чи видалити разом з посиланнями.»

- Putting files in the bin (Delete, «У кошик» in the bar, the viewer, the pages): files without links go at once,
  as before. A file that has Скриня links gets one question each: «У файлу «…» є посилання», saying where the file
  lies and in which folders its links are, with «Пропустити цей файл» and «У кошик разом з посиланнями». With more
  such files, «Файл N з M» and «Так само для решти таких файлів (N)». Esc or a press outside keeps every file with
  links where it is; the others still go.
- «У кошик разом з посиланнями»: the file goes to the bin, its link files leave the disk, and its folders show no
  link to it. The archive keeps the links' records, so taking the file out of the bin puts its links back where
  they were (at the next free name if something else lies there now). Nothing is lost by the answer.
- Removing a link itself (a link tile selected, Delete) still removes only that link, with no question.
- Copies are real files and are not asked about here; a copy stays when the original goes to the bin.

## «Дублікати» are the same bytes; the same picture in another file is «Схожі» (the user, 2026-12-14 05:53)

His report: a pixel animation saved as GIF and one frame of it saved as PNG were shown as «Дублікати», though the
formats and sizes differ. Rule: «Дублікати» means the very same content byte for byte (in Скриня that is one record
shown in several folders). Two different files can at most be «Схожі», and the card says what differs.

- The duplicate search still finds files with the same pixels, as sure as before (no model doubt), but such a group
  stands under «Схожі». Its card says «Картинка та сама до крапки, але це різні файли», then what differs: «інший
  формат: GIF і PNG», «різний розмір файлу», and for a GIF that only the first frame is compared. «Це різні файли»
  is offered for it like for any similar group.
- The «Дублікати» part of the page holds only the same bytes in several folders.
- The adding question (same name, other content, same pixels) says «Картинка та сама, але це не той самий файл».

## His answers of 2026-12-14

His message of 2026-12-14 (morning) answers four open questions and adds two rules. The duplicates questions in
the same message (a GIF and one of its frames as PNG called duplicates; what a link does when its file goes to the
bin) belong to the duplicates work and are recorded there.

### The core works with no AI at all

His words: «наша скриня повинна працювати добре взагалі без будь-яких моделей штучного інтелекту. Тобто, як
звичайне сховище, де мітки ставить користувач самостійно, розкладає по папках самостійно… якщо наша скриня – це
обгортка навколо звичайної теки на пристрої, то агенти, штучні інтелекти… LLM, оце все, це вже обгортка над
скринею, котра тільки допомагає з базовими функціями скрині… щоб ядро скрині працювало без проблем, без штучного
інтелекту взагалі.»

- **Two layers.** Скриня is a shell over an ordinary folder. Its core is the store: files in folders, his labels,
  search and the filter by name, type, date and label, the viewer, the bin, duplicates by bytes, the journal.
  Everything that uses a model (faces, text on pictures, speech, descriptions, the look of a picture, any LLM or
  agent) is a second layer over the core that only helps with what the core already does (proposes labels, fills
  text to search). No step of the core waits for, needs or asks for a model.
- **With no model on the device** the window opens, adds files, shows, searches and filters them, takes and gives
  labels, moves files to the bin and back, and finds identical files; a part that needs a model says only that it
  is not set up, with its one button (the 2026-12-13 rule: never a path or a command).
- **Checked 2026-12-14:** the window scenarios (rust/ui-tests) run on a test archive with no model installed at
  all, and the core tests run with no model either.

### «Період» on the label page is gone

His words: «період на сторінці мітки взагалі прибрати цю функцію, вона мені щось зовсім не подобається.» The
item «Коли діє мітка…» left the label page's «…» menu, the core no longer accepts it, and a period saved before is
ignored: every file may be proposed any of his labels again. (A label made a «подія» still keeps its first and
last date for its own page; that is not a limit on proposals.)

### Merging labels: he names the label

His words: «Стосовно того, щоб пропонувати перейменувати мітку, не треба. Просто якщо програма пропонує злити
мітки… окрім кнопки «Злити» повинно бути ще текстове поле… порожнє. Куди користувач впише нову назву. Воно
обов'язкове… не можна злити мітки, поки не вписав… в цій назві повинні зразу пропонуватися у випадаючому списку ті
мітки, що зливаються, навіть коли нічого не написано… при кліку на поле зразу випадає список з цими мітками. І
користувач або напише нову назву, або обере існуючу мітку.»

- **No rename proposals.** Скриня never proposes to rename one of his labels.
- **Every proposal to merge labels** (in «Знахідки»: «Злити «A» і «B» в одну?»; on «Мітки»: «Можливо, одне й те
  саме» and «Мітки з однаковою назвою») has the same two things: an empty name field and the button «Злити».
  «Злити» stays disabled until the field has a name. The other answer stays beside it («Ні» or «Це різні»).
- **The list under the field:** a click on the field (or moving into it with Tab) at once opens a list of the
  labels being merged, even while the field is empty. Typing narrows the list; a typed name that is none of them
  shows first as «нова назва». The keys are those of every list in Скриня: ↑↓ move, Enter or Tab take the line,
  Esc closes the list; with the list closed, Enter is «Злити».
- **The name he gives** is the merged label's name. A name that another label (not one of those being merged)
  already has is refused with one line («Мітка «X» вже є. Дай іншу назву або вибери одну з міток, що
  зливаються.»), so two labels of one name never come from a merge.
- «Об'єднати з іншою міткою…» on a label's own page is his own action, not a proposal, and is unchanged.

### Groups of files: nothing until the archive is sure, and always from all graphs

His words: «поки модель в чомусь не впевнена, нічого мені не пропонувати. Як буде впевнена, тоді нехай пропонує…
мені нема сенсу ділити мої дані не за днями, не за місяцями, не за чим. Мені потрібно ділити зразу за всіма
можливими графами… і день, і місяць, і камера, і формат, і купа всього іншого. Мене не цікавить розділення на
тільки по одному з графів… По одному з якихось графів я і сам зможу пошукати документи і об'єднати їх в одну
групу.»

- **This replaces the default of 2026-12-13** ("with every graph and no answers the archive groups by day"): there
  is no default grouping, by days or by imports.
- **Before the graphs are taught** (step 4 of "All graphs vote": at least ten pairs, with both a «так» and a «ні»
  among them, from his answers and from his own labels, below) Скриня proposes no group of files at all: no «Поставити мітку на N файлів?» for a
  group, no related files across shoots, no series. Proposals made earlier that he has not answered go away with
  the next grouping (and are not shown meanwhile); groups he named stay his labels.
- **Once taught,** a group is proposed only when all the graphs together are sure of it: the mean of its files'
  probability of belonging with the others of the group is at least 90 % (`weigh::SURE`). The groups come only
  from the fused vote of every graph (each field, each time scale, each of his labels), never from one graph.
- **What still asks before that:** the four checks of his own labels (a label missing on files like its others, a
  label that seems extra, two labels on nearly the same files, a label that covers two things) do not group files
  by themselves and keep asking; their answers are what teaches the graphs.
- **His own labels teach first, with no button pressed.** Waiting for answers alone would be a dead end (no
  proposal, so nothing to answer). The labels he sets himself are already answers: two files that carry one of his
  labels are a «так», two labelled files that share none of his labels are a «ні» (files with no label say
  nothing). A bounded, even sample is taken (at most 40 pairs inside one label, 300 of each kind); an answer he
  gave about the same two files wins. In those rows the label graphs themselves are left out, since they would
  only repeat the answer: the other graphs (time, folder, camera, format, look …) learn what his labels mean. So
  once he has put a label on a few files, the archive starts learning; with nothing labelled and nothing
  answered it proposes nothing. On the made-up test archive (examples/graphs_quality.rs, `COMBINE=1`): with a
  label on a third of the shoots and no answers, shoots are found with F1 84 % (60 % with nothing, 88 % with 150
  answers); labels of things across shoots (like «Шрайк») leave it at 60 %, not worse.

### After a change the page stays where it was

His words: «Після видалення перезавантажується сторінка, це незручно. Треба зробити так, аби сторінка безшовно
оновлювалася… після цього сторінка прокручується на самий верх… це стосується не тільки видалення, а багатьох
дій… коли мітки додаю, теж оновлюється сторінка і прокручується вгору.»

- **The rule:** after any change on a page (files to the bin or back, labels on and off, a label renamed, merged
  or hidden, a proposal answered, a folder forgotten, a person named) the page is drawn again in place: nothing
  goes blank, nothing scrolls to the top. What was at the top of the window stays there (the first file that is
  still on the page, or the first card); the selected files stay selected.
- **«Усі файли» and a search** ask the core once for as many files as were shown and replace the grid at once;
  before, the grid was read again from its first page and scrolled to the top.
- **A folder** is drawn again in place after files go to the bin; before, it was opened anew with an empty shape.
- **A double click on a file near the bottom of the window** opens it even though the selection bar comes up
  under the pointer after the first click (his rule of 2026-12-13: one click selects, a double click opens);
  before, the second click fell on the bar and opened «Додати мітку…».
- This is a change of basic behaviour he was told about with the change.


## His labels first; the archive's labels only over them (the user, 2026-12-14 13:15)

His words: «бачив баг з тим, що я обирав купу фоток, натискав додати мітку, а потім по цих же фотках ходив, і ця
ж мітка стояла як запропонована… LLM-ки це ж тільки обгортка навколо архіву… Мітки користувача на першому місці…
мітки автоматичні повинні бути обгорткою над мітками користувача, а не навпаки… мітки ті, що ставить користувач,
вони записуються просто як 100% так чи 100% ні, просто в окремому місці… А архів вже буде в іншому місці, в інший
граф записувати… Архів вже може записувати, що оця мітка користувача поставлена з такою-то впевненістю. І свої
мітки з такою-то впевненістю.»

- **The rule:** what the user says about a file is the source of truth and is kept on its own: «так» or «точно
  ні», nothing else (no confidence, no model). Everything the archive works out (its own labels, its questions,
  proposals and suggestions, the graphs, and how sure it is about his labels) is a separate layer over his, and
  never writes into his store. With no AI at all his labels are all there and work (see «The core works with no AI
  at all» above).
- **How others do it, and we follow it.** Label Studio keeps the people's *annotations* apart from the model's
  *predictions*: predictions are read-only, and a person accepting one makes a new annotation from it
  (labelstud.io/guide/predictions). digiKam shows an unrecognised face's suggested name only as «Unconfirmed»; no
  tag is assigned until the person confirms it (bugs.kde.org 423386). Lightroom's keyword suggestions are a panel
  beside the photo's keywords, not keywords. So in Скриня: his answer is written into his store, and an
  answer to the archive's question removes that question; the archive's guess is never turned into his word.
- **Where it is kept (schema 10).** A new table `user_labels` (file, label, «так»/«ні», when, set or confirmed)
  is his store. The rows the pages read (`file_labels`) still carry a copy of each of his statements; the
  database itself keeps that copy an echo of his store and refuses any other attempt to create, change or
  re-attribute a statement of his. The archive may keep its own confidence on that copy; whether it is «так» or
  «ні» only he decides. His labels also teach the graphs (see «His own labels teach first» above); that is the
  archive reading them, never writing them.
- **The upgrade.** An archive at schema 9 (or 8) is upgraded only through «Оновити архів», after a full copy of
  its database is written next to it. Every statement of his is copied into his store one for one; the labels of
  unknown origin from the Python years («Звідки ця мітка, невідомо») stay as they were, waiting for his «так»;
  nothing in the archive's layer changes. Checked by a test that compares every row before and after.
- **The bug he saw.** His archive has labels of the same name (the page «Мітки з однаковою назвою» lists them
  until he merges or keeps them). «Додати мітку» on many files sent only the name, and the name went to one of the
  twins while the archive's question stood on the other, so the files showed «Озеро» twice, once as a question.
  Now a label put on by name goes to the label of that name the files already carry, and the archive's question,
  proposal and suggestion about that label on those files go at once. The same holds whatever way he puts a label
  on: on one file, on many, from a label page, by answering a question, or by merging labels.
- Nothing changes in how he works: the clicks, keys and pages are as before. What he sees: a label he puts on
  shows as his at once, with no question mark next to it.


## Paging in the viewer: one draw per file (the user, 2026-12-14 15:27)

His words: «При перелистуванні фоток у вікні перегляду таке враження наче наступна відмальовуєтся миттєво, а тоді
наново малюється… чи можна процес гортання зробити значно плавнішим і швидшим?»

- **The cause.** Each step put the small preview on the stage (at its own small size), then asked the core about
  the file, then put a new picture element there that was not decoded yet, so WebKit painted it empty or in parts
  and then again. The strip under the picture was also made anew at every step, so its squares blinked. Window
  scenario S43 showed it: two draws per step, the second one a picture not ready.
- **How others do it, and we follow it.** PhotoSwipe loads the next two and the previous picture ahead
  (`preload: [1, 2]`, photoswipe.com/options) and shows a small placeholder at the picture's size until the big
  one is there. MDN: `img.decode()` resolves once the picture «is decoded and is safe to be appended to the DOM»;
  insert it only then to avoid the empty picture (developer.mozilla.org, HTMLImageElement.decode).
- **What Скриня does now.** The viewer keeps five pictures: the one shown, the next two, the one before and the
  one just left, loaded and decoded ahead in the direction he goes; their facts are read ahead too. A picture goes
  on the stage only once decoded, in one step. When it is not ready yet (the first one opened, or arrows held
  down), its small preview stands in at exactly the size the picture will have, and the sharp picture takes its
  place in the same spot. The strip keeps its squares and only moves the outline. On closing the viewer the
  pictures read ahead are let go.
- Reading ahead never makes the page behind the viewer draw itself again, and the window never waits for it (the
  rule of 2026-12-12 01:08).
- **Nothing basic changes:** clicks, keys, the wheel and the layout work as before.


## Pictures on the screen: small ones stay sharp («спершу кратне збільшення, тоді згладжене зменшення») (the user, 2026-12-14 16:01–16:07)

His words (voice call): «картинку збільшуємо до потрібного… до кратного розміру, а тоді зі згладжуванням її
зменшуємо»; «малі картинки будуть розтягуватися на весь екран. Але в обох режимах… будемо застосовувати…
механізм»; about the gallery: «там же ж теж піксель-арт розтягувався і в мило перетворювався. Так що треба і там
застосувати цей прийом»; «Запиши.» He rejected finding pixel art by its look and rejected doing it by labels:
the same way of drawing holds for every picture.

- **One setting, two positions** (in «Параметри», not a new button in the viewer). How a file opens:
  1. **By default:** a picture larger than the screen shrinks to fit; a smaller one stays at its own size
     («не розтягувати… залишати в оригінальному розмірі»).
  2. **«Розтягувати малі на весь екран»:** a larger one shrinks to fit, a smaller one is stretched to fill the
     screen.
- **How any picture is made larger, in both positions and everywhere** (the viewer, the grid, lists, the strip,
  cards, «Дублікати», PDF pages once they are drawn as pictures): first enlarged by a whole number of times with
  no smoothing (each pixel becomes an n×n square, n the smallest whole number at or above the needed scale), then
  made smaller to the exact size with smoothing. So a pixel-art picture keeps hard, even pixels at any size, and a
  photo looks as it did. Making a picture smaller stays the ordinary smoothed drawing.
- **Zoom by hand stays smooth and continuous**, as for any photo («мені не треба, щоб воно скакало… 2x, 4x…»):
  the wheel, + and − change the scale a little at a time, and each scale is drawn the same two-step way.
- **How others do it, and we follow it.** The libretro «sharp-bilinear» shader (used in RetroArch and mpv
  setups for pixel games) does exactly this: «scaling the image up with nearest neighbor to an integer multiple,
  then scaling down/up with bilinear». CSS `image-rendering: pixelated` alone gives uneven pixels at scales that
  are not whole numbers, and smoothing alone gives «мило»; the two steps together give neither. In the window it
  is done with a canvas: `imageSmoothingEnabled = false` for the whole-number step, then smoothing on
  (`imageSmoothingQuality = "high"`) for the step down (MDN, CanvasRenderingContext2D.imageSmoothingEnabled).
- **Small previews.** A picture that is small in pixels shows in the grid as the file itself, not as its JPEG
  preview (JPEG blurs pixel art before any scaling).
- No detection of pixel art and no labels for this (he rejected both).
- **How it is built** (rust/crates/skrynia-app/ui/sharp.js). The viewer draws only the part of the picture that is
  on the screen into a canvas over the stage, at every scale where a picture's pixel is wider than a screen pixel
  (a small one filling the screen, a zoom, a screen with Windows scaling), in the same frame the picture is put in;
  below that the picture is drawn as before. Every other picture in the window (tiles, the strip, cards) gets, once
  loaded, a copy enlarged by a whole number with no smoothing, which the window then smooths down to the tile.
  The setting is kept by the window on this computer, like the wide or narrow side menu.
- **PDF:** the viewer does not draw PDF pages yet (a PDF shows its text). When it does, the pages go the same way.
- **Nothing basic changes:** clicks, keys, the wheel and the layout work as before; what he sees is sharper small
  pictures.

## Labels are found by any word, a part or a slip (the user, 2026-12-14 18:08)

His words (voice call): «мітки, коли шукаєш мітки. Там немає фузі пошуку. Бо в мене є, наприклад, мітка
Crystal Plus Hester, і коли я починаю писати Plus, мені програма нічого не знаходить… Воно шукає ті чіткі збіги з
першої до енної літери.» Not a switch («Та який перемикач?»): the search itself finds more.

- **Everywhere a label is looked for by typing** the same rule holds: the search field, «Додати мітку…» (the
  selection bar and the viewer), «Об'єднати з…» on the label page, the name field of a merge proposal, the «Ще…»
  panel, and the archive's folders offered beside labels. Aliases from a label's note are matched too and only
  their plain text is shown, never brackets.
- **How it finds, best first** (as fzf, Sublime Text, VS Code's quick open and Helix through the `nucleo` matcher
  do it — tiers, so the obvious hit always leads):
  1. the whole name; 2. the name's start; 3. every typed word starts some word of the name, in any order
  («plus», «hes crys» → «Crystal Plus Hester»); 4. the text inside the name («lus»); 5. the letters in order with
  gaps, from three letters («crstl», «cph»), scored like fzf (bonus at word starts and for runs, a cost per gap;
  letters picked from the middle of far words, «ytr», are not a hit); 6. a slip, from three letters: one letter
  off a word, two for words of eight letters and more, a swapped pair counting as one («Hetser», «plsu»).
  Inside a tier the name as written comes before an alias, and both before the same word in the other alphabet
  («плюс» still finds «Plus», «Shrike» finds «Шрайк»).
- **Case and accents do not matter**: «CRYSTAL», «crystal», «Café»/«cafe» are one. Cyrillic letters keep their
  marks («й» is not «и», «ї» is not «і»). Signs between words do not matter («Crystal+Hester» = «crystal hester»).
- **The keys stay as agreed** (2026-12-12): ↑↓ move, Enter or Tab take a line, Space never takes one, Esc
  closes, Backspace in an empty field removes the chip before it; the search field's first line is
  «Шукати "<text>"» and Enter there still searches the text. In «Додати мітку…» a label is highlighted (and so
  taken by Enter) only when it was typed whole or from its start — by its name, an alias or the other alphabet; a
  label found by another word, a part or a slip shows in the list and waits for ↓, so Enter still makes the
  typed label. The only change he meets: an alias or the other alphabet typed from the start now highlights its
  label in «Додати мітку…» (before, only the name's own start did).
- **The UI never waits**: the lists filtered in the window (merge name, «Ще…») match at once in the window with
  the same tiers; the label lists from the core come as before, off the window's thread.
- Built: `skrynia-slices::find` (tiers, `nucleo-matcher` for the letters-in-order step), used by
  `Index::suggest` and the folder lookup; `findTier` in `app.js` for the window's own lists. Tests: core
  `labels_are_found_by_any_word_a_part_or_a_slip`, window scenario S47.

## Links between files, hidden folders and work after the window closes (the user, 2026-12-15 17:24–17:40)

His words: «скриня повинна повідомляти, якщо користувач хоче видалити фотку, а згадування є в інших нотатках, в
інших документах. Це, да, повинна. Не тільки якщо в Obsidian нотатку вбудована, а і в інші.» Then: «Окей, тоді
індексацію будемо проводити, да, який файл де згадується.» Details in
[spaces-and-devices.md](spaces-and-devices.md), 1.24.

- **Скриня keeps an index of which file mentions which file.** A file does not know who points at it, so Скриня
  remembers it. The index is filled during the parse Скриня already does when a file is added or changed (the
  same way Obsidian keeps its backlinks), so deleting never means reading every document again: it is one look
  into the index. First formats: Markdown (`[[name]]`, `![[name]]` and ordinary links with a path), HTML (pictures
  and links with a path), Word documents with a picture inserted as a link to a file. Other formats later
  (Excel links to other books, `.lnk` shortcuts, `.m3u` playlists and the like). A picture copied into a `.docx`
  lives inside that file and is not a link: nothing to warn about.
- **Deleting a file that other notes or documents mention shows a warning naming them**, for any program's
  files, not only Obsidian's. It goes with the question agreed on 2026-12-14 for Скриня's own links (see "Links
  when the file itself goes to the bin").
- **A link by bare name that two files now share counts as pointing to both**, and deleting either one warns.
  (Obsidian allows the same name in different folders and then picks one by itself.)
- **References that Скриня writes itself carry only the file name while the name is unique, and get a path once
  a second file with that name appears**, as Obsidian does. The user: «Це прикольна реалізація, мені
  подобається.»
- **Each device keeps its own index** of every file (name, place, links between files) and keeps it current from
  the system's change reports and change journals, so that the index never misses a file that is physically
  there. The user: «щоб база знала про всі наявні файли і відсутні». Once keepers and travellers exist, devices
  tell each other what changed and fetch new versions; until then each device indexes alone.
- **Скриня skips every hidden folder except its own `.skrynia`**: it does not index them, show them or touch the
  files in them. It may only notice that such a folder exists (`.obsidian`, `.stfolder`, a OneDrive mark) to warn
  once that another program or sync works on this folder. The user: «щоб вона в ті теки не лізла, нічого там не
  дивилася, не чіпала. Користувачу не показувала.»
- **Two syncs on one folder, or another program changing the same file at the same moment, are the user's
  responsibility.** Скриня expects hand changes anyway (the folder is the source of truth), warns about the signs
  of another sync, and does not block anything.
- **Background work goes on after the window is closed.** Closing the window does not stop recognition, indexing
  or transfer.
- **No tray or menu-bar icon.** The user: «таке налаштування повинно бути тільки в налаштуваннях без іконки в
  треї», because the tray is already crowded and Android has nothing like it. Pausing background work and quitting
  Скриня fully are in Settings only. On Android the system requires a visible notification while an app does long
  work in the background (a foreground service), so there Скриня shows a notification while it works.
- **«Тримати на пристрої» for a file, a folder, a label or a file type** (17:50, voice call). His words: «щоб було
  це налаштування як для окремих файлів, так і для теки всередині… нашого сховища… так і для окремих міток, і…
  для окремих типів файлів. І ми якраз тоді зможемо по дефолту вімкнути… всі типи текстових файлів. А далі вже
  користувач розбереться.» Default: every text file type is kept on the device; the user changes the rest, for
  example keeps one folder always on the device. Widens "keep offline" (spaces-and-devices.md 1.13), which was per
  folder only.
- **To do in code (not done here):** `skrynia-import` skips folders whose names start with `.` and
  `$RECYCLE.BIN`, but not Windows folders hidden only by the hidden or system attribute; those must be skipped
  too. Check that the core never reads `.obsidian` and other dot-folders anywhere else either.

## Opening a file in another program: «Переглянути в» and «Редагувати в» (the user, 2026-12-15 17:55, voice call)

His words on the call (read back to him; he answered «Записуй»): «Перейменувати треба буде кнопки: переглянути в
і редагувати в… одна велика кнопка, візуально одна, але логічно дві… поряд стрілочка… обрати конкретну програму. А
переглянути в буде зразу конкретна програма… при першому запуску або при першому виборі нового типу файлу… зразу
запускає фактично клік на оцю стрілочку».

- **The one «Відкрити в іншій програмі» button becomes two: «Переглянути в» and «Редагувати в».** Viewing and
  editing a file often want different programs (a gallery to look, a photo editor to change).
- **Each is a split button**: it looks like one button but has two parts. The main part opens the file at once in
  the program already chosen for that file type in Скриня (Скриня keeps its own choice per type, apart from the
  system's default). The small arrow beside it opens the list of programs, to pick another one.
- **When no program is chosen yet for the type** (first run, the first file of a new type), pressing the main part
  does what the arrow does and shows the list; the program picked there becomes the choice for that type.
- The buttons stand wherever «Відкрити в іншій програмі» stood (the viewer, the file's menu).

## What travels with the space and what stays on the device (the user, 2026-12-15 call)

His words: «мітки, да, треба тоді тримати в теці всередині нашого сховища, тільки цю теку не показувати в дереві
в скрині. А от інші всі дані, SQLite базу або щось інше там таке, оце треба зберігати ззовні від нашої теки.» He
agreed at 18:10: «Да, думаю, так і робимо.» Details: [spaces-and-devices.md](spaces-and-devices.md), 1.25.

- **Labels live in a folder inside the space** and travel with it to the user's own devices, whatever copies the
  folder. Скриня does not show that folder in its tree. Labels never go to other people's spaces by themselves.
- **The database, previews and cache live outside the space folder**, one set per device, never copied by a sync.
- **Open:** hidden dot-folder or visible folder for labels; `.md` or an own extension that opens Скриня on the
  label's page (not important now, his words). Visible `.md` files would show in Obsidian as notes.
- **Needed in code before two devices share a space:** write which label is on which file into the space (a journal
  of labels; today it is only in `skrynia.sqlite`; not done yet), and move `skrynia.sqlite` out of the space folder
  (built 2026-12-24, "The database, previews and models live on the device: how it is built").

## One feature for the user, a different inside on each device (the user, 2026-12-15 20:29, typed)

His words: «функція може далі відображатися і працювати ідентично з точки зору користувача, але всередині… для
Windows воно повинно підтягувати одні моделі, для Linux інші, для iPhone ще якийсь інший варіант… ми все одно
повинні відштовхуватися від того, що цей пристрій може… Якщо на Mac цього взагалі не можна, ну от на те нам і
модульність… такого модулю взагалі не буде». Background: `notes/cross-platform-code.md`.

- **Every heavy feature is a module with variants per device.** Video, speech, OCR, faces, photo descriptions and
  any later model: the user sees one feature with the same buttons and the same result on every system. Inside,
  the device check picks the variant that fits this device: which runtime build, which model build, which size.
- **The choice goes by what really works, not only by what the hardware has.** A variant that does not work on a
  system is never offered there, even when the hardware looks right. His example: Linux with an NVIDIA card, where
  the CUDA build is not available, gets a build that does not rely on CUDA.
- **Size by memory.** Only models that fit the device's memory are offered; a weak device (a phone or a weak
  computer, whatever its system) is not offered a model that needs more memory than it has.
- **No variant fits → the module is not offered on that device.** The app says the feature is not available on
  this device, with no instructions (his rule «я дурний користувач»).
- **Hardware Скриня cannot read counts as weak.** Where the device check cannot see memory, card or power, heavy
  modules are not offered there, so heavy work never runs on battery by accident; light work (indexing) runs as
  usual. On macOS the hardware and the battery can be read (the system tells them); today's code just does not
  read them yet, so this is a fallback, not the plan for Mac.
- **Back and forward work everywhere** (his earlier rule, repeated): the mouse's side buttons, touchpad and phone
  swipes, the keys, so a wrong tap is undone by «назад» on every device.
- **One click opens a file on every device** (the user, 2026-12-15 20:35, his answer «Один клік скрізь»). This
  replaces «a click selects, a double click opens» (2026-12-13 14:00, «Click stays as it was» and the double-click
  fix of 2026-12-14 above). A click (a tap on a touch screen) opens the file; selecting is Ctrl/⌘-click or
  Shift-click, the frame, or a long press on a touch screen. The same on Windows, Mac, Linux and phones. As the
  rule «A basic behaviour changes only with his word» says, the window says it once the first time: «Тепер файл
  відкривається одним кліком». `docs/ui-scenarios.md` S2 changes with the code.
- **Paths to originals** (his ask «з шляхами розберися»): reworked together with moving `skrynia.sqlite` out of
  the space (previous entry), so each device keeps its own paths and the shared folder holds none.

## Скриня only wraps the folder; tools are built in (the user, 2026-12-15 22:38, typed)

His words: «Скриня стежить за конкретною текою завжди. Яка вказана на пристрої. І вона з нею працює… ми нічого ні
звідки самостійно не збираємо. Ми є обгорткою над звичайною текою.» And about ffmpeg: «Ми одну свою скриню
будуємо… тоді замінити програму на бібліотеку».

- **On every device, phones included, Скриня works with the folder set on that device and nothing else.** It never
  collects files from other places by itself (no import from the iPhone Photos library or any other store). If the
  user sets the phone's own photo folder as the space, that is his choice, with whatever limits the system has
  there. On iPhone the camera keeps photos in the Photos library, which is not a folder, so there is no photo
  folder to set; a space there is a folder in the Files app. This replaces the proposal in
  `notes/cross-platform-docs.md` A1.
- **Скриня is one program.** Tools it uses today as separate programs (ffmpeg for video, llama.cpp's server for
  photo descriptions) are to be built into Скриня as libraries, so nothing separate is started; phones (Android 10+,
  iPhone) do not allow starting separate programs anyway. Not built yet. Each stays a module with variants per
  device (entry above).
- **Work in the background is not a rule.** Скриня works while the system lets it run (iPhone decides itself,
  Android 15 stops long work after 6 hours a day); there is nothing to decide here.

## Next step for «Схожі»: matching by local features, no AI (the user, 2026-12-16 05:16, typed)

He sent a short video about SIFT and answered the proposal «Запиши в документацію». **Planned, not built.**

- **Today.** «Схожі» compare a fingerprint of the whole frame: dHash, at most 5 bits of 64 apart and the same
  proportions (`skrynia-import/src/dups.rs`, `SIMILAR_MAX`, `ASPECT_TOL`); the adding question uses at most 10 bits
  (`skrynia-app-core/src/conflicts.rs`). A cropped copy, a rotated photo, a copy with a frame or text added, or the
  same thing shot from another angle is missed.
- **The step.** Local-feature matching from the SIFT family: points found in each picture with a short binary
  description each (ORB, or the close AKAZE), matched between two pictures, then checked for one geometric
  transform with RANSAC. It finds such pairs after a crop, a turn or a change of scale. It is plain code with no
  model, so it belongs to the core that works with no AI (rule of 2026-12-14). SIFT itself is not needed.
- **Only on candidate pairs, never all pairs** (same principle as `docs/self-organizing.md`, "Never all pairs").
  Candidates come from cheap signals the core already has: the same folder or import, close in time, the same
  camera, a looser dHash. With CLIP present its near neighbours are added; without AI the feature check still runs
  on the other candidates. It runs in the background after the cheap checks, on previews, below the user's own
  work, like any heavy work.
- **The result stays a proposal.** A pair found this way goes to «Схожі» (never to «Дублікати», which stay the
  same bytes), with the card saying why in plain words, e.g. «Той самий кадр, обрізаний» or «Те саме з іншого
  ракурсу». It is only proposed: «Це різні файли» / his Так–Ні answers teach the weights as for every similar pair.
- **Nothing changes for him on the screen.** No new button, page or setting; clicks, keys and layout stay as they
  are. Only more pairs appear under «Схожі», with their reason on the card.
- **Library, to confirm when building.** Скриня is one program (rule of 2026-12-15 22:38), so a pure-Rust library
  goes first: `imageproc` (FAST corners and BRIEF descriptors with matching) or rust-cv `akaze`, with `arrsac` for
  RANSAC. The `opencv` crate (ORB, `findHomography`) is the fallback; it links the native OpenCV library, which is
  heavier to carry to every device. The choice is measured on his archive (finds vs. false pairs, time per pair).
- This also gives the existing plan of `docs/processing.md` (geometric check, «RANSAC — застосування») its first
  use without CLIP.

## Several spaces in one window: one tree, search follows where you are (the user, 2026-12-16 16:48, typed)

He read the options in `notes/multi-space-options.md` (project files): switching one space at a time (Obsidian,
Apple Photos, Lightroom Classic), one window per space, all spaces in one window (digiKam, Immich, VS Code
multi-root, Google Drive), one shared database for all spaces (digiKam). He picked all spaces in one window:
«Ну, значить, так і запишеш. Що будемо робити третій варіант… дерево одне буде». This settles the open part of
«Space switch» (2026-12-10) for three or more spaces and replaces its header switch, and it carries out «One window
over several archives» (2026-12-09). **Decided, not built.**

- **One tree.** In the «Папки» tab every space is one top-level folder, its root, shown first; expanding it shows
  its folders. His words: «кореневі теки сховищ будуть відображатися в папках першими. Тоді їх вже розкриваєш, інші
  папки видно».
- **Search scope follows where he is.** Inside a space's folder (its root or any folder below it), search covers
  that space only. At the common root above all spaces, with no space or folder of a space chosen, search covers
  all spaces at once. No separate switch for this.
- **The search field shows where it searches.** All spaces: the plain magnifier. One space: that space's emoji with
  a small magnifier at its bottom right. The root of the searched space is also highlighted in the tree (he said
  «і те, і інше»).
- **Every space has an emoji, chosen when the space is made.** Making a space always asks for one. Two spaces with
  the same emoji: nothing is done; he can change one if it matters to him.
- **Скриня carries its own emoji set** so an emoji looks the same on every device (Android, Apple and Windows draw
  emoji differently, and one missing on a system shows badly). The picker offers only emoji from that set.
  **Proposal for the set (not decided):** Noto Emoji (Google): pictures under Apache 2.0, fonts under SIL OFL 1.1,
  colour SVG and PNG, no share-alike. Fallback: Twemoji (the maintained jdecked fork, Unicode 17): graphics CC-BY 4.0,
  needs a credit line in «Про програму». OpenMoji is not proposed: CC BY-SA 4.0 (share-alike) and its colour font is
  alpha. Скриня ships only the part of the set offered for spaces (a few hundred SVG files), not the whole font.
  Sources: github.com/googlefonts/noto-emoji, github.com/jdecked/twemoji, openmoji.org/faq.
- **Each space keeps its own database** (in the device's app-data folder, 2026-12-15); search asks every space's
  database and puts the answers together (SQLite can attach several databases to one connection). Labels with the
  same name in two spaces stay two labels; one word finds both (2026-12-09). Learning (graphs, weights from his
  Так/Ні) stays per space.

**Hiding spaces from the search over all spaces:** a setting of the device (settled 2026-12-16 16:57, see "Settings
belong to the device" below). On the phone he may search all spaces and on the computer only some.

**Same file in several spaces:** settled 2026-12-16 16:57, see "The same file in several spaces" below.

**Open (from the research, not asked yet):** with only one space, whether its root folder is shown or its folders
straight away.

**Added 2026-12-19:** moving between spaces on the side panel (two-finger swipe and buttons) and the all-spaces
view, which is this common root, on by default and switchable off — see "Switching spaces, the all-spaces view,
and file versions as history".

**Ideas for later, not decided** (phones are far off; this changes the basic layout, so nothing is built and the
current sidebar with «Папки» / «Мітки» stays as decided on 2026-12-13):

- He likes Obsidian's left panel (folder tree on any screen, switchable to the label list), but on a phone it is
  awkward: one hidden panel, pulled out from the left, opens on whatever tab was last used, so he has to switch
  every time.
- His idea: each panel (folders, labels, …) gets its own tab on the left edge: a circle half hidden behind the edge.
  Tapping one pulls out exactly that panel. When the panel is out, the circles sit centred in the gap between the
  panel's edge and the screen's edge, at the top; the empty part of that gap below them closes the panel on a tap.
  A «close» circle may sit at the bottom of the gap as a hint, but the whole gap closes the panel.
- On the computer the same panel with the same tabs; it may stay open or hide the same way, behind the strip of the
  window's tabs (settings, search over all files, folders, labels) instead of the screen's edge, for more room.
- Another way to think about for phones: a back-swipe chain as in Telegram (file → panel → another panel → main
  screen → the phone's home screen).

## Settings belong to the device (the user, 2026-12-16 16:57, typed)

His words: «я думаю, всі налаштування для конкретного пристрою… Якщо колись з'явиться налаштування, котре потрібне
для всіх пристроїв одночасно, тоді просто будуть окремі блоки… що ці налаштування впливають на всі ваші пристрої».
**Decided, not built.**

- **Every setting in «Параметри» is kept per device by default**, on that device only. His examples: recognition
  models (each device supports different ones, stronger or weaker, or none), the theme (system on one device, always
  dark or light on another), which spaces are hidden from the search over all spaces (all spaces on the phone, only
  some on the computer).
- **If a setting for all his devices ever appears**, it goes into its own block (or tab, if there are many) in
  «Параметри», which says plainly that it applies to all his devices because it belongs to his account. Today there
  is none.
- This is about the Settings window. What belongs to a space itself (its name, emoji, keepers, the label folder)
  travels with the space as before (`docs/spaces-and-devices.md` 1.5, 1.25). A device's role (keeper or traveller)
  is still that device's setting, which may be changed from another of his devices (1.18).

## The same file in several spaces (the user, 2026-12-16 16:57, typed)

His words: «це фактично вони і не дублікати, і не копії… може таке може бути, що в 2 просторах лежить один і той
самий файл, але з різним контекстом… видаляти автоматично його точно ні, пропонувати, що ой, як погано, у вас тут
зайва пам'ять займається, теж ні». **Decided, not built.**

- **A file with the same bytes in two or more spaces is neither a duplicate nor a copy.** It may carry a different
  context in each space. It is never removed automatically and never offered for deletion; nothing says it wastes
  room.
- **On a traveller** it is downloaded once and shown and opened from every space it is in.
- **On a keeper** it stays as it is in each space folder (each space is an ordinary folder).
- **«Дублікати» gets a separate tab** listing files that are the same across spaces, only to look at, so he can
  decide himself whether he needs them there. Duplicates inside one space keep the rules of 2026-12-12 and
  2026-12-14.

## Deleting in a shared space: like a group chat (the user, 2026-12-16 17:12–17:14, typed)

**A direction, not built, no code.** He proposed it and answered the assistant's reply «начебто те, що я сказав, те,
що ти сказав, начебто мені все подобається. Так що записуй». It answers the question he raised at 16:57: who decides
whether a file leaves a shared folder, when an admin may not exist or not want the job («я не хочу бути там адміном…
мені це просто не цікаво»), the others are not at home with technology, people do not vote, and some press «OK» on
any window without reading it.

- **Spaces read like a messenger.** A shared space is like a group chat; a private space is like «Збережене» (saved
  messages) in Telegram or WhatsApp; the list of spaces is like the list of chats. There are no one-to-one chats:
  a space for two people does that job. The user: «з месенджерами всі знайомі».
- **Each file belongs to whoever brought it** («сам приніс — сам забрав»).
  - **Its author** may delete it **for me** (hidden only in his Скриня; the file stays for everyone else) or **for
    everyone**.
  - **Any other member** may only hide it for himself. He cannot delete another member's file for everyone.
  - **An admin**, if the space has one, may delete any file for everyone, and may give a file back to someone who
    hid it («Я хочу, щоб ти його знову бачив»).
- **The admin sees a list of files nobody needs**, at its top: files their author hid for himself long ago (he can
  no longer delete them for everyone, since he lost sight of them), and files with a quiet mark such as «приховали
  3 людини». **No real voting** — people do not vote; the mark only helps the admin decide.
- **A file with no author** — put into the folder outside Скриня (Explorer, Syncthing, a phone's gallery) — is
  nobody's: only the admin may delete it for everyone; members may hide it for themselves.
- **A space without an admin** (his parents' space, for example) is fine: files everyone hid simply stay in the
  folder; they only take disk space.
- **The rules hold only inside Скриня.** Anyone can still delete a file through Explorer or another program, so the
  space's trash (spaces-and-devices.md 1.4) and the keepers' copies of deleted files (spaces-and-devices.md 1.8) stay required.
- **Proposal, not confirmed (the coordinator's, not in either message):** no pop-up when someone else deletes a
  file; a quiet «Видалено іншими» list in the trash instead.
- Google Drive's shared folders work close to this: only the owner deletes a file for good, others remove it only
  from their own view (said in the assistant's reply, not checked again here).
- **Still open:** how this meets roles (1.10, 2.8: admin / member / viewer, all equal at first), who becomes admin
  of a new shared space, and how «for me» interacts with «Save to mine» (1.20).

## Every change in the journal carries its author, from day one (the user, 2026-12-16 17:17, typed)

The assistant asked whether the journal should record the author of every change from the first day; he answered
«Да, давай». **Decided, for the two-devices step; not built.**

- **Order of the next steps** (the assistant's message he answered): (1) several spaces in one window (decided
  today), (2) two of his own devices — the database moves out of the space, labels go into a journal inside the
  space (`docs/spaces-and-devices.md` 1.25, 2.1), (3) other people — shared spaces with the group-chat model
  (entry above).
- **Each journal entry records who made the change: the user and the device.** Who added a file, who set a label,
  who removed one, and so on. While there is one user it is always him; when his parents join, nothing is redone
  and his old files never turn into «nobody's». This is what lets «сам приніс — сам забрав» work later.
- **A user is a key on the device, not an account with us.** No password and no registration on our side
  *(2026-12-28: a password of his own space, checked by its keeper, is another thing; see "Each space has its own sign-in,
  run by its keepers")*. His second device is added by QR code or words (`docs/spaces-and-devices.md` 1.7) and becomes
  "him" (his key);
  another person is invited into a space and comes with their own key. The optional account of 1.7 (with the paid
  services) does not change this.

## A file nobody brought, hidden by everyone, goes to the trash (the user, 2026-12-16 17:17, typed)

**A direction for shared spaces, not built.** His words: «якщо всі користувачі такий файл приховують для себе,
тоді, можливо, є сенс автоматично удаляти такий файл… Можна перенести його в кошик».

- A file with no author (put into the folder outside Скриня) that **every member** of the space has hidden for
  himself is moved to the space's trash by Скриня itself.
- The trash then follows the usual rules (`docs/spaces-and-devices.md` 1.4): *(since 2026-12-25)* files leave it after the
  time or over the size chosen on the device, 30 days unless chosen otherwise.
- A file that has an author keeps the rules of the entry «Deleting in a shared space: like a group chat»: others
  only hide it, and it stays.

## Everything outside the folder is a connector (the user, 2026-12-19, voice call)

**A direction, decided, not built.** He agreed on the call («Ну, начебто логічно», «Значить, теж додати в
документацію»). It follows two earlier rules: the core works fully without AI, and Скриня only wraps the folder.

**What the core does and does not do**
- The core works with the space folder on this device and nothing else. It never opens a network connection.
- Everything that reaches outside the folder (other devices, clouds, backups, export) is a **connector**: a
  separate add-on that runs on top of the core.
- Without any connector Скриня still works fully on one device.

**What a connector is**
- A small module written for Скриня's own interface. A connector for some other program cannot be put into
  Скриня; each one is written for Скриня.
- The heavy part (talking to a cloud, encryption, compression) comes from ready, proven libraries; the connector
  is a thin layer between them and Скриня.
- Examples: Скриня's own device-to-device transfer, Dropbox, Google Drive, a backup to S3-compatible storage,
  export. One S3 connector covers many cloud storage services at once, because they all accept the same S3
  requests.

**Permissions and the manifest**
- Скриня has **one open set of permissions**, the same for every connector, ours included. Examples: read files,
  write files, see the change journal, use the trash, know the keepers, use the network.
- Each connector carries a **manifest**: what it does and which permissions from that set it needs.
- Before a connector is turned on, the user sees that list in plain words and agrees to it. One button turns it
  on. No paths, commands or "install X somewhere" are ever shown.
- A connector gets only what its manifest lists and the user agreed to. Nothing more, and no hidden extra
  rights.

**How a connector runs**
- Each connector is a **WebAssembly module run in a sandbox inside Скриня**. It is not a separate program: phones
  do not allow starting other programs (iPhone forbids it, Android limits it), and the rule is the same
  experience on every system. The same module runs on Windows, Mac, Linux, Android and iPhone.
- The sandbox gives the module nothing by itself; it can reach files, the journal or the network only through
  the permissions it was granted.
- A connector runs on a schedule or when something changes in the space, within what the system lets
  Скриня do in the background.

**Our own transfer is a connector too**
- "We build our own transfer" (`docs/spaces-and-devices.md` 1.6) means **we make it ourselves**, not that it
  lives inside the core. Device-to-device transfer (keepers and travellers, trash, journal with authors) is our
  own connector, shipped with Скриня and turned on with one button.
- It has **no privileges**. It asks for more permissions than others, through the same door and the same
  manifest. So anyone can write an equal connector, and ours proves the door works.

**Rules a connector that syncs should keep** (the same as the space rules)
- Changes go field by field; when two edits meet, the newest wins and the old value stays in the history.
  (For a whole file the same holds: see "Switching spaces, the all-spaces view, and file versions as history".)
- A delete that comes from elsewhere moves the file to the trash, never erases it.
- A mass change or disappearance is not passed on without his word (2026-12-30, planned: "A brake on mass changes", at the
  end of this file).
- Data that leaves the device is encrypted in transit (rule of 2026-12-12).

**Risk**
- A connector with wide access could leak private files. The permission list must be honest and easy to
  understand, so the user knows what he agrees to.

**Not decided here:** the list of permissions itself, how connectors are found and updated, and who may publish
them.

## Switching spaces, the all-spaces view, and file versions as history (the user, 2026-12-19, voice call)

Asked «Записати це в документацію?», he answered «Да, я думаю, записуй». **Decided, not built.** Details:
`docs/spaces-and-devices.md` 1.27 and 2.12.

**Switching spaces**
- On the side panel he moves from one space to another with a **two-finger swipe**, and with **buttons** that do
  the same, for anyone who does not know about the swipe.
- With **two or more spaces** there is an **all-spaces view**. It looks like one more space, and its search covers
  the data of every space at once. It is the common root of the one tree decided on 2026-12-16 ("Several spaces in
  one window"): standing there, search covers all spaces. Nothing new is added to that decision; this is how he
  reaches it.
- The all-spaces view is **on by default** and can be turned off in «Параметри». Like every setting, it belongs
  to the device.
- Open: the look of the buttons (a familiar pattern, nothing invented), where the all-spaces view stands among the
  spaces, and how the swipe works on a phone.

**File versions are history, not copies**
- His worry: keeping both versions side by side makes too many copies and too much data, above all with heavy
  photos and video; he was not sure per-file versions are needed at all.
- **No separate per-file versioning.** The space's change journal already shows what happened to each file and is
  where going back is done.
- A version of a file appears **only when two devices or people changed the same file**. The folder always holds
  **one** file, the newer one. The other version goes **silently into the history** (no copy next to the file, no
  question) and comes back with **one click**.
- **Text fields** (a description, a label's text): the newest edit of each field wins; the old value goes into
  the history. Labels on a file still merge.
- **"Newer" is decided by the order in the change journal, not by the devices' clocks.**
- In a shared space **every history entry carries its author** (user and device, see "Every change in the journal
  carries its author, from day one"), so he sees who changed a file and can bring his own version back.
- **Only keepers keep the history**; travellers do not download it. When space runs out, the oldest versions go
  first, the same rule as the trash.
- **This replaces** the 2026-12-11 rule "two different edits keep both versions and the person chooses"
  (marked above, and in `docs/spaces-and-devices.md` 1.14 and 2.2 (3)). "Never overwrite silently" now means
  "nothing replaced is ever lost". "An edit beats a delete" and "labels merge" stay as they were.

**Open, not decided: another sync program on the same space**
- If he runs some other folder-sync program on a space while Скриня's own transfer also runs there, the two
  conflict.
- Hiding the folder is rejected: it breaks "Скриня is a wrapper over an ordinary folder".
- Idea: recognise the marker files that known sync programs leave, as a first line; also notice files arriving
  between devices that our transfer did not carry. Then pause our transfer for that space and tell the user.
- His doubt: Скриня cannot recognise every program. The safety net holds either way: nothing is overwritten
  silently (replaced versions go to the history) and deletes go to the trash.

## Three grouping fixes from the clustering comparison (the user, 2026-12-23 21:12, typed)

He read the comparison (notes/clustering-compare.md) and answered «Так, роби правки». Before that (19:52) he
restated the rule the comparison had to follow: the archive does not split files by dates, by things or by any
other single field; it looks at everything at once. A date, a thing or a person is reached through its own label
(«натисну на мітку конкретної дати… конкретної речі»). This is the 2026-12-13 rule («Nothing but labels reaches
him»; «All graphs vote… no hand rules»; time, folder, format and camera are separate graphs). **Built.**

- **The rhythm step is removed.** After the votes, the code glued parts into "outings" by the archive's own pause
  rhythm alone, so time decided on its own over the other graphs: files of different things shot the same day
  were put together (pair precision 100 → 82 on the test archives). Now every part (a group without chains, where
  all graphs vote) stands on its own, and proposals are made from parts. Time stays one graph among the others.
  This supersedes the 2026-12-08 entries «Two levels: shoot / outing» and «Level 1 «зйомка» by the archive's own
  pause rhythm». The outing question's time levels (the long-pause level of the time graph) are a vote, not a
  cut, and stay.
- **"The same content in separate parts": a plain threshold.** Two parts are linked when their mean looks are
  more alike than the archive's own bar (as before: the 97th percentile of the cosines between parts, never
  below 0.8). The extra condition "each is the other's nearest, among the three nearest" is removed: a thing shot
  three times or more has more than one close neighbour, so the condition split it. Parts above the bar are joined
  into one proposal through any link, not only when every two of them pass the bar: light differs between shoots,
  so not every two parts of one thing pass it (measured on all photos of a thing: before 75, threshold with
  "every two linked" 85, threshold with joining 97, and nothing was joined wrongly). The bar is high, so this does
  not chain different things on the test archives; his archive is the check. The series review keeps "every two
  linked", because there being at the same place is also a link and could chain landscapes.
- **Faces: the model's own levels.** The archive no longer raises the "same person" level until only 1 random
  pair of faces in 1000 passes it. In one family's archive one person is on a large share of the faces, so many
  random pairs are that person, the level rose to about 0.8 and almost no group formed (F1 1 %). The SFace level
  0.363 with the same average linkage gave 94 %. If the level needs adjusting later, it is learned from his
  «Так / Ні», like every other weight.
- **What he sees:** only proposals, as before; nothing is labelled, merged or named by the archive. Proposals of
  related files no longer join different things shot on one day into one card; things shot many times come as
  one proposal instead of several; face groups appear where they were missing (groups kept from before are rebuilt
  once, the first time the people page opens). «Розповіді» match a story's sentences to these parts, not to the
  old time outings. No card's wording changed.
- **«Розповіді» never split by time alone** (the user, 22:38: «Звісно прибрати»). When the graphs found no group in a
  story's import, the story used to split it at three-hour pauses. That fallback is removed: with no group from
  the graphs there is no "these photos look like one event" card; photos left alone are still compared with older
  events one by one, and the days he names in the story still pick their photos.
- **Measured twice before and after, the same numbers both times** (examples/graphs_quality.rs and the comparison
  script on the simulated archive, 3 seeds): related files pair precision 82 → 100 (F1 60 → 65, without the big
  import 80 → 100); the same thing across shoots F1 48 → 97, on all photos of a thing 75 → 97, precision 100;
  the label checks and the series review unchanged. Faces: Скриня's grouping at the model's level 94 % against
  1 % with the raised level (made-up vectors; no real faces in the tests). New test: one person on most faces of
  a family archive is one group.
- **Measured on test data only** (the simulated archive and made-up face vectors). His own archive is the next
  check: the measuring program reads his labels of people and things as the right answers.

## Folders and labels on one page (the user, 2026-12-20 to 2026-12-24, typed)

He found the separate pages wooden: «окрема сторінка з тегами, окреме дерево файлів… виглядає якось не дуже
зручно». He looked at a prototype with three variants (one panel with folders and labels together, as in Finder or
Gmail; one panel with two tabs, as in Obsidian or digiKam; no panel, search only, as in Google Photos). He chose the
panel with tabs: «найкраще підходить другий… явно краще за інші два». Labels as a long list were the main trouble
(«Списком мітки - незручно»), so the labels tab was redrawn with a search, recent labels and all labels as chips. His
answer: «не супер, але давай поки так». **Decided for now, not built.** Prototype: the page «Скриня: теки й мітки на
одній сторінці» (claude.ai), source in the project files `notes/prototypes/one-page-folders-labels.html`.

- **One tab «Файли»** replaces «Усі файли», «Папки» and «Мітки» in the sidebar. The other tabs (Знахідки, Люди,
  Нотатки, Розповіді, Кошик, Параметри) stay as they are.
- **Beside the sidebar one panel with two tabs, «Теки» and «Мітки»**, and a search field of its own under them
  («Знайти теку» / «Знайти мітку»). The right side is always the same grid of files. This replaces the second panel
  of 2026-12-13 (two panels in two tabs).
- **«Теки»**: the one tree of 2026-12-16: «Усі сховища» on top, each space a top folder with its emoji. A number
  beside each folder: its files under the labels now chosen; folders with none are pale.
- **«Мітки», from the top**: «Вибрані» (labels now in the filter, highlighted), «Недавні» (the 12 labels he used
  last; the one just used comes first), «Усі мітки» as chips, several in a row (like keywords in Lightroom), most
  files first. The number on a chip is its files among those now in the grid; labels with none are pale at the end
  («Немає серед цих файлів»). Typing in the field leaves only labels that have the typed part in any word of the
  name, the part marked; Esc or × clears it.
- **A click on a folder** shows that folder in the grid and puts a folder chip into the search field; search is then
  limited to it (the 2026-12-16 rule). **A click on a label** shows the files with it in the current folder and puts
  a «#» chip into the field; a second click takes it off. **Ctrl/⌘-click** on a label adds it as «і». Under the
  field, while a filter is on, a row «Разом із цим:» shows the labels that the found files also carry, with numbers;
  a press adds one as «і». This row is the same on every device; with no filter the row shows slices and the most
  used labels, as before.
- **The label page moves into a side panel.** «…» on a chip (or beside the name over the grid when one label is
  chosen) opens the label's settings at the right: name renamed in place, «Показувати файли мітки скрізь»,
  «Чутливе», «18+», «Інші назви», «Об'єднати з іншою міткою». A click on a label no longer opens its own page.
- **Phone**: the same panel slides in from the left (☰ or a swipe from the edge), with the sections (Знахідки,
  Нотатки, Кошик…) as rows above its two tabs, as in Gmail. A tap on a folder or label filters and closes the panel.
- **Basic behaviour changes** (his rule: the window says it once): the three tabs become one; a click on a label
  filters instead of opening a page. First time: «Теки й мітки тепер на одній сторінці: клік на мітку показує її
  файли».
- He called it «не супер»: it may be revisited. The half-circle panel tabs and the Telegram-like back of 2026-12-16
  stay ideas for later.


## Several spaces in one window: how it is built (2026-12-24)

He said «го кілька сховищ в одному вікні». This builds the decisions of 2026-12-16 ("Several spaces in one
window", "Settings belong to the device", "The same file in several spaces") and 2026-12-19 ("Switching spaces,
the all-spaces view…") in today's layout. The tree goes into the «Папки» panel for now; once «Файли» is built
(2026-12-24, "Folders and labels on one page") the same tree is its «Теки» tab. **Built.** Details that the
decisions left open are settled here as defaults; each says so.

- **Where the list lives.** The spaces opened in the window are a setting of the device (settings file of the
  app, not the space): their folders in the order they were added, which one he is in, «Усі сховища» on or off,
  and the spaces left out of the search over all spaces. A space's own emoji lives in the space
  (`.skrynia/space.json`), so it travels with the folder (spaces-and-devices.md 1.5). A window that had one
  archive before keeps it as its first space.
- **Adding a space.** «Відкрити наявне…» and «Створити нове…» in «Параметри» → «Сховища» (and on the welcome
  screen) add a space next to the ones already open and move him into it. *(Basic change: before this, they
  replaced the archive that was open.)* «Прибрати з вікна» on a space's row closes it in this window only; its
  folder and files stay as they are.
- **The emoji.** Making a space asks for its emoji first. Adding a space that has none asks too, and so does a
  space already open once a second space joins it. The picker shows only Скриня's own set: Noto Emoji pictures
  (Google, Apache 2.0), the proposal of 2026-12-16, about 180 of them in groups, shipped with the window. A click
  on the emoji of a space's row in «Параметри» changes it.
- **Moving between spaces (the side panel).** With two or more spaces, a row of buttons at the bottom of the
  sidebar, above «Параметри»: «Усі сховища» first (when on), then the spaces' emoji in their order; the one he is
  in is marked; the name shows on hover. This is the pattern of the Arc browser (spaces as icons at the bottom of
  the sidebar, two-finger swipe between them). A **two-finger swipe left or right** over the sidebar or the second
  panel moves to the next or previous one, on a trackpad and on a touch screen; it stops at the ends. With one
  space nothing is shown.
- **What follows the space he is in.** Every tab works on the space he is in: «Усі файли», search, «Знахідки»,
  «Люди», «Нотатки», «Розповіді», «Мітки», «Кошик», «Дублікати», «Параметри» of that space (where new files go,
  «Ховати 18+»). Adding files puts them into that space.
- **«Усі сховища».** Shown with two or more spaces, on by default, off with a switch in «Параметри» (a setting of
  the device). There «Усі файли» shows the files of every space that is not left out, in one grid by date, each
  tile with the emoji of its space; one search covers them. Labels: one word finds a label of that name in every
  space (2026-12-09); the same name is one suggestion. A file opened there opens in its own space (its card, its
  labels, the bin). A file with the same bytes in two spaces is one tile with both emoji (it is the same file,
  2026-12-16). Adding files there asks into which space. A slice is saved in a space, so «Зберегти зріз» is not
  offered there; the slices of every space are listed. **Decided (his answer, 2026-12-24 10:46, «Останнє
  сховище»):** every other page there («Знахідки», «Люди», «Нотатки», «Розповіді», «Кошик», and the same way «Мітки»,
  «Невпевнено», «Дублікати») shows the space he was in last, and a line at its top says which one: its emoji and
  «Сховище «…», де ти був останнім». Only «Усі файли» (with search) and «Папки» cover every space.
- **The tree.** With two or more spaces «Папки» shows «Усі сховища» on top (when on), then each space as a folder
  with its emoji and name; it opens to show its folders. A click on a space or on one of its folders moves him
  into that space and opens it. The space he is in is marked in the tree. With one space the tree shows its
  folders straight away, as before (the open question of 2026-12-16 is left as it was).
- **The search field.** With two or more spaces: in a space the field shows its emoji with a small magnifier at
  its lower right; in «Усі сховища» the plain magnifier. With one space, the plain magnifier as before.
- **A space that cannot be opened now** (a disk that is not connected): its button and its row are grey with
  «Зараз недоступне»; the other spaces work. It is tried again at the next start.
- **Background work, one space at a time.** Each space reads its files in its own turn, so two spaces never load
  their models at once on one computer. The turn passes on when a space has nothing left to read; new files in a
  space bring it back. The switch «Розбирати файли у фоні» pauses and resumes all of them.

## The database, previews and models live on the device: how it is built (2026-12-24)

He said «Го, винось базу» to: «Далі я б винесла базу, прев'ю й моделі з теки сховища. Тоді моделі не доведеться
ставити в кожне нове сховище окремо, а в теці лишаться твої файли.» This builds the decision of 2026-12-15 ("What
travels with the space and what stays on the device") and "Settings belong to the device" (2026-12-16). **Built.**
What the decisions left open is settled here as defaults; each says so.

**Where things are**

- **On the device**, in the app's own local data folder (`%LOCALAPPDATA%\ua.skrynia.app` on Windows, the matching
  folder on macOS and Linux, the app's sandbox on a phone):
  - `spaces/<space id>/`: that space's `skrynia.sqlite`, its copies made before an upgrade, and `кеш/` (previews and
    video copies for playing);
  - `моделі/`, `інструменти/`, `.skrynia/device/`: the recognition models, the tools and this device's choice of
    models, **one set for every space** on the device.
- **In the space's folder**: his files (`Оригінали`, `Нотатки`, `Диктування`, `Розповіді`, the bin) and `.skrynia/`
  with what travels with the space: label notes, slices, stories' answers, the duplicates' learning, the emoji, the
  space's id, and the kept copy of what he entered (below).
- **Paths to originals** are now per device too (the open point of 2026-12-15): they are in the database, and the
  shared folder holds none.

**How a space finds its database.** `.skrynia/space.json` carries the space's `id` (a UUID). The device keeps, beside
each database, the folder where it last saw that space.

- *Moved, renamed, another drive letter*: the folder has the id, the old place is gone, so the same database is
  used and the paths to originals follow the folder. Opening it in the window is enough; its old, unreachable row in
  the list is replaced.
- *A copy of the folder on the same device* (a backup): the id's old place still holds the same space, so the copy
  gets an id and a database of its own. Two folders never share one database. The two paths are first checked to be
  really two folders (a file written through one is looked for through the other), so a network name or a link to
  the same folder does not make it a copy.
- *No `.skrynia` any more*: if the device knows this path and the files its database lists are there, the same
  database is used.

**Nothing he entered is lost with the folder.** Until now a copy of the space's folder carried the database with it:
labels, Так/Ні, names of people, dates. Which label is on which file is still only in the database (the journal of
2.1 is the next step), so moving the database out alone would quietly drop all that from every backup and from the
folder opened on another computer. Therefore each device keeps in the space **a copy of what he entered**:
`.skrynia/saved/<device>.sqlite`.

- It is an ordinary database of the same schema without what the device can work out again: read text, faces,
  descriptions, look vectors, search index, queues, suggestions. It is a few megabytes, not hundreds.
- It is written whole beside the old one and put in its place, so any sync tool may copy it. Each device writes only
  its own file (2.1 (1)). It follows a change within about half a minute (more
  slowly for a large space on a slow disk) and is brought up to date when the window closes.
- **A folder with no database on this device** (another computer, Windows installed anew, a backup) gets one from the
  newest copy: labels, answers, people and dates are there at once, and the background work reads the files again.
- It holds his own labels and answers, which never go to other people by themselves (2026-12-15). So a space shared
  with others, once those exist, must not carry this file.
- It is a copy, **not sync**: two devices that both have a database do not see each other's later labels. That needs
  the journal with authors (2026-12-16), which replaces this copy.

**The move of an existing space** happens by itself when the window opens it.

1. *The database first*, before the space opens: it is closed properly (all of it in one file), copied to the device,
   the copy is read back and compared, and only then put in its place; the old one is set aside in
   `.skrynia/moved.sqlite` and deleted at the next start, once the new one has opened. Cut off at any point, the next
   start finishes or begins again; there is never a moment with no whole database.
2. *Models and tools*, then *previews and video copies*, in the background while the window works. Each file is
   copied under a temporary name, put in place, and only then deleted from the space. Until a preview is moved it is
   shown from the old place. On the same disk a folder is simply renamed. Nothing is downloaded again.
3. *A second space with models of its own*: what the device lacks is taken, what it already has byte for byte is
   deleted from the space, and a different model for the same job stays where it is, untouched.
- **Not enough room on the device's disk** (default: a gigabyte must stay free for the database and the models, five
  for previews and video copies): that part stays in the space and works from there as before; «Параметри» →
  «Сховища» says so. It is tried again at every start.
- **Another program holds the database** (an older window still open): nothing moves this time.
- An archive of an older schema is brought up to date first, in its folder, and then moved.

**What he sees.** One line in «Що нового»; while the move goes on, its progress in the space's row in «Параметри»;
recognition installed once works in every space, also a new one. *(Basic change: «Встановити» and the choice of a
model now apply to all spaces on this device.)*

**Known limits.** The database of a space he removed or deleted stays on the device; nothing deletes it by itself. A
drive letter that changed is not searched for: he opens the folder once and it is recognised.

## The journal of every change in a space (the user, 2026-12-24 17:03, typed)

His words: «Давай журнал, але в ньому ж повинні бути не тільки мітки, правильно, а ще й інші дані, бо змінюватись
будуть не тільки мітки, а й самі файли, правильно ж?» The assistant's answer: files (added, renamed, moved, changed,
deleted, brought back), his data (labels, «Так/Ні», names of people, descriptions, dates), and by each entry who did it
and on which device; the files themselves are not in the journal. Carrying files and journals between devices is a
separate step after this one. The build is described in [journal.md](journal.md).

- **Each device writes only its own files** in `.skrynia/journal/<device>/`, one readable line an entry (the proposal
  of `docs/spaces-and-devices.md` 2.1, now taken).
- **Two parts:** `files` (what the space holds) and `own` (his labels, answers, people, notes). When spaces are shared,
  only `files` goes to other people, so his labels and answers stay his (2026-12-12, 2026-12-15).
- **Every entry has its author** (user and device). A file put into the folder outside Скриня has no author
  (2026-12-16).
- **Newer is decided by the order in the journal**, not by clocks; labels merge; an edit beats a delete; the replaced
  value stays in the journal (2026-12-11, 2026-12-19).
- **The database can be made again from the journal**, on another computer or after a loss. The copy of his labels in
  `.skrynia/saved/` goes once the journal has been written and checked.

**Defaults, each open to his word:**
- *(Basic change.)* **Скриня now notices what is done in the folder by hand** (when the space opens, when he comes
  back to the window, and every few minutes): a renamed or moved file is followed, a changed one is read again, a new
  one is added, a missing one leaves the pages. Until now none of this was noticed.
- A file changed by hand or by another program keeps his labels, date and answers (open in 2.2 (2)).
- Labels of a file deleted by hand are kept with no time limit and come back with the file (open in 2.2 (1)).
- The same label typed on two devices is one label, as when it is typed twice on one.

## The code is checked on three systems at every update (the user, 2026-12-24 21:47, typed)

His words: «Так, увімкни», to the proposal to build Скриня and run its tests on Windows, Mac and Linux on GitHub at every
update of the code, so that a mistake on Windows shows before he updates; and «І додай статистику на тести, аби можна
було з часом видалити тести, які не ловлять баги». How it works: [checks.md](checks.md).

- **This replaces the rule of 2026-12-16** (said in the chat: no checks on GitHub for now, later on his own machines),
  whose reason was that the free minutes ran out fast in a private project. This repository is public, and for public
  repositories GitHub's standard machines are free with no limit on minutes. Should the repository become private, the old
  reason is back and he decides again.
- **Statistics for every test:** how often it failed, whether that was a real bug, how long it takes.
- **Tests that never failed are judged by breaking the code on purpose** from time to time and seeing which tests notice:
  a test that has never failed may be the only one that protects files from being lost.
- **Candidates for deletion are a list; he decides.** Nothing deletes a test by itself.
- A failing test is not switched off to get a green check without telling him.

## What he said is the base of everything automatic, not only of labels (the user, 2026-12-24 17:14, in the chat)

His words: «перевірити, що все, що робить програма, і що робить користувач… вони на окремих шарах зберігаються… раніше ми
відповіді користувача надбудовували зверху над автоматичними, а потім я вже казав агентам, щоб вони записали це в
документацію, перевернути логіку, що автоматично може працювати, якщо навіть відповіді користувача нема, але якщо
відповідь користувача все-таки є, або він додасть її пізніше, то відповідь користувача повинна слугувати базою для
автоматичних дій… ручні дії, вони являються базовим рівнем, а автоматичні надбудовою.»

- **«His labels first» (2026-12-14) holds for every kind of data**: dates, people, «Чутливе», names of labels, answers to
  questions. The rule in five points, and where each kind stands: [layers.md](layers.md).
- **Checked 2026-12-25** in the code and by tests (`skrynia-app-core/tests/layers.rs`): the archive works with no answer,
  an answer counts the same before and after its work, and its work never changes an answer. Five places where an answer
  was lost or ignored were found and fixed (layers.md, section 3).
- **Stored apart so far:** his labels on files, and everything of his in the journal. In the database his dates, people, facts of
  labels and answers still lie beside automatic data. The plan to separate them (layers.md, section 4) waits for his yes.
- The older texts that described his statements as a weighed layer over the graphs are corrected or marked in
  fusion-graph.md, plan-graphs-labels.md, architecture.md, self-organizing.md and in the entries above.

## The trash empties itself (the user, 2026-12-25 03:25 and 13:53, typed)

His words: «І треба таймер автовидалення з кошика поставити стандартно на 30діб. Але дати варіанти налаштування за часом:
ніколи, день, 3 дні, 7 днів, 14 днів, 21 день, 30 діб, 60 діб, 90 діб, 333 доби. За розміром кошику: 4гб, 16гб, 32гб,
256гб. Я тіки хз чи ці два налаштування робити як "і", чи як "або"». The assistant proposed "or", with the size off at
first and no switch between "and" and "or"; he answered «Так».

- **This replaces the rule of 2026-12-11** ("the trash is never emptied by itself, a timer is a setting the user turns
  on"). The timer is on from the start.
- **By time:** never, 1, 3, 7, 14, 21, **30**, 60, 90, 333 days.
- **By size:** **no limit**, 4, 16, 32, 256 GB (counted as everywhere in the window: 1 GB = 1024³ bytes).
- **Either is enough:** a file is erased as soon as one of the two says so. When the trash is over its size, the oldest
  go first, until it fits.
- **Files in the trash before the update** count their days from the day of the update, not from the day they were deleted.
- **An erase cannot be undone.** Whenever something is not certain, the file stays.

The rest is settled here as defaults, each open to his word. **Built.**

**Where the choice is.** «Параметри» → «Кошик»: two rows, «Стирати файли через» and «Найбільший розмір». A setting of
the device (2026-12-16), kept for each space by itself, like «Ховати 18+»: every space has its own trash. With several
spaces the heading names the one it is about.

**Choosing less than there is.** If a new choice would erase files right away, one question comes first: how many files and
how much. «Скасувати» leaves the old choice. Nothing is asked when nothing would go. A choice that keeps files longer works
at once, also in the middle of an emptying.

**What the «Кошик» page says.** One line at the top says when files leave, with a link to the setting; each file says how
many days it has left.

**What is erased, and what never is**
- Only a file that lies in the hidden `.trash` folder of the space, that the database says is in the trash, and whose size is
  the one it had. Everything else is left alone: a file put back, a file in any other folder, a file in `.trash` that Скриня
  did not put there (another program may use a folder of that name).
- *A file marked as deleted that still lies in its own folder* (the duplicates the old version put away by itself, files of a
  folder he took out of the archive, files deleted before `.trash` was made): it is not in the trash folder, so it is
  not erased and has no countdown. The page says so.
- A copy he took away from a folder, and an unknown file he replaced while adding, go to `.trash` without being on the page.
  From this version on they are remembered and leave by the same rules.
- A copy of an archive whose originals lie elsewhere erases nothing.
- While the disk of the space is not connected nothing is concluded and nothing is erased.

**A file just deleted** stays at least ten minutes whatever the size is, so «Повернути» works.

**Days are counted, not compared with the clock,** because a wrong clock would erase files too early:
- Скриня adds up the time that went by between its looks (every five minutes while the space is open, and once
  when it opens). A file's days are the time added since it went to the trash.
- One step ahead of more than a week (Скриня was closed for long, or the date was changed) counts as a week. So in a
  space opened less than once a week files stay longer than the days chosen.
- A clock set back adds nothing, and neither do the next two long steps after it: they are the clock being set right, or
  jumping once more. So a clock that starts every time from an old date never adds the years between, and a date
  moved ahead and back takes a week off a file's days at most, however often it is done. A new count begins with
  the same doubt.
- A database made again (a new computer) starts counting from that day.

**What happens to an erased file.** Its bytes are gone from the disk. What he said about it (labels, date) stays in the
database, as for a file that went missing from the folder: a few bytes each, and all of it comes back if he adds the same file again.
If the same content still lies somewhere as a copy he made, the copy becomes the file and shows again.

**In the journal** (journal.md) an erase has no author and is marked as done by Скриня itself. «Журнал змін» gets
one line for each part of an emptying: how many files, how much, why, and their names. It has no «Повернути».

**If it is cut off** (the window closed, no power, a file held by another program), files not reached yet stay in the trash
until the next look; a file whose bytes went but whose record did not is noticed at the next two looks.

**Several devices.** The trash is a folder of the space. If some other program copies the space between two devices, the device
with the shorter time erases for both.

**Not built, as before:** erasing the oldest files when the disk is full (2026-12-11), the reminders about a large trash
(2026-12-11), the rule for old versions on keepers. Whether "never" also holds when the disk is full is to be asked when that
is built. Previews and read text of an erased file stay on the device, as those of a missing one do.

## Voice recognition learns his own words (the user, 2026-12-25 16:08 and 16:34, in the chat)

His words: «продукти, навіть котрі ми з тобою створюємо, і про них в інтернеті ніде не згадано… той же беглінг. На
початку, ти там погано його дуже розшифровував, бо це нове незнайоме слово було. А потім за якийсь час раз-два, і ти
вже розумієш, як його писати кирилицею, латиницею… голосову розшифровку ми ж додаємо, щоб воно так же класно працювало.
Це можна, чи для такої розшифровки потрібно прям дуже складну систему якусь побудувати». The assistant's answer: no
complex system is needed, the recognition model and a dictionary of his words beside it are enough. He answered «Так,
запиши».

**Planned, not built.** Today the model works alone: it is told the language and nothing about his words. The build:
[rust-core.md](rust-core.md), "Planned: his own words in what is said".

- **The dictionary makes itself** from what is already in Скриня: his labels, their other names (aliases), names of people,
  unusual words of the notes he typed, and his corrections. There is nothing to fill in, no page and no button for it.
  Words from recognised text do not go into it unless he corrected them, or the model's mistakes would come back as his.
- **Before reading, a hint.** The model is given the words of the dictionary nearest to the subject. Only a few dozen
  fit, and the model does not always follow them, so the hint is a help and not what the result rests on.
- **After reading, his spelling.** A heard word that sounds like a word of the dictionary is written as he writes it:
  «беглінг» becomes «bagLING». A name heard as two words becomes one again («бай леус» → «byLEUS»).
- **It learns from his corrections.** When he corrects how a word is written, the next time it comes out his way. When he
  changes one of its replacements back, that is remembered as well.

**How this agrees with what was decided before**
- *Words, meaning, order and paragraphs never change (2026-12-12).* Only the spelling of a word he already has changes.
  An alias is never replaced by the name it belongs to, and nothing is rewritten for style. The recording is kept.
- *What he touched is his, and nothing is offered beside the text (2026-12-13).* A replacement is made before the phrase
  is confirmed, so confirmed text still never changes; words he typed are never corrected. A replaced word has no
  mark and no button: he edits it like any other word.
- *The base rule ([architecture.md](architecture.md)): Скриня never changes his data by itself.* His spelling is put in only while
  a recording is being read. When the dictionary grows, texts that are there already stay as they are: his notes, dictation
  and stories, and the recognised text of old voice messages and videos.
- *What he said is the base (2026-12-24, [layers.md](layers.md)).* His corrections are his data and are kept with his other
  answers. The dictionary and all that is learned from the corrections are the archive's: they can be thrown away and
  made again.
- *The core works with no AI (2026-12-14).* The dictionary and the correction are fixed rules, with no model. Only the
  hearing itself needs one, and nothing in the core waits for it.
- *The same on every system (2026-12-15).* The dictionary and the correction are one code everywhere. The recognition model
  differs by device, so a small one on a phone will hear worse.
- *Label notes and aliases are private (2026-12-12, 2026-12-15).* The dictionary is made on each of his own devices from what
  has come there. It never goes to other people's spaces, to a server or to a connector, and neither does the hint. When
  a stronger model outside his devices reads a recording (spaces-and-devices.md, 1.16), his spelling is put in after the
  text is back on his device.

**To be tried on his own recordings, before anything is promised.** English words inside a Ukrainian sentence are the weak
spot: the language is found for a whole phrase, and the dictionary helps only with his own words. No published measurement
of this mix was found (2026-12-25). To count, with the hint and without it, and for each size of model: his words written
right, words changed that should not have been, words nobody said, English words written right.

**Settled here as defaults, each open to his word**
- **In doubt the word stays as it was heard**: when it fits two of his words, or is an ordinary word that only
  sounds alike («воді» and a label «Вуді»).
- **A word already written in one of his ways stays so.** With a label «Shrike» that has the other name «Шрайк», a heard
  «Шрайк» stays; once he corrects it to «Shrike», it is written «Shrike».
- **An edit that puts in a different word** is not a correction of spelling and teaches nothing.

**Open until it is built:** how a Latin name takes a Ukrainian ending («у беглінгу»), and whether several spaces on one
device share one dictionary. To be decided on examples from his recordings.

## Everything he says is stored apart from what the archive works out (the user, 2026-12-25 16:02, in the chat)

The rule is his, of 2026-12-24: «зберігаються автоматичні відповіді, дії, всякі там дані графіку, це все окремо, автоматичні і
ручні. Але ручні дії, вони являються базовим рівнем, а автоматичні надбудовою». Labels on files were apart since schema 10;
to «Рознести решту?» (dates, «Чутливе», names on faces, names and kinds of labels, «Так / Ні» answers) he answered «Так».

**Built: schema 11.** Where each thing lies, how it is held so and how it is proved: [layers.md](layers.md).

- **Nothing changes in the window.** He presses «Оновити архів» once; a full copy of the database is made first, by itself.
- **"Not in the folder" is not "in the bin".** One column said both. A file found missing is not in «Кошик», takes no
  room there and is never erased by its rule ("The trash empties itself"); the days of the files that are there go on.
- **The archive's own waits under his word.** When he takes back a date or a label's name, the archive's is there again.
- **A project he renamed stays one label.** It used to come back under the old name of its folder as a second one.
- **Answers are not forgotten by number any more.** The lists had limits (500, 2000, 5000); an answer now stays until he takes it
  back. For learning, still only the newest are used.

## The base rule: Скриня never changes his data by itself (the user, 2026-12-25 21:22, in the chat)

He was told, as a detail of the dictionary, that saved text is not rewritten when the dictionary grows. His words: «Це не
повинно бути "рішенням". Це повинно бути "базою". Бо ніхто не хоче, аби програми самостійно шось міняли в даних
користувача. Одна справа під час розпізнавання мови, а інша - полізти в старі записи і шось там замінити».

- **The rule stands in full in [architecture.md](architecture.md)**, before the principles, as the base of the whole program. Every
  entry here, older or newer, is read with it.
- **Changed because of it, all of it not built:** a better reading by a stronger device or a server no longer takes the
  place of a saved text and is only offered (spaces-and-devices.md, 1.16); documents are not compressed because he did not
  answer, and JPEG files are not repacked without his word (processing.md, storage-growth.md); a phone's wrong clock leads to a
  proposal and not to corrected dates (processing.md); "sure merges, splits and removals by itself, later" is withdrawn
  (items 8 and 10 of the review of 2026-12-09).
- **Two places in the code were put to him** (2026-12-26; rust-core.md, "The voice story of an import batch"):
  - *A story he typed is tidied on saving like a spoken one* («ну», repeats, line breaks, the hyphens of a list go): «так і
    повинно бути». It stays, as an exception he chose.
  - *The text of a story that waited for recognition took the place of what was added to its note in another program.* He asked:
    «Навіть якшо випрафлю файл іншою програмою - незай розшифровка "атомарно" записується і тоді все ж норм буде?» Writing in
    one step was there already and is not enough: the new version was made without his words. To reading the file again
    just before, keeping all of his, and writing in one step he answered «Так, зроби». **Built.**
- **An older copy saved over a story by another program does not cost him his correction** (2026-12-30, in the chat; rust-core.md, the
  same section). Until then the text first heard came back and his correction of it was lost. His words: «Повертай мою правку»;
  and before the work: «тіки це нічого в інших випадках не поламає?» He was told, and the tests check: it works only when such a copy wiped a
  text that was there; ordinary edits stay as they are; a text he took out in Скриня does not come back; what he added in
  the other program stays; when his words and the text were mixed, some lines may repeat, but nothing disappears. **Built.**
- **«Зберегти» does not wipe what another program wrote meanwhile** (2026-12-30 14:28, in the chat). He was told that a story saved in
  Скриня wiped what Notepad had saved while he edited it, and asked whether to mend it so that nothing is wiped. His words: «Так, виправ».
  **Built** for stories, typed notes, the text of a dictation, and «Скасувати» of a slice, with one code (rust-core.md, the same
  section). Where both sides changed one line, both versions stay.

## Adding a device: the code is an ordinary QR (the user, 2026-12-26 05:39, in the chat)

He was asked which code goes into the docs, an ordinary QR or a hidden one that only Скриня could read. His words: «Буде КР, але
анімацію потім іншу пошукаємо». **Decided, not built** (adding a device is not built yet).

- **The code is an ordinary QR**, which an ordinary phone camera reads, also where Скриня is not installed yet.
- **What was agreed about adding a device stands** ([spaces-and-devices.md](spaces-and-devices.md), 1.7): a few words beside the
  code for a device without a camera, and a code or words from a device that is already in count as approval at once.
- **Open: the animation around the code.** He wants to look for one later. Nothing is built from it before he has chosen.

## Each space has its own sign-in, run by its keepers (the user, 2026-12-28, voice call and chat)

To «Тобто це варіант, і можна записати в скриню, правильно?» he added «Такий підхід на майбутнє. Окей, записуй».
**A direction for later, not built.** His words from the call are quoted from speech recognition, so small slips are possible.

- **No central server for the whole program, only one for each space:** «центрального не буде в сенсі центрального
  сервера на всю програму, а буде умовно центральний сервер тільки на окремі сховища».
- **Keepers do it.** He wants to build into keepers a system that lets in the users or devices of that space. It is
  not written from scratch: something ready is taken. Which one is not chosen.
- **What signing in needs is kept in the space itself**, which is already an ordinary folder: «воно ж вже є текою
  звичайною, тобто це вже місце для зберігання даних».
- **Sign-in and files come together or not at all.** «Ми не будемо покладатися на Google, і ми зможемо
  аутентифікуватися і скачати дані, або не зможемо ні того, ні іншого». A keeper is on the network: both work. No keeper is on
  the network: neither does. Signing in through Google with no keeper on the network would let him in and give him no files.
- **With no other device at hand, an ordinary password** *(the same day, 17:03, in the chat)*. The old phone is gone, the PC at
  home is on: the new phone proves that it is his by a password, and the keeper itself checks it. To this proposal he
  answered: «Пароль норм».
- **What it changes** ([spaces-and-devices.md](spaces-and-devices.md), 1.7 and 2.6): signing in on a new device leaned
  on our server and the paid services; for a space of his own a keeper now takes that place. Adding a device by a QR
  code or words from a device that is already in stays.
- **The assistant's remark, not discussed with him:** the list of devices with their public keys can lie in the shared
  folder, secret keys cannot.
- **Open, he has not decided:**
  1. What happens when the password is forgotten. Nothing is agreed; of a recovery key he said that it confuses him.
  2. How a new device finds a keeper on the network.

## A brake on mass changes, and ready parts for clouds (the user, 2026-12-30, chat)

To two proposals of the assistant he answered «Запиши обидві ідеї тоді, так?». **Both are for later, nothing is built.**

- **A brake on mass changes.** When a large part of a space's files changes or disappears at once, the connector that carries
  files between devices does not pass this on by itself. It stops these changes and asks first; other changes go on as usual.
  - *What for:* a program that rewrites or erases everything, a folder deleted by mistake, a disk that fails. Without the
    brake the same would come to every other device.
  - *When it stops (a starting proposal, not decided):* more than 20 files and also more than half of the files on this
    device. Whether these numbers fit a large archive has to be checked when it is built: half of tens of
    thousands of photos is a lot to lose before the first question.
  - *What stays as agreed:* a missing or suddenly empty folder is no deletion at all ([journal.md](journal.md), section 4), and a
    delete that comes from another device goes to the trash.
  - It holds for every connector that syncs, ours included.
- **Clouds through ready parts.** If a connector to cloud storage is made one day, the talking to each service is not written
  by us: a ready, proven library that already knows many services is taken. This makes the rule of 2026-12-19 ("the heavy part
  comes from ready, proven libraries") definite for clouds. Open: which one, and whether it can run inside Скриня on phones too,
  because a separate program beside Скриня is not allowed.
