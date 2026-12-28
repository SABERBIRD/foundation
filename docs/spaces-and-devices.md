# Spaces, devices and sync

Summary of the voice conversation of the afternoon of 2026-12-11 between the user and the assistant.
It answers part of the questions in [archive-spaces-review.md](archive-spaces-review.md) (1, 3, 5, 8) and
changes how Скриня keeps a space on several devices.

Sections 1.10–1.20, 2.10–2.11 and the changes to 1.4, 1.6, 1.7 and 1.8 were added after the evening call of
2026-12-11. Sections 1.21–1.23 come from the calls of 2026-12-12. Sections 1.24–1.25 come from the chat and call of 2026-12-15. Section 1.26 comes from the chat of 2026-12-16.
Section 1.27 and the open question 2.12 come from the voice call of 2026-12-19; 1.27 changes 1.14 and 2.2 (3).
A direction for signing in through the keepers of a space (1.7, 2.6) comes from the voice call and the chat of 2026-12-28.

- **Section 1** is what the user agreed to or said himself. The short entries are in
  [decisions.md](decisions.md) under "Spaces and devices (2026-12-11)".
- **Section 2** lists the assistant's proposals that the user has not confirmed. They are not decisions.
- **Section 3** lists topics not discussed yet.
- **Section 4** lists places where this design meets older decisions; each needs an answer.
- **Section 5** keeps facts from the conversation about app signing, for later.

Words: a **keeper** («хранитель») holds every original of a space as an ordinary folder. A **traveller**
(«мандрівник», the user's working name, "let it be traveller for now") holds only part of the files and gets
the rest through Скриня. In code the traveller may be called a thin client.

## 1. Agreed

### 1.1 A space is an ordinary folder, like an Obsidian vault

- A private space (one user) is an ordinary folder that Скриня opens where it is ("Open folder"). Start as in
  Obsidian: "create a new folder for the archive", type a name, pick where it lives, start working.
- **The folder is the source of truth.** The user can add, delete, move and rename files by hand with Explorer,
  Obsidian, the phone's gallery or any other program, and Скриня accepts the result.
- Скриня is a wrapper for labels and search over the folder, the way Obsidian is a wrapper over `.md` files.
  No lock-in: without Скриня the folder is still a normal folder of the user's files.
- The user may sync a full folder with any tool he likes (Syncthing or anything else). Скриня does not depend
  on that tool.
- User folders contain **only real originals**. Previews and thumbnails live only in Скриня's cache and never
  sit in the user's folders posing as files.

### 1.2 Keepers and travellers, set per space

- Whether a space uses keepers is a setting **of the space**, not of a device (the user's idea). One device can
  hold any number of spaces, each with its own setting.
- **A space without keepers** (the default for a private space): every device is in effect a keeper and holds
  a full, ordinary copy of the folder. Any sync tool can copy it.
- **A space with keepers**: the user names one or more keepers. Keepers hold full copies and are ordinary
  folders among themselves. All other devices of the space become travellers and fetch from the keepers only
  what is needed. To the user this looks like "there was no keeper, now there is one".
- **A shared space** (several users) always has one or two keepers.
- A traveller keeps the small files (structure, labels, previews) plus the heavy files used most.
- Accepted cost: a traveller ties the user to Скриня a little, because files that are not on the device can
  only be fetched through Скриня. Turning the device back into a keeper restores full freedom.
- **Rule:** Скриня never removes a file from a traveller until a keeper has confirmed that it holds that file.

### 1.3 Offline-first, no central server, the device never waits

- No central server is needed. Every device works alone when the others are off or the network is down (the
  user's PC is often off, his network is unreliable).
- What the user does with a file happens on the device at once and never waits for the network.
- Transfer runs in the background when the device has time; a "send now" button covers urgent cases.
- A file the user just added is not removed from the device right away, even when it already exists elsewhere.
- Скриня shows first what is on this device, instantly and without the network (the user's complaint about
  Google Photos and OneDrive: they go to the cloud when he only wants the files on his phone).

### 1.4 Deleting

- "Free space on this device" and "delete from the collection" are two separate, explicit actions. The user
  must never have to clean the same files twice (his experience with Google Photos after deleting in the phone
  gallery).
- **Deleted files go to the trash** («кошик») of the space. *(2026-12-25, the user; replaces "never emptied by
  itself":)* **a file is erased 30 days after it went there.** The time can be changed (never, 1, 3, 7, 14, 21, 30, 60,
  90, 333 days), and a size can be set as well (4, 16, 32, 256 GB; no limit at first): over it the oldest go first. Either
  is enough. How it is built: decisions.md, "The trash empties itself". Erasing the oldest when the disk is full
  (evening call, 2026-12-11) is not built.
- **To keep a device that was offline
  from bringing back a file the timer already removed**, Скриня keeps the record of the deletion (a few bytes)
  longer than the file itself. (Evening call, 2026-12-11.)
- **Скриня watches the size of the trash** compared with the main data of the space. When the trash has grown too
  large, Скриня shows the user a message suggesting a shorter time or a smaller size for it, so that
  after years of use the device does not fill up with files nobody sees. (Evening call, 2026-12-11.)
  A soft reminder comes when the trash reaches a large part of the archive (proposed: half of it), and a stronger
  one when the trash becomes bigger than the archive itself.

### 1.5 Settings inside the space, files excluded from sync

- A space keeps its settings in a hidden folder inside the space folder, like `.obsidian`, so any copy of the
  folder carries them and a new device only has to open the folder.
- Some files must be excluded from any sync. Скриня needs that list (the user did not want the full list
  spelled out).

### 1.6 Device-to-device transfer built into Скриня

- Transfer between devices is part of Скриня and is **not tied to Syncthing or any other tool**: a user may
  have no such tool, or one nobody has heard of. The assistant suggested the Iroh library, which lives inside
  the app; the user did not object (see 2.7).
- Each device decides which of its spaces it shares. A new device sees only what it is allowed to see and
  downloads only what the user picks.
- Order: first the structure, then a file's content when it is opened. *(Corrected after the evening call,
  2026-12-11: earlier this said "the structure and the previews". Previews up front are left out for now, and
  the full order of a first download is in 1.12.)*
- Devices in different networks need a relay (the user: "some volunteer server"). Скриня must not tie users to
  the author's own ecosystem or server (his worry: "users from China would go to my server?").
- Use proven libraries for connections, login and encryption; do not invent our own.
- *(Direction, 2026-12-19: this transfer is made by us but is **not part of the core**. It is our own connector,
  a sandboxed module with the same open permissions as any other, turned on with one button. See
  `docs/decisions.md`, "Everything outside the folder is a connector".)*

### 1.7 Adding a device, the device list, accounts

- *(Evening call, 2026-12-11.)* **Google sign-in is not part of Скриня itself.** It needs our own server, so it
  comes only together with the paid services (cloud keeper, relay), not before. Скриня itself pairs devices by a
  QR code or words.
- *(Voice call and chat, 2026-12-28. A **direction** for later, not built.)* **A space has its own sign-in, and its keepers
  run it.** For a space of his own, the part of the server in signing in is played by a keeper, so neither a server
  for the whole program nor Google is needed for it. A keeper on the network gives both the sign-in and the files; with
  no keeper on the network there is neither. What signing in needs is kept in the space itself. Adding a device by a
  QR code or words from a device that is already in stays as it is. With no other device at hand to approve it, a new
  phone proves that it is his by an ordinary password, which the keeper itself checks («Пароль норм»). What happens
  when the password is forgotten, and how a new device finds a keeper, are open: 2.6. Whole entry: decisions.md, "Each
  space has its own sign-in, run by its keepers".

- Adding a device is as easy as in Telegram or Obsidian. Both ways are allowed:
  1. from a device that is already in: "Add device" shows a few words and a QR code *(2026-12-26: an ordinary QR that an
     ordinary phone camera reads; the animation around it is open, see decisions.md, "Adding a device: the code is an ordinary QR")*;
  2. by logging in on the new device.
- The QR code or the words from a device that is already in count as approval at once.
- A login on a new device must be approved on a device that is already in ("Yes, it's me"). Until then the new
  device gets nothing beyond the **names of the spaces**: no file names, label names or structure, because names
  can leak sensitive things («Діагноз_2025», «Паспорт_скан»). The user accepted this for security although it is
  less convenient. *(2026-12-28, a direction: with no other device at hand the password takes the place of this approval,
  see above.)*
- "Your devices" list as in Telegram or Discord, with the current device marked.
- The account is optional, as in Obsidian. Without an account: make a space on one device, sync the folder with
  another tool, open the existing folder on the new device. With an account: the new device logs in, finds the
  user's other devices and asks them for the spaces.
- In a shared space you invite a **person**, not a phone; the person then adds their own devices.

### 1.8 Versions and backup on keepers

- Keepers keep old versions (changed and deleted files), not full extra copies.
- The archive of versions is synced to the second keeper **by default**, so losing one keeper does not lose
  versions the user turned on to keep. (The user: he keeps versions precisely so that they exist.)
- The archive syncs **append-only**: a deletion in it never travels to another keeper.
- *(Corrected after the evening call, 2026-12-11: earlier this said each keeper removes old versions on its own
  timer.)* Nothing is removed by itself; a timer is only a setting the user turns on; without it, the oldest go first when
  space runs out, and the size watch of 1.4 counts them too. *(2026-12-25: the 30 days of the trash were said of deleted
  files. Whether old versions get them too is open until versions are built.)*
- A user who wants another backup tool on top of Скриня uses it separately; it makes its own copy elsewhere.
- *(2026-12-19, voice call.)* These old versions are the space's **history**. There is no separate
  versioning feature for single files: a version of a file appears only when two devices or people changed it,
  and it goes straight into this history. Travellers do not download the history. Details in 1.27.

### 1.9 Encryption: in transit only (decided 2026-12-12)

- **Transfers are encrypted**: whenever files move between devices, keepers or servers.
- **Files at rest are not encrypted.** On any device or keeper they stay plain files in ordinary folders, because
  Скриня is a wrapper around an ordinary folder and standard apps must open those folders freely. Скриня holds no
  keys to anyone's stored data. The user: «Коли будуть файли переїздити з сервера на сервер, з пристрою на
  пристрій… тоді шифрування буде. А коли файли лежать на чийомусь вже девайсі, сервері… шифрування не буде, бо
  фактично ми свій архів робимо чисто обгорткою навколо звичайної папки… щоб до цих папок могли спокійно
  достукатися стандартні застосунки.» Protecting a device at rest is left to the system (screen lock, disk
  encryption) the user already has.

### 1.10 Roles in a shared space: equal first, roles later

- For now all members of a shared space are **equal** (the user: «автоматично ролі були рівноправними… легше
  всього починати роботу»).
- Later Скриня adds roles with their own settings: **admin** (may do anything), **member** (limited access),
  **viewer**.
- People who open a document **shared by link** count as viewers.

- **Direction for deleting (2026-12-16, not built):** a shared space works like a group chat. Each file belongs to
  whoever brought it; its author deletes it for himself or for everyone, other members only hide it for themselves,
  an admin (optional) may delete any file for everyone or give it back to someone who hid it. Files with no author
  (put in outside Скриня) are nobody's: only an admin deletes them for everyone. Without an admin, hidden files stay.
  Full entry: decisions.md, "Deleting in a shared space: like a group chat".

- **Direction (2026-12-16, the user):** a file with no author that every member has hidden goes to the space's
  trash by itself, under the usual trash rules (1.4). See decisions.md, "A file nobody brought, hidden by
  everyone, goes to the trash".

### 1.11 Different versions of Скриня on devices

- A **format version number** goes into the MD files Скриня writes and into the sync protocol.
- An older Скриня **keeps fields it does not know** and writes them back unchanged instead of dropping them.
  The user agreed this is easy to solve. Open: which MD files exactly (file cards, saved answers, the journal
  files proposed in 2.1), and what an older version does with a newer format it cannot read at all.

### 1.12 The first download of a large archive

- **Which network** is the user's setting: Wi-Fi only, or Wi-Fi plus mobile data. On a computer the order is a
  wired connection first, then Wi-Fi, then other connections.
- **Order:** first the structure (folders, descriptions, what is where), then light files (usually text), then
  larger and larger files, from small to large.
- **Only what the user needs.** Free space on the device is no reason to download everything. What the user
  opens is fetched; files the user never opens are not fetched in advance, even when there is room.
- **Previews up front: not now** (the user said to skip them for the time being).
- **Battery (decided 2026-12-12):** by default background work (downloads, recognition, indexing) runs only while
  the device is plugged in to power. The user: «за стандартними налаштуваннями він завжди буде все це робити
  тільки коли пристрій до мережі під'єднаний.» A setting allows it on battery too (relayed from the same call).
  **Voice notes are the exception:** they are always transcribed, on battery too. The user: «Голосовий від буде
  працювати постійно нормально.» For heavy recognition on phones see 1.15.

### 1.13 "Keep offline" for a folder

- "Keep offline" (pinning a folder) is a setting **of the device**.
- *(Chat of 2026-12-15.)* «Тримати на пристрої» can be set for **a single file, a folder inside the space, a
  label, or a file type**. **Default: all text file types are kept on the device**; the user changes the rest
  himself, for example keeps one folder always on the device.
- On a keeper it means nothing, because a keeper already holds the whole archive.
- On a traveller a pinned folder is downloaded in full and is **never evicted** when space runs low.
- Changes made offline wait in a queue and are handed to the keepers later.
- If the pinned folders need more than the free space, Скриня **warns the user** and never silently drops
  anything.

### 1.14 Conflicts between offline changes (agreed in principle)

Several travellers, possibly of different users, may gather changes offline. The user agreed to these rules in
principle («теоретично, да»):

- **Labels merge**: the union of both sides, nothing is lost.
- ~~**Two different edits** of a description or of the file itself: both versions are kept, the conflict is
  marked, and the person chooses.~~ *(Replaced 2026-12-19, voice call: no copy next to the file and no question.
  The folder holds one file, the newer one; the other version goes to the history of the keepers and comes back
  with one click. For a description or another text field, the newest edit wins and the old value goes to the
  history. "Newer" is the order in the change journal, not the devices' clocks. See 1.27.)*
- **Delete against edit**: the edit wins and the file comes back. This holds for files deleted by hand too: if
  someone deleted a file and another person changed it, the file comes back, and the user sees it as a new
  version of the file. (Evening call, 2026-12-11.)
- **Core rule: never overwrite silently.** *(Since 2026-12-19 this means: nothing replaced is ever lost. The
  newer version may take the file's place without asking, but the replaced one always stays in the history with
  its author and comes back with one click, 1.27.)*

### 1.15 Recognition, AI models and the paid service (evening call, 2026-12-11)

What the user said. Items marked *tentative* got only «ну окей, припустимо» or «мгм».

- **Quality depends on the model, not on time.** A phone that counts slowly does not count better. Someone with
  only a phone gets simpler labels. An ordinary computer without a graphics card does not improve them at all,
  and an old one may be worse. Better recognition comes only with a good graphics card, and better still with a
  paid service. So Скриня cannot assume "computer = better", and it has to **tell the user honestly** what
  recognition his devices give.
- **Скриня reads the device's hardware** and downloads a model that fits it (the user's question; the assistant
  added a short speed test on first start, 2.11).
- **On a phone, heavy work runs by default only at night on the charger** (the user: «швидше за все сразу
  налаштування дати, що тільки вночі… на зарядному пристрої»), so the phone does not die on the road. Phones and
  computers get different defaults.
- **Paid processing on our servers is a subscription**, not a payment per volume (the user turned down packs of
  N photos: people keep adding photos). When someone unsubscribes, processing on our servers stops and everything
  already processed stays with him.
- *Tentative:* buying one month every few months to get the archive processed is an accepted way round («буде
  такий обхід для користувачів… ну і пофіг»).
- GPU servers are expensive; the price for the user must be worked out before promising anything (the user's
  worry: «користувачу ціну скажеш, він такий, ох, ніфіга собі»).

### 1.16 Voice input and settings (evening call, 2026-12-11)

- **Voice notes turn into text on the phone at once**, as Telegram now does, without a server.
- **Later the text can be improved** by a stronger device of the user (a computer with a good graphics card, when it
  is online) or by our server for those with a subscription and consent (less private, but better).
- *(2026-12-25, the base rule in [architecture.md](architecture.md); it replaces the tentative «покращено» mark with a way
  back.)* **A better text is only offered.** The text that is already there stays until he takes the new one, and one press
  may take many at once. A recording that has no text yet gets the better one straight away. How the offer looks is
  open until this is built.
- *(2026-12-25, planned.)* **Names he uses are written the way he writes them**, from a dictionary made of his labels, their
  aliases, people and notes (decisions.md, "Voice recognition learns his own words"). It is private like the aliases
  (1.21): it stays on his own devices and is not sent to our server with a recording.
- **A separate point of the plan: do not show every setting at once.** Show only the settings that work on the
  user's current devices and subscriptions. Someone with one device and no subscription could not use half of
  them anyway (the user: «не завалювати користувача зразу всіма налаштуваннями, іначе він… офігіє»). Settings
  for a computer or a subscription appear when he adds them.

### 1.17 When a new file becomes visible (evening call, 2026-12-11)

- **A new file is visible to everyone as soon as it reaches the first keeper.** The second copy is only for
  reliability and loads in the background. It does not matter whether the file came in through a keeper or a
  traveller. (The user: we cannot guarantee more anyway, a file can be deleted quickly through the file system.)
- *Tentative:* until the second copy exists, the file carries a quiet mark «поки одна копія», so the owner knows
  it is not protected yet (the assistant's proposal).

### 1.18 Device roles and a lost keeper (evening call, 2026-12-11)

- **A lost keeper is handled as proposed in 2.10** (the user: «ну все, тим паче нормально»): other devices show
  "keeper not seen for N days"; "gone for good" is pressed by the owner on another device; on a replacement the
  role passes only after the new keeper has a full copy.
- **The role of each device (keeper or traveller) is switched in settings.** It can be changed **remotely**: from
  any of the user's own devices in a private space, and by admins in a shared space, without touching the device.
  (Until roles exist, 1.10, who may do this in a shared space is open.)
- **A device is marked keeper only after it has downloaded everything** (the user's words).
- *Tentative safeguards* (the assistant's proposals): before becoming a keeper the device checks it has enough
  space and shows this on the device itself; the last keeper cannot be made a traveller until another keeper
  exists; a keeper becomes a traveller only when the other keepers hold all its files.
- **Draft, to be reworked:** while a traveller is becoming a keeper, Скриня shows a playful label in a strategy
  or MMORPG mood instead of a dry progress line (the user's idea). All variants are kept, and they may take turns:
  - «Учень хранителя: 42% скрині вивчено»
  - «Проходить посвяту в хранителі…»
  - «Мандрівник складає присягу: 1200 з 3000 файлів»
  - «Ковка ключа хранителя…»
  - when done: «Новий хранитель прийняв варту!»

### 1.19 Shared and private labels and captions (evening call, 2026-12-11)

- **Shared and private labels are separate MD records**, each in the service folder of its own space: shared ones
  in the shared space's folder, private ones in the same kind of folder of the user's private space. So a file has
  two MD records in two places, and private ones never leave the private space. (The user corrected the idea of a
  record lying next to the file.)
- **Captions too: a shared caption and a private caption are separate fields**, kept the same way.
- **Draft sketch of the interface, to be reworked once it is built** (the user: «це теж як такий ескіз на
  майбутнє»):
  - own labels in one colour, shared labels in another; a label that is both is painted in both colours, split
    along a diagonal;
  - *tentative:* a small icon as well, for people who do not tell colours apart well (the assistant's proposal);
  - identical shared and private captions are shown once, with a small «і мій теж» mark; different ones are shown
    on separate lines, each with its own mark. Never colour two halves of one text (the user: «некрасиво і
    нечитабельно»).

### 1.20 "Save to mine", links and guests (evening call, 2026-12-11)

- **Any member of a shared space may save any file of it to their own space** (the user: «на те цей спільний
  простір»). The copy carries the shared labels and captions plus the member's own private ones; other people's
  private labels never travel, since nobody sees them anyway.
- **A link** opens plain files: a view with "download" and "copy link" buttons, without labels or captions.
- **An invited guest** (a distant relative, for example) is a separate mechanism: a user with reader rights who
  sees the full interface of the space, labels and captions included, and may save files for himself with the
  shared labels and captions. This refines 1.10, where someone who opens a document by link was counted as a viewer.

### 1.21 Label notes and aliases stay private; sharing a label makes a clean copy (calls of 2026-12-12)

- **Each label has its own note** (an MD file) with its aliases in the frontmatter and a free description below
  (the user: «в нотаці мітки зберігати еліаси»).
- **The user's label notes live in the service folder of his private space**, which never syncs; so do the links
  he draws between his labels. *(Corrected 2026-12-15, 1.25: the label folder lies inside the space and travels with it
  to the user's own devices; it still never goes to other people's spaces.)*
- **Aliases stay private** and are never carried over (the user: «аліаси чисто свої залишаться»).
- **Sharing a label into a shared space writes a new, clean label file there.** Only links among labels that are
  shared together go along. Sharing will likely be done by dragging files into the shared space with a checklist
  of their labels.

### 1.22 Dragging a slice into another space (call of 2026-12-12)

- **A whole slice can be dragged into another space**, not only one label: for example a new space made for one
  person outside the user's spaces, with «Карпати, де є ця людина», and those photos go to him.
- **It is a one-time copy, not a live link** (the user: «це одноразова акція»): the files that match at that
  moment are copied. Dragging it again copies only what is new, using the duplicate check Скриня already has, so
  the same file is never copied twice.
- Built so far: the filter gives the list of files a slice matches. The drag itself comes with the window work.

### 1.23 Mentioning people in notes (call of 2026-12-12)

- **In a note the user can mention a person** who shares a space with him: not a full contact list, only people
  he sees in shared spaces (his example: as one marks «тут Вася» on a photo, but inside text).
- **He can attach his own label to such a person.** The label is his private one, like his other private labels.
- Mentioning a space in a note is not needed (the user's view).

### 1.24 Links between files, hidden folders, work after the window closes (chat of 2026-12-15)

- **An index of links between files.** Скриня records which file mentions which file while it parses files it
  already reads for text and search, and looks there when a file is deleted. Deleting a file that other notes or
  documents mention shows a warning naming them, for any program's files, not only Obsidian's. First formats:
  Markdown (`[[name]]`, `![[name]]`, links with a path), HTML, Word pictures inserted as a link to a file; others
  later. A picture copied into a `.docx` is part of that file and needs no warning.
- **Same name, two files.** A link by bare name that two files now share counts as pointing to both, and deleting
  either one warns. References Скриня writes itself carry only the name while it is unique and get a path once a
  second file with that name appears (as Obsidian does; the user liked this).
- **Each device indexes for itself** (names, places, links) and keeps the index current from the system's change
  reports and journals, so it knows every file that is physically there and every file that is gone. This adds to
  2.2 (2): the index must never miss a real file. Devices exchange what changed once transfer between keepers and
  travellers exists (1.6); until then each device works alone.
- **Hidden folders.** Скриня skips every hidden folder except its own `.skrynia`: no indexing, no showing, no
  touching. It only notices that such folders exist (`.obsidian`, `.stfolder`, a OneDrive mark) to warn once that
  another sync works on the folder. Two syncs on one folder, or two programs changing one file at once, are the
  user's responsibility; Скриня warns and does not block.
- **Background work after the window closes.** Closing the window does not stop background work. There is no tray
  or menu-bar icon (the user's choice; Android has no tray either): pausing background work and quitting fully are
  in Settings only. Android requires a visible notification for long background work, so there Скриня shows one
  while it works. The battery rule of 1.12 still holds.

### 1.25 What travels with the space and what stays on the device (call of 2026-12-15)

The user: «мітки, да, треба тоді тримати в теці всередині нашого сховища, тільки цю теку не показувати в дереві в
скрині. А от інші всі дані, SQLite базу або щось інше там таке, оце треба зберігати ззовні від нашої теки.» He
agreed to this plan («Да, думаю, так і робимо»).

- **Labels live in a folder inside the space** and travel with it: whatever copies the space folder (Syncthing,
  later Скриня's own transfer) copies the labels too. Скриня does not show this folder in its tree. Labels still
  never go to other people's spaces by themselves (1.21).
- **Per-device data lives outside the space folder**: the SQLite database, previews, cache and the like. A sync
  tool copying the space never copies them, and each device builds its own (this confirms 2.1 (2) and (6)).
- **Open:** whether the label folder is a hidden dot-folder or visible, and whether label files stay `.md` or get
  an own extension that opens Скриня on the label's page (the user: «я поки не знаю… зараз це не важливо»).
  Visible `.md` files would show up in Obsidian as ordinary notes.
- **Where the code stands (2026-12-15):** the archive's database `skrynia.sqlite` sits in the archive's data
  folder, label notes are written to `.skrynia/labels/`, and which label is on which file is kept only in the
  database. Before two devices can share one space, which label is on which file must also be written into the
  space (a journal of labels, 2.1 (1)), and the database must move out of the space folder.
- **Built (2026-12-24):** the database, previews and models are on the device (decisions.md, "The database, previews and
  models live on the device: how it is built").
- **Built (2026-12-25):** the journal of every change, [journal.md](journal.md). It took the place of the copy of the
  user's labels that the space kept for a day: a backup or another computer gets everything from the journal.

### 1.26 Several spaces in one window (chat of 2026-12-16)

The user picked one window for all spaces («третій варіант… дерево одне буде»). The full entry is in
[decisions.md](decisions.md), "Several spaces in one window: one tree, search follows where you are".

- One tree: each space is a top-level folder in «Папки», shown first.
- Inside a space's folder, search covers that space; at the common root, all spaces. The search field shows the
  space's emoji with a small magnifier, or the plain magnifier for all spaces; the searched space's root is
  highlighted in the tree.
- Every space gets an emoji when it is made, from Скриня's own emoji set so it looks the same on every device.
- Each space keeps its own database on the device; search asks them all and puts the answers together.
- Hiding some spaces from the search over all spaces is a setting of the device. All settings in «Параметри» are
  per device; a setting for all his devices, if one ever appears, gets its own block (decisions.md, "Settings
  belong to the device").
- The same file in several spaces is neither a duplicate nor a copy: a traveller downloads it once and shows it in
  each space, a keeper keeps it in each space folder, and «Дублікати» lists such files in a separate tab only to
  look at, never offering to delete them (decisions.md, "The same file in several spaces").
- *(2026-12-19, voice call.)* Switching between spaces on the side panel and the «Усі сховища» view: see 1.27.

### 1.27 Switching spaces, the all-spaces view, and versions as history (voice call of 2026-12-19)

The user agreed to record this («Да, я думаю, записуй»). The full entry is in [decisions.md](decisions.md),
"Switching spaces, the all-spaces view, and file versions as history". **Decided, not built.**

**Switching spaces and the all-spaces view**
- On the side panel he moves between spaces with a **two-finger swipe**, and with **buttons** that do the same
  for anyone who does not know about the swipe.
- With **two or more spaces** there is one more view, **all spaces**: it looks like one space and its search
  covers the data of every space at once. This is the common root of the one tree of 1.26, not a new
  mechanism: standing there, search covers all spaces.
- The all-spaces view is **on by default** and can be turned off in «Параметри» (a setting of the device, as all
  settings are).
- Open: what the buttons look like, where the all-spaces view stands among the spaces, and the swipe on a phone.
  The buttons follow a familiar pattern; nothing new is invented for them.

*(2026-12-24: built in today's layout, see decisions.md, "Several spaces in one window: how it is built". The
buttons are a row of the spaces' emoji at the bottom of the sidebar, «Усі сховища» first.)*

**Versions of a file are history**
- **No separate per-file versioning.** The space's change journal (2.1) already records what happened to every
  file and is where going back is done.
- A version of a file appears **only when two devices or people changed the same file**. The folder always
  holds **one** file, the newer one. The other version goes **silently into the history**: no copy next to the
  file, no question. It comes back with **one click**.
- **Text fields** (a description, a label's text): the newest edit of each field wins, the old value goes into the
  history. Labels themselves still merge (1.14).
- **"Newer" is decided by the order in the change journal**, not by the devices' clocks, which can be wrong.
- In a shared space **every history entry carries its author** (user and device, 2.1 (10)), so he sees who
  changed a file and can bring his own version back.
- **Only keepers keep the history** (1.8). Travellers do not download it. When space runs out, the oldest
  versions go first, as in the trash (1.4).
- This replaces "two different edits keep both versions and the person chooses" (1.14, 2.2 (3)). "An edit beats
  a delete" and "labels merge" stay.

## 2. Proposals and open questions

Proposed by the assistant, not confirmed by the user. Where the user reacted, it is noted.

### 2.1 Data: journals, not a synced database

*(2026-12-24: the user said «Давай журнал», and that it must hold changes to files and other data, not only labels.
The journal's build, with what differs from the points below, is in [journal.md](journal.md).)*

1. The real data of a space is a **journal of changes**: small append-only files, each device writing only into
   its own folder (for example `.skrynia/journal/<device>/`) and never touching another device's files. Any sync
   tool then copies journals without conflicts. Reason: a SQLite file changed on two devices between syncs, or
   copied in the middle of a write, loses changes or gets corrupted, and this does not depend on the database
   engine. The user followed this ("Ага").
2. **SQLite is a local cache only.** Each device builds its own from the journals and never syncs it. Proposed
   place: the app's own data folder on the device (AppData on Windows), outside the space folder, so a user
   syncing the folder with any tool needs no settings.
3. The journal starts from zero (the first entries are "file added, hash, size"), and Скриня writes a
   **snapshot** of the state now and then, so a rebuild needs the last snapshot plus the later changes.
   *(2026-12-24: no snapshots for now; reading a whole journal takes seconds, journal.md, section 8.)*
4. Journal and snapshots describe every file (hash, size, labels, which device has it) but do not contain files.
   So each device has the full catalogue even when it holds only some files.
5. Name of the hidden folder: something like `.skrynia`. On Windows it needs the hidden attribute (a leading dot
   does not hide it); on Android it needs a `.nomedia` file so the gallery does not show cached previews as photos.
6. Two settings files in a space: one shared (synced), one local that never leaves the device. Device-only things
   (keeper or traveller, paths, preview cache, local index, half-downloaded files) stay on the device.
7. Built-in sync-exclusion list (device-only files, `Thumbs.db`, `desktop.ini`, `.DS_Store`, Office lock files
   `~$*` and the like) plus the user's own additions.
8. Previews of files that are not on the device could travel with the journal (they are small, but a large
   archive has several GB of them), with a way to limit that. *(Evening call, 2026-12-11: previews up front are
   left out for now, 1.12.)*
9. Alternatives mentioned and not chosen: Automerge, cr-sqlite.
10. *(Decided 2026-12-16, the user's «Да, давай».)* **Every journal entry records its author: the user and the
    device**, from the first day, even while there is one user. A user is a key on the device, not an account
    with us; a second own device added by QR becomes the same user. See decisions.md, "Every change in the journal
    carries its author, from day one".

### 2.2 Labels and changes made by hand

1. Labels are bound to the file's content hash, not its name, so a rename or move by hand keeps them. A file
   deleted by hand keeps its labels for a while, and they come back if the same file comes back. How long, open.
   *(2026-12-24, default: with no time limit, journal.md, section 4.)*
2. Finding what changed: Скриня compares two snapshots of the folder (path, size, date, hash). Same hash, new
   path = rename; same path, new hash = content changed; a slightly edited photo can be matched by a similar
   hash, and if in doubt Скриня asks. While the app runs, the system reports changes; a full comparison is needed
   only after start. Open: how labels move to a new version of a file edited by hand.
3. Other devices get "was X, now Y" and apply it only if they still have X. When two devices changed the same
   file differently, ~~nothing is overwritten: both versions stay and Скриня asks the user~~ the newer change
   (by the order in the change journal) becomes the file in the folder and the other version goes to the
   keepers' history; nothing is asked and nothing is lost *(replaced 2026-12-19, 1.27)*. *(Agreed in principle
   on the evening call, 2026-12-11, together with merging labels and "an edit beats a delete": 1.14.)*
4. A file that vanished from the folder by hand counts as a local removal, and Скриня asks what was meant. Скриня
   never brings a vanished file back by itself (unlike OneDrive). A real delete first goes to the trash on the
   other devices. *(Evening call, 2026-12-11: when another device edited a file removed by hand, the edit wins
   and the file comes back as a new version, 1.14. Without such an edit Скриня still does not bring it back.)*
5. Deleting a file that has not been sent yet just cancels the transfer.
6. Sync tools and other programs can make false conflicts (a gallery rotating a photo or rewriting EXIF,
   Syncthing's `.sync-conflict` copies, OneDrive leaving an empty placeholder). Скриня has to recognise them.

### 2.3 Travellers and other programs

1. Files that are not on a traveller are shown with the system's own means: placeholders on Windows (Cloud
   Files API, as OneDrive does) and macOS (File Provider), visible in Explorer and Everything and fetched on
   open. On Android, DocumentsProvider: Скриня appears in the system file picker, but the gallery and plain file
   managers do not see missing files. Linux has no standard (FUSE, as `rclone mount`, or keep every file).
2. *(Widened 2026-12-15, 1.13: per file, folder, label or file type; text files kept by default.)* A "keep on
   device" button for a folder: it holds real files there, as on a keeper; for example the last month
   of photos, so they show in the phone's gallery. *(Agreed on the evening call, 2026-12-11, as "keep offline":
   1.13.)*
3. Placeholders are a file-system mark, never a file to copy: each Скриня makes its own from the journal.
4. On a traveller, a sync tool must not copy the files folder, only the journals. Proposed: on a traveller,
   journals and previews live in a separate folder next to the files folder (the user's idea: choose what goes
   in the hidden folder inside and what goes outside).
5. Скриня does not watch or block other programs (the user does not want that; it would break with every update
   of every tool). If another program reads placeholders, it only makes Скриня fetch the files; the worst case is
   that space is not saved, and Скриня can say so: "the space is used again, another program seems to read the
   folder". How Syncthing behaves with Windows placeholders needs a practical test.

### 2.4 Spaces without keepers where files are spread out

The user liked the idea of one "virtual folder" whose files are spread over devices, each holding a different
part, with no keeper (as git-annex does). Rules proposed for it: every file on at least two devices, and a
device drops its copy only when others confirm enough copies remain. The later model (1.2) makes every device a
keeper until keepers are named. Open: is the spread-out mode without keepers still wanted.

### 2.5 Backup details

1. Without a third copy, a 1 GB video takes about 2 GB on two keepers plus the space of its old versions.
2. A real backup elsewhere (separate disk, other house, cloud) with deduplicating tools such as restic, Borg or
   Kopia; Syncthing's own versions (`.stversions`) cover only changes that came from other devices.
3. Versions on one keeper only, as an option for those short of space, with an honest warning.

### 2.6 Device identity and login

1. The person's identity is a cryptographic key on their devices; each device is signed by it, and every change
   in a space is signed "who and from which device", so devices can refuse changes from someone not allowed.
2. A lost device is revoked from any other device; the others stop exchanging with it. What is already on it
   stays there, protected only by the screen lock or a password on Скриня.
3. Login by name and password without the server seeing data: the server keeps only an encrypted key that the
   password unlocks on the new device (the OPAQUE protocol, encryption from libsodium). The home device must be
   on for the new one to get the spaces. A forgotten password cannot be restored by the server, so a recovery
   phrase of 12 words, as in crypto wallets.
   *(2026-12-28, a direction: for a space of his own the server in this item is a keeper of that space, and the
   password is agreed for the case of item 7. How exactly the keeper checks it is not chosen; the way above is still a
   proposal. The recovery phrase is not agreed: he said that talk of recovery keys confuses him. What happens when the
   password is forgotten is **open**.)*
4. Words for adding a device: the Magic Wormhole approach.
5. An unapproved device is dropped after some time, for example a day. The user did not object, did not confirm.
6. A setting where a login on a new device only sends a notice instead of waiting for "Yes, it's me". The user
   raised it himself and noted it is less safe (an owner who is offline sees nothing). *(2026-12-28: a login by the password
   of item 7 does not wait for that "Yes", since there is nothing at hand to give it. Whether his other devices get a
   notice of such a login was not discussed.)*
7. *(2026-12-28, agreed in the chat as part of the direction of 1.7; not built.)* **With nothing at hand to approve it, a
   new phone proves that it is his by an ordinary password**, for example when the old phone is gone and the PC at home
   is on. The keeper itself checks the password. His answer: «Пароль норм».
8. *(2026-12-28.)* **Open: how a new device finds a keeper on the network** (2.7 has the ways devices reach each
   other). Not decided.
9. *(2026-12-28, the assistant's remark, not discussed with him.)* The list of the space's devices with their public
   keys can lie in the shared folder. Secret keys cannot: everyone who has the folder could read them, and files at
   rest are not encrypted (1.9).

### 2.7 Transfer and relays

1. Iroh: direct connections between devices, a relay when no direct link is possible, a module for moving data.
   Iroh does not check logins itself; the account only says which device ids are the user's.
2. Relays: devices in one Wi-Fi find each other without any server. Between networks: a public relay network
   kept by volunteers (as Syncthing has), a relay anyone can run, a keeper acting as relay, or any shared cloud
   folder. A relay sees only encrypted traffic, never spaces or settings.
3. Taking Syncthing as the engine through its API was considered and rejected by the user (tie to one tool).

### 2.8 Roles in a shared space (earlier proposals; the start is decided in 1.10)

The user's own requirements: some rule set for what members may do, because a company needs only admins or
managers to make labels while staff only view; Discord-style fine permissions are too much for ordinary users.
Proposals: three or four ready roles (owner, editor who makes and deletes labels, member who only puts existing
labels, viewer), finer settings hidden under "Advanced" (the user: "Ну, припустимо"). For a family, everyone
equal, and removing a shared label shows "Оля прибрала мітку «Сім'я»" with "Return" (the user: "Ну,
сподіваюся"); an earlier rights-based variant he found inconvenient. Personal labels visible only to their owner,
synced only between the owner's devices. *(Evening call, 2026-12-11: the start is decided in 1.10, all members
equal, roles admin / member / viewer later. What a member may and may not do, and personal labels, are still
open.)*

### 2.9 Money

A paid "cloud keeper" for people with no always-on device, a possible way for Скриня to earn. Conflicts with
"monetization is not planned" (see 4.5).

### 2.10 Losing or replacing a keeper (research after the evening call, 2026-12-11; agreed in 1.18)

How others do it:

- **Nobody guesses "lost for good" by themselves.** Syncthing shows a device only as disconnected; to drop it,
  the user removes it on every device it was linked to, and a file that only the removed device had is forgotten
  as unavailable ([Syncthing forum](https://forum.syncthing.net/t/what-is-the-correct-way-of-removing-a-machine-from-a-syncthing-net/14760)).
  git-annex has an explicit command, `git annex dead`, that says a repository "has been irretrievably lost"; it
  can be undone ([man page](https://man.archlinux.org/man/git-annex-dead.1.en.txt)). git-annex also keeps a
  minimum number of copies (numcopies) and refuses to drop a file below it.
- **A stolen device** (Resilio): the user removes shares, makes a new identity and relinks the remaining devices
  ([Resilio help](https://help.resilio.com/hc/en-us/articles/204644049-If-your-device-is-stolen)). Keybase and
  Signal revoke a device from another trusted device or by a paper key; Signal warns on linked devices when the
  main phone has been silent and deletes the account after 120 days
  ([Signal support](https://support.signal.org/hc/en-us/articles/9021007554074-Open-Signal-on-your-phone-to-keep-your-account-active)).
- **Single-server apps** (Immich, PhotoPrism, Nextcloud) have no handover: a lost server is restored from a backup.

Proposal for Скриня:

1. **Offline is not lost.** Other devices show "keeper X not seen for N days"; after a long silence (for example
   30 days) Скриня warns the owner, but never decides by itself.
2. **"Lost for good" is a person's decision** made on any other device of the space (the owner; later an admin):
   the keeper is revoked (2.6.2), and Скриня lists files whose only copy was on it.
3. **Planned replacement** (selling an old laptop): add the new keeper first; the old one hands over its role only
   after the new one confirms the full copy, by the same rule as for travellers (1.2). Then the old one is removed.
4. **After a loss**, the remaining keeper, or the travellers' unsent files (a traveller never drops a file until
   a keeper confirms it), fill the new keeper. Files that only the lost keeper held are gone unless a second
   keeper or a backup had them; this is why a shared space has two keepers and versions go to the second one.

### 2.11 Where search and models run (proposals, evening call, 2026-12-11)

- Heavy work (faces, labels) runs on the strongest keeper available, and its results sync as ordinary data; each
  device searches its own copy of the index. If the strong computer is off, weaker devices count slower or wait.
  (The user: «Да. От про це я забув», then turned to phone-only users, 1.15. Not confirmed.)
- Settings show the recognition level each device gives (basic, good, best) and what would improve it.
- A short speed test on first start, because the hardware list does not tell everything.

### 2.12 Another sync program on the same space while our transfer is on (voice call, 2026-12-19; open)

Discussed, **not decided**. If the user runs some other folder-sync program on a space while Скриня's own
transfer (1.6) also works on it, the two fight over the same files.

- **Rejected:** hiding the space folder from other programs. It breaks "Скриня is a wrapper over an ordinary
  folder" (1.1).
- **Idea:** a first line of defence is the marker files that known sync programs leave in a folder (1.24 already
  notices such folders to warn once). A second is noticing files that arrive on one device from another when our
  own transfer did not carry them. In either case Скриня pauses its own transfer for that space and tells the
  user.
- **The user's doubt:** Скриня cannot recognise every such program.
- **Safety net either way:** nothing is overwritten silently (replaced versions go to the history, 1.27) and
  deletes go to the trash (1.4).

## 3. Not discussed yet

- Nothing open here at the moment.

Settled on the evening call of 2026-12-11: different versions of Скриня on devices (1.11), the start of roles
(1.10), the first download and mobile data (1.12), "keep offline" (1.13), conflicts between offline changes
(1.14), recognition and the paid service (1.15), voice input and settings (1.16), when a new file is visible
(1.17), device roles and a lost keeper (1.18), shared and private labels (1.19), "save to mine", links and guests
(1.20).

## 4. Places that meet older decisions

Older entries are not changed by this document, except the Syncthing line, the trash line («мінімум 30
днів») and the Google sign-in line, marked in decisions.md, and the trash and sign-in parts of
family-and-access.md.

1. **Import by date vs. folder in place.** 2026-12-07 and 2026-12-08: originals stored by date in
   `Оригінали/РРРР/ММ/`, never moved, import copies. Now a space is the user's own folder with his own layout,
   moved by hand. Proposal: keep copying for memory cards and flash drives. Open: does the date layout stay
   anywhere (a keeper's folder of a shared space?), and how "copy into the archive" and "open folder" relate.
2. **Syncthing as first transport** (2026-12-07; architecture.md, "Синхронізація з пристроями"). Replaced by
   built-in transfer (1.6); Syncthing stays a tool the user may use on full folders. Open: what happens to the
   «Скринька / Дзеркало / Двостороння» folder types and the Obsidian cards folder `Скриня/`.
3. **Instance per family, Google OAuth, main node** (family-and-access.md; architecture.md, "Вузли й томи").
   Now there is no central server, the account is optional and every device works alone. *(Evening call,
   2026-12-11: Google sign-in is superseded, it comes only with the paid services, 1.7.)* Open: what is left of
   the family instance, and which device runs search and ML models that today belong to the main node (a keeper?
   each device for itself?). *(Evening call: 1.15 agreed that quality depends on the hardware; 2.11 proposes the
   strongest keeper for heavy work and local search on every device.)*
4. **One physical copy per file** (architecture.md: a file in several spaces is stored once). A file from a
   private folder shared to a shared space is copied by its keeper, so the same bytes exist twice. Open: accepted
   as the price of "the folder is the source of truth", or does a keeper that is also the owner's device link
   instead of copying.
5. **Monetization.** "Monetization is not planned" (2026-12-07) vs. 2.9. The user's decision. *(Evening call,
   2026-12-11: the user spoke of paid services, cloud keeper and relay, as the place for Google sign-in, 1.7;
   the 2026-12-07 line is not marked yet.)* *(Later on the same call he described a paid subscription for
   processing on our servers, 1.15. The old line is still his to strike.)*
6. **Read-only originals** (architecture.md, principle 1). Still true for Скриня itself, but in a space the user
   edits and deletes originals by hand. Trash, journal and undo (family-and-access.md) cover what Скриня did;
   open how far they cover changes made by hand (2.2).
7. **Roles** (2026-12-07: admin (at least two), member, view only; family-and-access.md). 1.10 starts with all
   members equal and adds admin / member / viewer later: the same three roles, but not from day one. Open: does
   "at least two admins" stay once roles come.
8. **Database as the store of labels** (core.md, schema 7). 2.1 makes the journal the source and SQLite a
   rebuildable cache; a migration path from today's single database is open.
9. **Trash and versions** (2026-12-07: «Кошик, поки є місце; мінімум 30 днів»; 2026-12-08: final deletion only
   when space runs out). 1.4 and 1.8 agree with "while there is space" and add a timer the user may turn on.
   *(Resolved on the evening call, 2026-12-11: the timer has no minimum; the 30-day line in decisions.md is
   marked, and family-and-access.md is updated.)* *(2026-12-25: the timer is on from the start, 30 days, 1.4.)*
10. **Links for outsiders** (open question in decisions.md: «Посилання для сторонніх: формат, терміни, захист»).
    1.10 settles only that someone who opens a shared document by link is a viewer. *(Evening call: 1.20, a link
    shows plain files with download and copy-link buttons; an invited guest is a separate reader role. Terms and
    protection of links are still open.)*

## 5. Notes: signing the app (no decision)

The user does not plan to publish in Google Play or the App Store, but wants Скриня available on all platforms,
for example through F-Droid and GitHub releases, without the system calling it suspicious. From the assistant's
check during the call (prices change; check before paying):

- **Windows:** for an open-source project, SignPath Foundation signs for free; Certum sells a yearly
  open-source developer certificate; Azure Artifact Signing is monthly but open to individuals only in a few
  countries.
- **Android:** an app signed with the developer's own key is normal; installs from outside Google Play always
  show an "unknown source" warning, milder through F-Droid.
- **macOS:** an Apple developer account (about $99 a year); without it macOS warns the most.
