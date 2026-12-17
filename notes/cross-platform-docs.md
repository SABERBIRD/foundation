# Cross-platform check of the recorded decisions (2026-12-15)

Research only. Nothing in `docs/` was changed. The user's standing wish (voice call, 2026-12-15): «якщо один раз
навчився… з будь-якого пристрою зайти, щоб все працювало так само». Today Скриня is only tested on Windows.

Scope: every decision in `docs/` (decisions.md, spaces-and-devices.md, rust-core.md, ui-scenarios.md and the rest)
checked against Windows, macOS, Linux, Android, iPhone and iPad. For each item: what the decision says, where it
breaks, how established apps solved it, and a proposal. Proposals are the assistant's; none is decided. Items marked
**needs his word** change basic behaviour or a recorded decision, so they wait for him.

Severity:
- **A. Blocks the decision** on at least one system: as written it cannot work there.
- **B. Differs visibly**: it can work, but the user would see a different behaviour unless we design for it.
- **C. Minor**: small differences or developer-side work.

Summary of the most important findings:

1. iPhone has no "ordinary folder" for photos and no way to run Скриня after it is closed (A1, A4).
2. Separate helper programs (ffmpeg, llama.cpp server) cannot be run on Android or iPhone (A3).
3. File placeholders for travellers exist only on Windows (NTFS) and, in a fixed place, on macOS (A2).
4. Android lets an app treat any folder as plain files only with "All files access", which Google Play gives to
   few kinds of apps; sync apps are not among them (A5).
5. Click / double click / right click / wheel / frame selection have no touch-screen rule yet (B1, needs his word).

---

## A. Blocks the decision

### A1. "A space is an ordinary folder" on iPhone and iPad

- **Decision.** spaces-and-devices 1.1: a space is an ordinary folder opened where it is; the user changes files
  with Explorer, Obsidian, «the phone's gallery or any other program», and Скриня accepts the result.
- **Where it breaks.**
  - iOS apps live in a sandbox and «may not read or write data outside the designated container area» (App Store
    guideline 2.5.2). A folder elsewhere is reachable only through the system file picker, one folder at a time.
  - Obsidian, the model for "space = vault", could not solve it either: on iPhone a vault can live only in the
    app's own folder or iCloud Drive/Obsidian («No, you cannot pick an arbitrary location», Obsidian forum).
  - The iPhone camera does not write files to a folder: photos live in the Photos library (PhotoKit). So "the
    phone's gallery adds files to the space" cannot happen on iPhone; on Android it can (DCIM is a real folder).
- **How others do it.** Obsidian: vault inside the app folder (visible in Files as "On My iPhone › Obsidian") or in
  its iCloud folder. Immich and Google Photos: read the Photos library through PhotoKit and back it up.
- **Proposal (needs his word).** On iPhone/iPad a space lives in Скриня's own folder (visible in the Files app as
  "On My iPhone › Скриня", where other apps can open and save files). New camera photos come in by a separate,
  visible step «Брати нові фото з Фотографій» (the system asks for permission once), not by the gallery writing
  into the folder. The single user-facing rule for every system: «Скриня бачить усе, що лежить у теці простору;
  на iPhone ця тека — у Файлах, а фото з камери Скриня забирає сама».
- **Sources.** App Review Guidelines 2.5.2, https://developer.apple.com/app-store/review/guidelines/ ;
  Obsidian forum, https://forum.obsidian.md/t/full-file-system-access-for-the-ios-app-open-existing-vault-folder/28266

### A2. Placeholders for travellers' missing files

- **Decision.** spaces-and-devices 2.3 (1): files not on a traveller show through the system's placeholders:
  Windows Cloud Files API, macOS File Provider, Android DocumentsProvider, Linux "no standard". Agreed rule 1.2:
  a traveller holds part of the files. The user (2026-12-15) wants the same experience on all systems.
- **Where it breaks.**
  - Windows: Cloud Files works only on NTFS: «Cldflt.sys currently only supports NTFS volumes» (Microsoft). A space
    on a USB stick or SD card formatted exFAT/FAT32 cannot have placeholders.
  - macOS: a File Provider folder lives in `~/Library/CloudStorage`, not where the user chose. Dropbox had to move
    every user's folder there: «Your Dropbox folder will be moved to ~/Library/CloudStorage… Changing the location
    … isn't supported». So "open the folder where it is" and "placeholders" do not combine on macOS.
  - Android: no placeholders. Other apps (gallery, file managers) simply do not see a missing file.
  - Linux: no standard; only FUSE (as `rclone mount`), which is a separate mounted folder.
  - iPhone/iPad: a File Provider extension shows files only inside the Files app, under Скриня's own location.
- **How others do it.** OneDrive and Dropbox use placeholders where the system has them and keep everything
  downloaded elsewhere; Syncthing has no partial copies at all; Immich shows missing files only in its own window.
- **Proposal.** One rule that is true everywhere: «У Скрині видно всі файли простору, навіть яких немає на
  пристрої; інші програми бачать лише ті, що лежать на пристрої». Placeholders become an extra on Windows (NTFS)
  only. On every other system and on non-NTFS drives, «Тримати на пристрої» (already decided per file, folder,
  label, type) is the one way to give other programs real files. On macOS do not move the user's folder into
  CloudStorage; if placeholders are ever wanted there, it is a separate "Скриня" location in Finder, said plainly.
- **Sources.** https://learn.microsoft.com/windows/win32/cfapi/build-a-cloud-file-sync-engine ;
  https://help.dropbox.com/installs/macos-support-for-expected-changes

### A3. Helper programs: ffmpeg, llama.cpp server, model runtimes

- **Decision.** rust-core "Videos that open": ffmpeg is placed by the setup step in `<data>/інструменти` and run as
  a separate program. decisions "Photo descriptions": «One button installs llama.cpp's server (pinned build,
  Windows for now)». Standing rule 2026-12-13: one button installs, or the window says it is not available.
- **Where it breaks.**
  - Android 10+: «Untrusted apps that target Android 10 cannot invoke execve() directly on files within the app's
    home directory» (W^X). A program downloaded into the data folder cannot be started.
  - iPhone/iPad: apps may not «download, install, or execute code which introduces or changes features» (2.5.2), and
    cannot start other processes at all.
  - FFmpegKit, the usual way to put ffmpeg into a phone app, «has been officially retired».
  - macOS: a downloaded program is blocked by Gatekeeper unless signed and notarized.
- **How others do it.** Phone apps link libraries inside the app (llama.cpp as a library, ONNX Runtime as a
  library) and use the system's own video decoders (Android MediaCodec, Apple AVFoundation) instead of ffmpeg.
- **Proposal.** Keep "one button installs" on Windows, macOS and Linux (on macOS only signed builds). On Android and
  iPhone everything Скриня runs is inside the app; video copies use the system decoder; the description model and
  speech run through a linked library or, where the phone is too weak, the row says «на цьому пристрої недоступно»
  (already the agreed honest message, 1.15). Settings rows stay the same on every system; only what the row says
  changes.
- **Sources.** https://developer.android.com/about/versions/10/behavior-changes-10 ;
  https://developer.apple.com/app-store/review/guidelines/ ;
  https://raw.githubusercontent.com/arthenica/ffmpeg-kit/main/README.md

### A4. Background work after the window closes, with no tray icon

- **Decision.** decisions 2026-12-15 and spaces 1.24: closing the window does not stop recognition, indexing or
  transfer; no tray icon; pause and quit only in Settings; on Android a notification while it works. Voice notes
  «always» transcribed (2026-12-12). Phones: heavy work at night on the charger (1.15).
- **Where it breaks.**
  - iPhone/iPad: after the app is closed, work runs only when the system decides (background processing tasks,
    usually at night on the charger) or as a "continued task" started by the user while the app is open; iOS shows
    its progress in a Live Activity and the person can cancel it, and «the system can terminate» it under load.
    Background services may be used only «for their intended purposes» (guideline 2.5.4). Peer-to-peer transfer in
    the background is not possible.
  - Android 15: the two foreground-service kinds that fit Скриня, `dataSync` and `mediaProcessing`, «run for a
    total of 6 hours in a 24-hour period» each. A large first indexing or a first download does not finish in one go.
  - macOS: an app with no visible window is slowed by App Nap unless it tells the system it is doing user work.
  - Windows and Linux: work as decided. Nothing shows that Скриня is running after the window is closed (the user
    accepted this).
- **How others do it.** Immich and Google Photos on iPhone back up only while open plus short system-given windows;
  Syncthing-Fork on Android runs a foreground service with a notification; OneDrive/Dropbox on macOS keep a menu-bar
  icon (the user rejected that for Скриня).
- **Proposal.** One rule: «Закрите вікно не зупиняє роботу там, де система це дозволяє. Де не дозволяє, Скриня
  продовжує, щойно її відкриєш, і каже, скільки лишилося». On iPhone: voice notes are transcribed while the app is
  open (or right after recording, as a continued task); heavy work in the system's night window; the window shows
  «Чекає, поки iPhone дозволить працювати у фоні». On Android: work in chunks within the 6-hour limit, resuming the
  next day, with a notification. On macOS: declare the work to the system so App Nap does not slow it. Record in
  docs that "voice notes always" means "always while the system lets Скриня run".
- **Sources.** https://developer.android.com/develop/background-work/services/fgs/timeout ;
  https://developer.apple.com/tutorials/data/documentation/backgroundtasks/bgcontinuedprocessingtask.md ;
  https://developer.apple.com/app-store/review/guidelines/ (2.5.4) ;
  https://developer.apple.com/library/archive/documentation/Performance/Conceptual/power_efficiency_guidelines_osx/PrioritizeWorkAtTheAppLevel.html

### A5. Android: opening any folder "where it is"

- **Decision.** spaces 1.1 (folder opened in place), 1.24 (index keeps every real file, reads files of any program).
- **Where it breaks.** Since Android 11, an app reads arbitrary folders as plain files only with "All files access"
  (`MANAGE_EXTERNAL_STORAGE`). Google Play allows it only for listed kinds of apps: file management, backup and
  restore, anti-virus, document management (with a reason why the system picker is not enough), on-device search,
  encryption, phone transfer. Sync is not on the list, and every case is reviewed. Syncthing for Android was
  discontinued in 2024 because «Google making Play publishing something between hard and impossible». The
  alternative, the system folder picker (Storage Access Framework), works but is much slower for large folders.
- **How others do it.** Syncthing-Fork is published outside Google Play (F-Droid, GitHub) with All files access;
  Obsidian on Android asks for storage access to open a vault folder.
- **Proposal (needs a choice later, not now).** Apply for All files access under "on-device search" / "document
  management" (Скриня really is a search over the user's own files) and publish also outside Play (F-Droid / own
  APK) in case Play refuses. Fallback inside the same app: the folder picker, with a plain line that the first
  reading of a big folder is slower. The user sees the same «Відкрити теку» either way.
- **Sources.** https://support.google.com/googleplay/android-developer/answer/10467955 ;
  https://forum.syncthing.net/t/discontinuing-syncthing-android/23002

---

## B. Differs visibly

### B1. Click, double click, right click, hover, wheel and frame on touch screens (needs his word)

- **Decision.** decisions 2026-12-13: one click selects, double click opens; Ctrl/Shift+click; frame by dragging;
  right-click menu; wheel in the viewer moves between files and zooms over the picture; sidebar name shown as a tip
  on hover; sidebar width changed by dragging its edge; back by mouse side buttons and Alt+←. ui-scenarios S1–S7,
  S13. Rule: any change of basic behaviour needs his word first. Only one touch rule exists (long press renames a
  slice chip).
- **Where it breaks.** Phones and tablets have no hover, no right button, no wheel, no Ctrl. A double tap is the
  system's zoom gesture, and a drag on a phone scrolls the list, so a frame cannot start that way.
- **How others do it.** Google Photos, Apple Photos and Files on Android and iPhone: tap opens; long press selects
  and starts selection mode, after which taps add or remove files and sliding the finger over tiles selects a range;
  actions sit in a bar, not a right-click menu; in the viewer, swipe left/right moves between files and pinch zooms;
  system back gesture goes back. On an iPad or a computer with a mouse, desktop rules apply.
- **Proposal (needs his word, as a basic-behaviour change).** Two input modes chosen by the input, not by the device:
  mouse/touchpad = today's rules; touch = tap opens, long press selects (then taps add/remove, slide selects a range),
  «…» on a tile instead of right click, swipe between files and pinch to zoom in the viewer, the sidebar opens from
  ☰ (narrow screen rule already exists). Write it into ui-scenarios as touch scenarios. The window says it once,
  as the standing rule asks.

### B2. Keyboard shortcuts on macOS

- **Decision.** F11 / Alt+Enter full screen; Alt+←/→ back and forward; Delete to the bin; Ctrl+click; Shift+Enter /
  Ctrl+Enter in notes. Only one place writes «Ctrl/⌘».
- **Where it differs.** macOS users expect ⌘ for Ctrl, ⌃⌘F for full screen, ⌘[ / ⌘] for back and forward, ⌘⌫ to move
  to the bin (Finder), and ⌘Q to quit (which the "quit only in Settings" rule must not break).
- **Proposal.** One table of shortcuts in ui-scenarios with a Windows/Linux column and a macOS column; on macOS the
  window's own menu has «Вийти зі Скрині» (⌘Q), as every Mac app does. Same actions, each system's own keys.

### B3. «Переглянути в» / «Редагувати в» (2026-12-15)

- **Decision.** Two split buttons; Скриня remembers its own program per file type; the arrow lists programs.
- **Where it differs.**
  - Windows, macOS, Linux: the system can list programs for a type, so the decision works as written.
  - Android: the system has separate "view" and "edit" requests (`ACTION_VIEW`, `ACTION_EDIT`), which fit the two
    buttons well; Скриня must declare which apps it may look up (Android 11 package visibility) and hand files over
    with a temporary permission.
  - iPhone/iPad: an app cannot list or remember other apps; only the system's share sheet («Відкрити в…»). There is
    no "edit in" except apps that support editing in place through Files.
- **Proposal.** On iPhone/iPad both buttons open the system sheet (no arrow, nothing remembered). The user-facing
  rule: «Де система дає вибрати програму, Скриня її запам'ятовує; на iPhone вибір щоразу робить система».

### B4. What video plays "as it is" depends on the system's web view

- **Decision.** rust-core "Videos that open": H.264+AAC plays as is; HEVC from iPhones, ProRes and others get a copy.
- **Where it differs.** The window is a different web engine on each system: WebView2 (Chromium) on Windows,
  WKWebView on macOS/iOS, WebKitGTK on Linux, Chromium WebView on Android. On Windows HEVC needs the HEVC Video
  Extension and a working decoder (Edge: «Conditionally supported»); Apple's engine plays HEVC itself; WebKitGTK plays
  only what the installed GStreamer plugins allow.
- **Proposal.** `playback::decide` asks the window once per device what it can play (the web engine's own
  `canPlayType`) and makes copies only of what this device cannot play. Copies are already per device (cache), so
  nothing else changes; the user sees "it plays" everywhere.
- **Source.** https://learn.microsoft.com/troubleshoot/microsoft-edge/development/video-playback-issues

### B5. Graphics card and model runtimes

- **Decision.** Device check measures processor, CUDA and DirectML; DirectML default on NVIDIA; CUDA later when
  better (2026-12-12, 2026-12-14).
- **Where it differs.** DirectML is Windows only and «is in sustained engineering… new feature development has moved
  to Windows ML». CUDA is NVIDIA on Windows/Linux only. macOS and iPhone use Core ML; Linux AMD/Intel use ROCm or
  OpenVINO; Android's NNAPI was «deprecated in Android 15» (Google points to TensorFlow Lite / LiteRT with a GPU
  delegate).
- **Proposal.** Keep the decision's shape (measure, propose, he accepts) and make the list of places per system:
  Windows: CPU, DirectML (later Windows ML), CUDA; macOS/iOS: CPU, Core ML; Linux: CPU, CUDA, ROCm/OpenVINO;
  Android: CPU, the phone's GPU/NPU runtime. The user only ever sees «Піде добре / Буде повільно / Не влізе», never
  a runtime name, so it looks the same everywhere. Record that DirectML may give way to Windows ML.
- **Sources.** https://learn.microsoft.com/windows/ai/directml ;
  https://developer.android.com/ndk/guides/neuralnetworks/migration-guide

### B6. File names between systems (case, forbidden signs, Ukrainian letters)

- **Decision.** «(2)» when a name is taken, compared without case «as on Windows» (to-root only); names kept as the
  user made them; links name-only while unique (1.24); labels bound to content hash (2.2).
- **Where it differs.**
  - Linux allows `Фото.jpg` and `фото.jpg` side by side; Windows and macOS (by default) treat them as one name.
  - Windows forbids `< > : " / \ | ? *`, names like `CON`, `NUL`, `COM1`, and a dot or space at the end; Android SD
    cards (FAT/exFAT) the same.
  - macOS often writes letters with marks as two code points (NFD). «й» and «ї» are such letters: the same visible
    name can be two different names on Linux or in Скриня's index. Syncthing fixes this by default
    (`autoNormalize`: it «renames files with incorrectly normalized UTF-8 names to the correct form»), because the
    forms «differ primarily between Mac and everything else».
  - Windows programs other than Скриня may not open paths longer than 260 characters; FAT32 cards cannot hold a file
    over 4 GB.
- **Proposal.** One rule for every device, applied when files arrive and when names are compared: names are kept in
  one Unicode form (NFC), compared without case everywhere (not only in to-root), and a name another of the user's
  devices cannot hold is shown with a quiet mark and a proposal to rename (never renamed silently). Same rule for the
  «(2)» check and for the 1.24 "name only while unique" links.
- **Sources.** https://docs.syncthing.net/advanced/folder-autonormalize.html

### B7. Hidden folders and Скриня's own `.skrynia` and `.trash`

- **Decision.** 1.24: skip every hidden folder except `.skrynia`; to-do: also Windows folders hidden by attribute.
  2.1 (5): `.skrynia` needs the hidden attribute on Windows and `.nomedia` on Android. The bin is `.trash` in the space.
- **Where it differs.**
  - macOS also hides folders by a flag (as `~/Library`), and shows "packages" (a Photos library, an app) as one file:
    reading inside a `.photoslibrary` would index thousands of internal files.
  - `.trash` is not covered by the 2.1 (5) note: on Windows Explorer and the Photos app show it unless it carries the
    hidden attribute, and on Android the gallery may show deleted photos unless it has `.nomedia`.
- **Proposal.** "Hidden" means, per system: a name starting with a dot (all systems), the hidden or system attribute
  (Windows), the hidden flag (macOS); macOS packages are treated as one file and not read inside. Everything Скриня
  creates in a space (`.skrynia`, `.trash`) gets the hidden attribute on Windows and a `.nomedia` on Android.

### B8. Keeping the index current ("never misses a real file")

- **Decision.** 1.24: each device keeps its index current from the system's change reports and change journals, so it
  knows every file that is there and every file that is gone.
- **Where it differs.** Windows has the NTFS change journal (USN), but reading it needs a handle to the whole volume
  (Everything uses its service for this); macOS FSEvents can replay changes since the last run; Linux inotify keeps
  no history, has a watch limit, and its queue «can overflow… events are lost»; Android and iPhone give no reliable
  change reports for shared folders.
- **How others do it.** Syncthing keeps a periodic full scan even with a watcher, because «there still exists some
  cases where events can be missed».
- **Proposal.** Same promise everywhere, different cost: a quick check of the folder at start (sizes and dates; full
  hash only where they changed) plus live reports while running, plus a slow periodic check. Where the system keeps a
  journal (macOS, Windows when allowed) the start is instant; elsewhere the window shows «Перевіряю теку…» for a
  while. Nothing the user does waits for it (rule of 2026-12-12).
- **Sources.** https://forum.syncthing.net/t/linux-are-periodic-full-rescans-really-needed-when-fs-watcher-is-enabled/12548 ;
  https://www.voidtools.com/forum/viewtopic.php?p=27596

### B9. Battery rule

- **Decision.** 2026-12-12: heavy work only on mains by default, «Працювати й від батареї» allows it; voice notes
  always; phones at night on the charger. rust-core reads power on Windows and Linux only.
- **Where it differs.** macOS needs its own power reading; Android and iPhone should use the system scheduler
  ("only while charging") instead of reading the battery; on iPhone «працювати й від батареї» cannot make the system
  run heavy work in the background (A4).
- **Proposal.** Same setting and same words on every system; on iPhone its line says that the setting works while
  Скриня is open.

### B10. Opening files from other apps and adding files

- **Decision.** «+» «Додати файли» (system dialog) and dropping files or folders on the window.
- **Where it differs.** Android phones and iPhones have no dropping onto a window (iPad does); files come from other
  apps through the share sheet.
- **Proposal.** On phones Скриня appears in the share sheet («Поділитися → Скриня»), which makes the same import
  batch with «Розкажи, що це за подія» after it. Same result, the phone's own way in.

---

## C. Minor

- **C1. `.cmd` launchers** (`Запустити Скриню.cmd`, `Перекласти в корінь (один раз).cmd`) are Windows only. They are
  a developer route; on other systems the installed app updates itself. Write that in the docs when other systems
  are built.
- **C2. Full screen.** F11 / Alt+Enter on Windows/Linux, ⌃⌘F and the green button on macOS; on phones the viewer is
  already full screen.
- **C3. Window tests.** ui-scenarios says every scenario runs through tauri-driver; Tauri's own page: «macOS has no
  WKWebView driver tool available» (tauri-driver works on Windows and Linux; on macOS only through the WebdriverIO
  embedded server). Phones need their own test runs. https://v2.tauri.app/develop/tests/webdriver/
- **C4. Device probe.** rust-core reads hardware from the Windows registry and Linux `/proc`/`/sys`; macOS, Android
  and iPhone need their own readers, and phones do not report graphics memory, so the fit guess is coarser.
- **C5. Sync-exclusion list** (2.1 (7)): add macOS's `._*` files (left on USB drives and network folders) and the
  `.fseventsd`, `.Spotlight-V100`, `.Trashes` folders (already skipped as dot-folders).
- **C6. Pairing by QR.** A desktop usually has no camera, so "show QR on the old device, scan on the new" works only
  when the new one is a phone; the words (1.7) cover the rest. Say this in the pairing screen.
- **C7. Start after a restart.** Nothing decides whether Скриня starts with the system. Desktops allow it; Android
  limits starting long background work from boot; iPhone does not allow it. Decide later together with A4.
- **C8. Linux window engine.** WebKitGTK is slower with very long grids than WebView2; the "never waits" rule should be
  checked there separately.
- **C9. Signing.** Already in spaces 5: Windows signing, macOS developer account, Android own key. Add: iPhone apps
  only through the App Store or TestFlight.

---

## What needs his word

1. B1: the touch-screen rule (tap opens, long press selects) — a change of basic behaviour on phones.
2. A1: on iPhone the space lives in Скриня's folder in Files and camera photos come in by Скриня's own step.
3. A4: «Закрите вікно не зупиняє роботу там, де система це дозволяє» as the single rule, and "voice notes always"
   meaning "always while the system lets Скриня run".
4. A2: placeholders only on Windows NTFS; «Тримати на пристрої» is the way on every other system.
5. A5 (later): Google Play plus a release outside it, and the folder picker as fallback.

The rest (B2–B10, C) are build details that keep the user's experience the same and can go into the docs once he
agrees with the rules above.

---

## His answers (2026-12-15 22:38) and what changed since this report

- **A1:** rejected. Скриня only wraps the folder set on each device and never collects files from elsewhere
  (decisions.md, "Скриня only wraps the folder; tools are built in"). On iPhone there is simply no photo folder to
  set.
- **A3:** ffmpeg exists both as a separate program and as libraries; today Скриня starts the program. His direction:
  one Скриня, tools built in as libraries (same for llama.cpp). Licence note for the build: use an LGPL build of
  the ffmpeg libraries with system or hardware encoders (NVENC, Media Foundation, VideoToolbox, MediaCodec);
  linking GPL parts such as libx264 would put the whole app under the GPL.
- **A4:** not a rule; Скриня works while the system lets it. Closed.
- **B1:** decided in the chat at 20:35, after this report: one click (a tap) opens a file on every device;
  selecting is Ctrl/⌘ or Shift click, the frame, or a long press (decisions.md). Closed.
- **A2, wording corrected:** placeholders exist on Windows (any folder on an NTFS disk) and on macOS (File
  Provider), but on macOS only inside Apple's own `~/Library/CloudStorage`, not in the folder the user chose.
  Android and Linux have none. "Only Windows" in the summary meant "only Windows for the folder the user chose".
