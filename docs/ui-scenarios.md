# Basic scenarios of the Скриня window (checked every round)

Each scenario: what he does → what must happen. "Archive" = a test
archive with ≥ 40 files of mixed kinds (photo, video, audio, note, PDF, text), ≥ 2 labels, ≥ 1 identical pair.
They run by themselves at every push on Linux and Windows ([checks.md](checks.md)), and by hand on Linux with
`rust/ui-tests/run.sh`. Automate each with tauri-driver/WebDriver; mark the ones that
can only be checked by eye.

## Files and viewer
S1  Click a tile → it is selected (outline), nothing opens.
S2  One click on a tile → the viewer opens on that file (since 2026-12-15). Enter on a selected tile does the same; Ctrl/⌘-click, Shift-click, the frame or a long press select.
S3  Ctrl+click adds/takes away one tile; Shift+click selects a range; arrows move the selection.
S4  Drag on empty space or a tile → a frame selects every tile it touches; Esc undoes; the click that ends a drag
    neither selects nor clears.
S5  Click on an empty place of the page → the selection is let go.
S6  Viewer ‹ › and ←/→ go to the previous/next file; the buttons do not move between files of different size or kind.
S7  Wheel around the picture or over the strip → previous/next file; over the picture after a rest → zoom.
S8  Viewer opens every kind: photo, video, audio, note, PDF, text; none is blank, each has a name and its facts.
S9  Esc / ✕ / Back closes the viewer → the same page, the same scroll place; the file just seen has the keyboard (Enter opens it again, arrows go on from it), and viewing selects nothing (one click, 2026-12-15).
S43 Paging through photos with ← → (after a moment on each): every step puts one picture on the stage, already
    decoded; nothing shows first and is then drawn again. Holding → ends on the right picture, drawn.
S10 In the viewer: add a label (type, suggestions, Enter or «Додати»), it shows at once; × takes it off; Esc leaves
    the field without a change.

## Labels on many files
S11 Select several files → one bar everywhere: «Вибрано N», their labels with × (and «+» for «3 з 5»),
    «Додати мітку…», «У кошик». With no labels: «Міток немає».
S12 × on a label in the bar → taken off the selected files; toast «Повернути» puts it back.
S13 Right-click a selected file → «Відкрити», «Прибрати мітку ›», «Додати мітку…», «У кошик».

## Search
S14 «Пошук»: the chip row shows «Усі файли», then slices and labels; label chips start with «#».
S15 Click a label chip → it goes into the field, files are filtered, no panel opens; click again → it leaves.
S16 «Усі файли» → the field is empty and all files show; if already all, nothing jumps.
S17 Backspace in an empty field removes the last chip; × on a chip removes it.
S18 «Зберегти зріз» shows only when the field differs from the open slice; saving gives a toast with «Скасувати».
S19 A new label put on in any page appears in the chip row without reopening the archive.

## Moving around
S20 Every tab opens at once with its title and layout, never blank, also while the core is busy.
S21 Back/forward (keys, mouse side buttons, buttons) go through pages in order, and back from a page reached
    from the viewer returns to the viewer's place.
S22 The years column scrolls the grid; scrolling is smooth with 1000+ files.

## Bin, duplicates, notes
S23 «У кошик» / Delete → the files leave the page; toast «Повернути» brings them back to the same place.
S24 «Кошик»: restore one file → it returns to where it lay; the list does not jump.
S25 «Дублікати»: each group shows full folder, name, date, size, W×H for photo/video; «Дублікати» and «Схожі» apart.
S26 «Нотатки»: the tab lists all notes; the field takes typing at once; a new note appears in the list.

## Leaving and the core
S27 Every field that opens in place can be left: Esc, «Скасувати», a click elsewhere, another tab.
S28 Nothing shows paths, commands or "install X"; nothing is accepted or merged without a press.
S29 A merge or split proposal shows before and after sets on one screen, captioned.
S30 The label page shows its switches («Показувати файли мітки скрізь», «Чутливе», «18+») and «Інші назви» with a line each; the name is renamed in place.

## Adding the same file twice
S31 Adding a folder with a file whose name is taken in the target folder by other content: everything else is added; one window asks «Пропустити / Замінити / Зберегти обидва», both cards shown; «Зберегти обидва» gives `назва (2)`, the old file is untouched.
S32 Adding a file that is byte-for-byte the one already in that folder: «Цей файл уже лежить тут», only «Пропустити / Зберегти обидва».
S33 Adding a file whose content lies in another folder: «Такий самий файл уже є в архіві: Папка: …», «Не додавати / Зберегти копію / Додати посиланням»; a link shows in the folder as the file with an arrow mark, and the real file shows the same mark.
S34 «Замінити» puts the old file in «Кошик», from where it can be put back.
S35 Closing the question window adds nothing more and changes nothing; «Так само для решти» answers the rest of the same kind.
S36 Delete on two selected files, one with a link elsewhere: the one without goes to «Кошик» at once; for the other one window asks «Пропустити цей файл / У кошик разом з посиланнями». «Пропустити» leaves it and its link; «У кошик разом…» takes the link away too, and «Повернути» brings both back.
S37 A GIF and a PNG with the same picture are under «Схожі», never «Дублікати»; the card says the formats differ.

## Merging labels and keeping the place (2026-12-14)
S38 A proposal to merge labels («Знахідки», «Мітки») shows an empty name field and «Злити» disabled; a click on the empty field opens a list of the labels being merged; picking one fills the field and enables «Злити»; typing a new name shows it first as «нова назва». (Checked inside S29.)
S39 The label page's «…» menu has no «Коли діє мітка…».
S40 In «Усі файли», scrolled down: deleting a selected file, or putting a label on selected files and letting the selection go, redraws the grid in place: no empty page, the files at the top of the window stay there.
S41 On a label page scrolled down, putting a file in the bin or taking a label off keeps the page where it was. (By eye.)

## His labels first (2026-12-14 13:15)
S42 Two labels named «Озеро», the archive asking about one of them on three files (shown as a question in the viewer). Selecting those three files and «Додати мітку…» → «Озеро» → Enter makes it his on each: the viewer shows «Озеро» once, as his, with no question.


## Small pictures stay sharp (2026-12-14 16:07)
S44 «Розтягувати малі картинки на весь екран» off: a 64×64 picture opens at its own size. Zoomed in with +, it is drawn on the canvas over the stage, first enlarged by a whole number with no smoothing, then smoothed down: two pixels at 10.5 screen pixels each meet in an edge at most two screen pixels wide.
S45 The setting on: the same picture fills the stage and is drawn the sharp way; a large photo is still only fitted. The switch in «Параметри» shows the choice.
S46 In «Усі файли» the 64×64 picture's tile is the file itself, not its JPEG preview, and once shown it is an n× copy made with no smoothing that the window smooths down to the tile.

## Labels found by any word, a part or a slip (2026-12-14 18:08)
S47 A label «Crystal Plus Hester» on two files. In the search field «Plus», «hes crys», «crstl» and «Hetser» each list it under «Мітки», with the first line «Шукати…» still highlighted. In «Додати мітку…» «plus» lists it without highlighting it (Enter would make the label «plus»); ↓ highlights it. In «Ще…» «plsu» shows it.

## Round 3 of the UX loop (2026-12-13)
S48 After two labels are merged, «Повернути» in the note brings both back with their files.
S49 «Папки» and «Мітки» have a second panel (folder tree; labels with a search); it hides and shows, other tabs have none. *(Replaced by S51–S56 once «Файли» is built.)*
S50 «Розповіді»: import cards by years and months, a line on what a card is, no «подія»; one click opens a card; the opened header stays on top.

## Folders and labels on one page (2026-12-24, decided, not built)
S51 The sidebar has «Файли» and no «Усі файли», «Папки», «Мітки»; beside it one panel with the tabs «Теки» and «Мітки»; the grid is the same under both.
S52 «Теки»: a click on a folder shows it in the grid, puts a folder chip in the search field and limits search to it; × on the chip goes back to all spaces.
S53 «Мітки»: «Недавні» (12) above «Усі мітки» as chips, most files first; a click on a label filters the grid in the current folder and moves it to the front of «Недавні»; a second click takes it off; Ctrl/⌘-click adds it as «і».
S54 With a folder or label chosen, every chip shows its number among the found files; labels with none are pale at the end under «Немає серед цих файлів».
S55 Typing «шр» in «Знайти мітку» leaves only labels with that part in a word, the part marked; Esc clears it.
S56 «…» on a label chip opens its settings at the right (rename, the three switches, «Інші назви», «Об'єднати…»); on a phone the panel slides from the left and a tap filters and closes it.


## Several spaces in one window (2026-12-24)
S57 One archive open, then «Параметри» → «Сховища» → «Створити нове…» → the emoji picker → a folder: the window now has two spaces; the old one asks for its emoji once; the sidebar shows «Усі сховища» and the two emoji at its bottom, the new space marked.
S58 A click on the other emoji (or a two-finger swipe over the sidebar) moves into that space: «Усі файли» shows only its files, the search field shows its emoji with a small magnifier, «Папки» marks its root.
S59 «Усі сховища»: the grid shows the files of both spaces, each tile with its space's emoji, the plain magnifier in the field; a word in one space's file names finds it; a label name that exists in both spaces finds the files of both.
S60 In «Усі сховища» one click on a tile opens the viewer; adding a label there puts it on the file in its own space.
S61 «Параметри»: «Усі сховища» off → its button and its row in the tree go away; a space switched off «У пошуку по всіх сховищах» leaves the all-spaces grid.
S62 «Прибрати з вікна» on a space: it leaves the window, its folder stays; with one space left the row of buttons is gone and the field shows the plain magnifier.
S63 In «Усі сховища», «Люди», «Знахідки», «Нотатки», «Розповіді» and «Кошик» show the space he was in last, with a line at the top naming it with its emoji; «Усі файли» and «Папки» have no such line.

## The database, previews and models on the device (2026-12-24)
S64 An archive of the older layout (`skrynia.sqlite`, `кеш`, `моделі`, `інструменти` in its folder) opens as before: the same files, labels and pictures, also while the move goes on; afterwards none of the four is left in the folder.
S65 «Параметри» → a model installed once is «Встановлено» in every space of the window, also in a new one.
S66 A copy of a space's folder opened beside it is a space of its own with the same files and the labels he put; a label added in one does not appear in the other.

## The journal and changes made in the folder (2026-12-24)
S67 A file renamed in the space's folder by hand keeps its labels under the new name; a file put there shows in «Усі файли»; one deleted there leaves the pages and is not in «Кошик»; «Журнал змін» has a line for each.

## The trash empties itself (2026-12-25)
S68 «Параметри» → «Кошик»: «Стирати файли через» is «30 діб» and «Найбільший розмір» is «Без ліміту» at first, with all of his choices; the note says how much lies in the trash now. «Кошик» says at the top that files go after 30 days, with a link to the setting, and each tile how many days it has left.
S69 A file that has been in the trash for 10 days and one put there now: choosing «3 дні» asks first, naming 1 file; «Скасувати» leaves «30 діб» and both files; choosing it again and «Стерти» erases the first from the disk, the second stays and says «ще 3 доби». «Журнал змін» has a line «кошик очищено».
S70 A page «Кошик» left open while a file on it was erased: «Відновити» says the file is erased already, and the file leaves the page.

## The text of a story beside his words (2026-12-26)
S71 «Розповіді»: words added to a story's file in another program show with its text; while a story is being edited, a text that becomes ready does not take away what he typed, and «Зберегти» keeps all of it, also what another program saved into the file since «Редагувати» was pressed.
S72 «Нотатки»: what another program writes into the file of a note that is open in the window stays there while he goes on typing, once however many times it is saved; a note he opened and left with nothing changed is not written.
