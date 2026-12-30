//! The filter, label notes and slices on a real (new) archive.

use std::path::Path;

use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use skrynia_slices::filter::{self, Cond, Filter, Sort};
use skrynia_slices::labels::{self, Index, Resolved};
use skrynia_slices::{notes, slices};
use skrynia_store::labels::{assign, label_id, Assign, Scope};
use skrynia_store::Archive;
use tempfile::TempDir;

struct World {
    dir: TempDir,
    files: Vec<String>,
    shrike: String,
    red: String,
    olya: String,
    olya_bag: String,
    carpathians: String,
    hike: String,
}

impl World {
    fn space(&self) -> &Path {
        self.dir.path()
    }
    fn con(&self) -> Connection {
        Archive::reader(self.dir.path().join("skrynia.sqlite")).unwrap()
    }
}

fn file(
    con: &Connection,
    n: usize,
    kind: &str,
    taken: Option<&str>,
    gps: Option<(f64, f64)>,
) -> String {
    let id = format!("{n:064x}");
    let extra = match gps {
        Some((a, b)) => json!({"gps": [a, b]}).to_string(),
        None => "{}".into(),
    };
    con.execute(
        "INSERT INTO files(id,size,kind,taken_at,added_at,extra) VALUES(?,1,?,?,'2026-01-01',?)",
        params![id, kind, taken, extra],
    )
    .unwrap();
    id
}

fn label(con: &Connection, name: &str, kind: &str) -> String {
    label_as(con, "tag", name, kind)
}

fn label_as(con: &Connection, role: &str, name: &str, kind: &str) -> String {
    let mut extra = Map::new();
    extra.insert("kind".into(), json!(kind));
    extra.insert("made_by".into(), json!("user"));
    label_id(con, role, name, None, Some(&extra), Some(1), Scope::Own).unwrap()
}

fn mine(con: &Connection, f: &str, l: &str, sign: i32) {
    assign(
        con,
        f,
        l,
        "user",
        &Assign {
            sign,
            statement_source: Some("set"),
            attribution: Some("user"),
            ..Default::default()
        },
    )
    .unwrap();
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let mut a = Archive::create(dir.path().join("skrynia.sqlite")).unwrap();
    a.ensure_defaults(&dir.path().join("Оригінали")).unwrap();
    a.write(|con| {
        let karpaty = Some((48.16, 24.50));
        let files = vec![
            file(con, 1, "image", Some("2024-05-17T10:00:00"), karpaty), // Шрайк, Оля, Карпати
            file(con, 2, "image", Some("2024-05-18T11:00:00"), karpaty), // Шрайк червоний, Карпати
            file(con, 3, "video", Some("2023-12-31T23:00:00"), None),    // Шрайк, Шрайк червоний
            file(con, 4, "document", None, None),                        // Оля (the bag)
            file(
                con,
                5,
                "image",
                Some("2024-06-01T09:00:00"),
                Some((50.45, 30.52)),
            ), // Оля, the hike proposed
        ];
        let shrike = label(con, "Шрайк", "виріб");
        let red = label(con, "Шрайк червоний", "виріб");
        let olya = label(con, "Оля", "людина");
        let olya_bag = label_as(con, "entity", "Оля", "виріб");
        let carpathians = label(con, "Карпати", "місце");
        let hike = label_id(con, "event", "Похід", None, None, None, Scope::Shared).unwrap();
        mine(con, &files[0], &shrike, 1);
        mine(con, &files[0], &olya, 1);
        mine(con, &files[0], &carpathians, 1);
        mine(con, &files[1], &red, 1);
        mine(con, &files[1], &carpathians, 1);
        mine(con, &files[2], &shrike, 1);
        mine(con, &files[2], &red, 1);
        mine(con, &files[3], &olya_bag, 1);
        mine(con, &files[4], &olya, 1);
        // the archive thinks file 4 is also Шрайк, the user said no
        assign(
            con,
            &files[3],
            &shrike,
            "signal",
            &Assign {
                model: "rule",
                ..Default::default()
            },
        )
        .unwrap();
        mine(con, &files[3], &shrike, -1);
        // the archive's event is only a proposal for file 5 and file 1
        for f in [&files[4], &files[0]] {
            assign(
                con,
                f,
                &hike,
                "model",
                &Assign {
                    model: "events-v1",
                    ..Default::default()
                },
            )
            .unwrap();
        }
        Ok(World {
            dir: tempfile::tempdir().unwrap(),
            files,
            shrike,
            red,
            olya,
            olya_bag,
            carpathians,
            hike,
        })
    })
    .map(|mut w| {
        w.dir = dir;
        w
    })
    .unwrap()
}

fn run(w: &World, v: Value) -> Result<Vec<usize>, String> {
    let con = w.con();
    let index = Index::load(&con, w.space())?;
    let mut f = Filter::from_json(&json!({"filter": v}))?;
    f.sort = Sort::Oldest;
    f.cond.resolve(&index)?;
    let page = filter::run(&con, &f, 100, 0)?;
    let mut found: Vec<usize> = page
        .ids
        .iter()
        .map(|id| w.files.iter().position(|f| f == id).unwrap() + 1)
        .collect();
    found.sort();
    assert_eq!(page.total as usize, found.len());
    Ok(found)
}

#[test]
fn and_or_not() {
    let w = world();
    // both labels at once
    assert_eq!(
        run(
            &w,
            json!({"all": [{"label": "Шрайк"}, {"label": "Шрайк червоний"}]})
        )
        .unwrap(),
        [3]
    );
    // either one
    assert_eq!(
        run(
            &w,
            json!({"any": [{"label": "Шрайк"}, {"label": "Шрайк червоний"}]})
        )
        .unwrap(),
        [1, 2, 3]
    );
    // one but not the other
    assert_eq!(
        run(
            &w,
            json!({"label": "Шрайк", "not": {"label": "Шрайк червоний"}})
        )
        .unwrap(),
        [1]
    );
    // nested: Карпати and (Оля or not Шрайк червоний)
    assert_eq!(
        run(&w, json!({"all": [{"place": "Карпати"}, {"any": [{"person": "Оля"}, {"not": {"label": "Шрайк червоний"}}]}]}))
            .unwrap(),
        [1]
    );
    // the user's «no» wins over the archive's yes: file 4 is not Шрайк
    assert!(!run(&w, json!({"label": "Шрайк"})).unwrap().contains(&4));
    // empty «і» is every file, empty «або» none
    assert_eq!(run(&w, json!({"all": []})).unwrap().len(), 5);
    assert!(run(&w, json!({"any": []})).unwrap().is_empty());
}

#[test]
fn kind_date_place() {
    let w = world();
    assert_eq!(
        run(&w, json!({"kind": ["video", "document"]})).unwrap(),
        [3, 4]
    );
    assert_eq!(
        run(&w, json!({"date": {"from": "2024-05", "to": "2024-05"}})).unwrap(),
        [1, 2]
    );
    assert_eq!(run(&w, json!({"date": {"to": "2023"}})).unwrap(), [3]);
    // a file with no date is never in a date range, so «без» a range includes it
    assert_eq!(
        run(&w, json!({"not": {"date": {"from": "2024"}}})).unwrap(),
        [3, 4]
    );
    assert_eq!(
        run(&w, json!({"near": {"lat": 48.2, "lon": 24.5, "km": 20}})).unwrap(),
        [1, 2]
    );
    assert_eq!(
        run(
            &w,
            json!({"not": {"near": {"lat": 48.2, "lon": 24.5, "km": 20}}})
        )
        .unwrap(),
        [3, 4, 5]
    );
}

#[test]
fn people_and_places_look_in_their_branch_and_nothing_is_guessed() {
    let w = world();
    let con = w.con();
    let index = Index::load(&con, w.space()).unwrap();
    assert_eq!(index.get(&w.olya).unwrap().branch.as_deref(), Some("Люди"));
    assert_eq!(
        index.get(&w.carpathians).unwrap().branch.as_deref(),
        Some("Місця")
    );
    // two labels called Оля: a plain label condition names both
    let e = run(&w, json!({"label": "Оля"})).unwrap_err();
    // labels have no types: the two are told apart by their files, never by «Люди» or «Речі»
    assert!(
        e.contains("Оля (файли 2024 року)") && !e.contains("Люди") && !e.contains("Речі"),
        "{e}"
    );
    assert_eq!(
        index.resolve("оля", Some("Люди")),
        Resolved::One(w.olya.clone())
    );
    assert!(matches!(index.resolve("Оля", None), Resolved::Many(ref ids) if ids.len() == 2));
    // by id there is no question
    assert_eq!(
        run(&w, json!({"label": "Оля", "id": w.olya_bag})).unwrap(),
        [4]
    );
    assert_eq!(run(&w, json!({"person": "Оля"})).unwrap(), [1, 5]);
    assert!(run(&w, json!({"label": "Немає такої"}))
        .unwrap_err()
        .contains("Немає такої"));
}

#[test]
fn proposals_count_only_when_asked() {
    let w = world();
    let con = w.con();
    let index = Index::load(&con, w.space()).unwrap();
    let mut f = Filter::from_json(&json!({"filter": {"label": "Похід", "id": w.hike}})).unwrap();
    f.cond.resolve(&index).unwrap();
    assert_eq!(filter::run(&con, &f, 10, 0).unwrap().total, 0);
    f.proposals = true;
    assert_eq!(filter::run(&con, &f, 10, 0).unwrap().total, 2);
    assert_eq!(filter::count(&con, &w.hike, true).unwrap(), 2);
}

#[test]
fn aliases_live_in_the_label_note() {
    let w = world();
    let con = w.con();
    let label = labels::add_alias(&con, w.space(), &w.shrike, "Shrike").unwrap();
    assert!(label.aliases.iter().any(|a| a.text == "Shrike"));
    let note_path = notes::dir(w.space()).join("Шрайк.md");
    let text = std::fs::read_to_string(&note_path).unwrap();
    assert!(
        text.contains("aliases:") && text.contains("Shrike") && text.contains(&w.shrike),
        "{text}"
    );
    // the user writes a description and another alias by hand; both are kept
    std::fs::write(
        &note_path,
        text.replace("- Shrike", "- Shrike\n  - Сорокопуд") + "Сумка з лінійки Cube.\n",
    )
    .unwrap();
    labels::add_alias(&con, w.space(), &w.shrike, "Cube bag").unwrap();
    let text = std::fs::read_to_string(&note_path).unwrap();
    assert!(
        text.contains("Сорокопуд")
            && text.contains("Cube bag")
            && text.ends_with("Сумка з лінійки Cube.\n"),
        "{text}"
    );
    // typed words find it, plain or as written in a file
    assert_eq!(run(&w, json!({"label": "shrike"})).unwrap(), [1, 3]);
    assert_eq!(run(&w, json!({"label": "[[Сорокопуд]]"})).unwrap(), [1, 3]);
    let index = Index::load(&con, w.space()).unwrap();
    assert_eq!(
        index.get(&w.shrike).unwrap().description.as_deref(),
        Some("Сумка з лінійки Cube.")
    );
    let s = index.suggest("shr", None, 5);
    assert_eq!(s[0].0.id, w.shrike);
    assert_eq!(s[0].1, Some("Shrike"));
    // a word that already means another label is refused; so is the label's own name
    assert!(labels::add_alias(&con, w.space(), &w.red, "Сорокопуд")
        .unwrap_err()
        .contains("Шрайк"));
    assert!(labels::add_alias(&con, w.space(), &w.shrike, "шрайк").is_err());
    assert!(labels::add_alias(&con, w.space(), &w.shrike, "[[a|b]] x").is_err());
    // taken off again
    let (label, still) = labels::remove_alias(&con, w.space(), &w.shrike, "Сорокопуд").unwrap();
    assert!(!still && !label.aliases.iter().any(|a| a.text == "Сорокопуд"));
    assert!(run(&w, json!({"label": "Сорокопуд"})).is_err());
    // «Shrike» is the same word in the other alphabet, so it finds «Шрайк» even without an alias
    labels::remove_alias(&con, w.space(), &w.shrike, "Shrike").unwrap();
    assert_eq!(run(&w, json!({"label": "Shrike"})).unwrap(), [1, 3]);
}

#[test]
fn hand_written_notes() {
    let w = world();
    let dir = notes::dir(w.space());
    std::fs::create_dir_all(&dir).unwrap();
    // no id: it belongs to the label of its file name
    std::fs::write(
        dir.join("Карпати.md"),
        "---\naliases: [Karpaty, Горгани]\n---\nПоходи.\n",
    )
    .unwrap();
    // an id the archive does not have: a warning, nothing else
    std::fs::write(dir.join("Старе.md"), "---\nid: nope\naliases: [x]\n---\n").unwrap();
    std::fs::write(dir.join("Зламане.md"), "---\naliases: [\n").unwrap();
    let con = w.con();
    let index = Index::load(&con, w.space()).unwrap();
    assert_eq!(
        index.resolve("karpaty", None),
        Resolved::One(w.carpathians.clone())
    );
    assert_eq!(
        index.resolve("Горгани", Some("Місця")),
        Resolved::One(w.carpathians.clone())
    );
    assert_eq!(index.warnings.len(), 2, "{:?}", index.warnings);
}

#[test]
fn slices_are_saved_reopened_and_follow_a_rename() {
    let w = world();
    let con = w.con();
    let index = Index::load(&con, w.space()).unwrap();
    let mut f = Filter::from_json(
        &json!({"filter": {"all": [{"place": "Карпати"}, {"not": {"person": "Оля"}}]}}),
    )
    .unwrap();
    f.cond.resolve(&index).unwrap();
    let saved = slices::save(w.space(), "Карпати без Олі", &f, None).unwrap();
    let text = std::fs::read_to_string(slices::dir(w.space()).join("Карпати без Олі.md")).unwrap();
    assert!(
        text.contains("[[Карпати]]")
            && text.contains(&w.carpathians)
            && text.contains("skrynia: slice"),
        "{text}"
    );
    // the same name again is refused, nothing overwritten unasked
    assert!(slices::save(w.space(), "карпати без олі", &f, None)
        .unwrap_err()
        .contains("уже є"));
    // the user adds a field and a description by hand; saving over keeps both
    let p = slices::dir(w.space()).join(format!("{}.md", saved.file));
    std::fs::write(
        &p,
        text.replace("sort:", "view: cards\nsort:") + "Для Петра.\n",
    )
    .unwrap();
    f.sort = Sort::Oldest;
    slices::save(w.space(), "Карпати без Олі", &f, Some(&saved.file)).unwrap();
    let again = slices::open(w.space(), &saved.file).unwrap();
    assert_eq!(again.doc.head["view"], json!("cards"));
    assert_eq!(again.description(), "Для Петра.");
    assert_eq!(slices::list(w.space()).len(), 1);
    // the label is renamed in the archive: the slice finds it by id and shows the new name
    drop(con);
    let mut a = Archive::open(w.space().join("skrynia.sqlite")).unwrap();
    a.write(|c| {
        c.execute(
            "UPDATE labels SET name='Карпатські гори' WHERE id=?",
            [&w.carpathians],
        )?;
        Ok(())
    })
    .unwrap();
    let con = w.con();
    let index = Index::load(&con, w.space()).unwrap();
    let mut f = again.filter().unwrap();
    f.cond.resolve(&index).unwrap();
    assert!(f
        .cond
        .to_json(false)
        .to_string()
        .contains("Карпатські гори"));
    let page = filter::run(&con, &f, 10, 0).unwrap();
    assert_eq!(page.ids, vec![w.files[1].clone()]);
    // a slice from a newer version is not opened as if it were understood
    std::fs::write(
        slices::dir(w.space()).join("Нове.md"),
        "---\nskrynia: slice\nformat: 9\nname: Нове\n---\n",
    )
    .unwrap();
    assert!(slices::open(w.space(), "Нове")
        .unwrap()
        .filter()
        .unwrap_err()
        .contains("новіша"));
    assert!(slices::open(w.space(), "../skrynia").is_err());
    let _ = Cond::All(vec![]);
}

#[test]
fn words_inside_files_and_labels_kept_as_typed() {
    let w = world();
    let p = w.space().join("skrynia.sqlite");
    let mut a = Archive::open(&p).unwrap();
    a.write(|con| {
        // files 1 and 3 are read: their text is in the index; file 4 is not read yet, only its folder is known
        for (n, body) in [(0, "гори озеро вранці"), (2, "студія стіл")] {
            con.execute(
                "INSERT INTO search(file_id,name,path,body,labels) VALUES(?,'','',?,'')",
                params![w.files[n], body],
            )?;
        }
        con.execute(
            "INSERT INTO origins(file_id,path,rel,seen_at) VALUES(?,'/x/Лекала/a.pdf','Імпорт/Лекала/a.pdf','2026-01-01')",
            params![w.files[3]],
        )?;
        Ok(())
    })
    .unwrap();
    assert_eq!(run(&w, json!({"text": "озеро"})).unwrap(), [1]);
    assert_eq!(run(&w, json!({"text": "Лекала"})).unwrap(), [4]);
    assert_eq!(
        run(
            &w,
            json!({"all": [{"label": "Шрайк"}, {"not": {"text": "студія"}}]})
        )
        .unwrap(),
        [1]
    );
    // a word kept though no label has that name finds nothing, but does not spoil an «або»
    assert!(run(&w, json!({"unknown": "Шрайкк"})).unwrap().is_empty());
    assert_eq!(
        run(
            &w,
            json!({"any": [{"unknown": "Шрайкк"}, {"label": "Шрайк червоний"}]})
        )
        .unwrap(),
        [2, 3]
    );
    // both are kept in a saved slice as they are
    let c = Cond::from_json(&json!({"any": [{"text": "озеро"}, {"unknown": "Шрайкк"}]})).unwrap();
    assert_eq!(
        c.to_json(true),
        json!({"any": [{"text": "озеро"}, {"unknown": "Шрайкк"}]})
    );
}

#[test]
fn a_slice_is_renamed_and_its_file_follows() {
    let w = world();
    let con = w.con();
    let index = Index::load(&con, w.space()).unwrap();
    let mut f = Filter::from_json(&json!({"filter": {"label": "Шрайк"}})).unwrap();
    f.cond.resolve(&index).unwrap();
    let a = slices::save(w.space(), "Шрайк", &f, None).unwrap();
    slices::save(w.space(), "Оля", &f, None).unwrap();
    // a name another slice has is refused
    assert!(slices::rename(w.space(), &a.file, "оля")
        .unwrap_err()
        .contains("уже є"));
    let b = slices::rename(w.space(), &a.file, "Вироби").unwrap();
    assert_eq!(b.name, "Вироби");
    assert!(slices::dir(w.space()).join("Вироби.md").is_file());
    assert!(!slices::dir(w.space()).join("Шрайк.md").exists());
    assert_eq!(slices::list(w.space()).len(), 2);
    // only the case changes: the same file
    let c = slices::rename(w.space(), &b.file, "вироби").unwrap();
    assert_eq!(c.file, b.file);
    assert_eq!(slices::open(w.space(), &c.file).unwrap().name, "вироби");
}

#[test]
fn months_and_dates_follow_the_order() {
    let w = world();
    let con = w.con();
    let index = Index::load(&con, w.space()).unwrap();
    for sort in [Sort::Newest, Sort::Oldest] {
        let mut f = Filter::from_json(&json!({"filter": {"all": []}})).unwrap();
        f.sort = sort;
        f.cond.resolve(&index).unwrap();
        let page = filter::run(&con, &f, 100, 0).unwrap();
        assert_eq!(page.ids.len(), page.whens.len());
        let months = filter::months(&con, &f).unwrap();
        // every file is in one month, and the months come in the files' order
        assert_eq!(months.iter().map(|(_, n)| n).sum::<i64>(), page.total);
        let seen: Vec<String> = page
            .whens
            .iter()
            .map(|w| w.as_deref().unwrap_or("").chars().take(7).collect())
            .fold(Vec::new(), |mut v, m| {
                if v.last() != Some(&m) {
                    v.push(m);
                }
                v
            });
        let listed: Vec<String> = months.iter().map(|(m, _)| m.clone()).collect();
        assert_eq!(seen, listed);
    }
}

#[test]
fn a_deleted_slice_comes_back_and_a_save_can_be_taken_back() {
    let w = world();
    let con = w.con();
    let index = Index::load(&con, w.space()).unwrap();
    let mut f = Filter::from_json(&json!({"filter": {"place": "Карпати"}})).unwrap();
    f.cond.resolve(&index).unwrap();
    let s = slices::save(w.space(), "Гори", &f, None).unwrap();
    // saved over: the old text can be put back as it was
    let before = slices::text(w.space(), &s.file).unwrap();
    f.sort = Sort::Oldest;
    slices::save(w.space(), "Гори", &f, Some(&s.file)).unwrap();
    assert_ne!(slices::text(w.space(), &s.file).unwrap(), before);
    // what another program wrote into the file since then stays
    let path = slices::dir(w.space()).join(format!("{}.md", s.file));
    let now = slices::text(w.space(), &s.file).unwrap();
    std::fs::write(&path, format!("{now}Для сайту\n")).unwrap();
    slices::put_back(w.space(), &s.file, &before).unwrap();
    let back = slices::open(w.space(), &s.file).unwrap();
    assert_eq!(back.doc.head.get("sort"), Some(&json!("newest")));
    assert_eq!(back.description(), "Для сайту");
    // deleted: gone from the list, kept aside, and back with «Скасувати»
    let kept = slices::delete(w.space(), &s.file).unwrap();
    assert!(slices::list(w.space()).is_empty());
    assert!(slices::open(w.space(), &s.file).is_err());
    let back = slices::restore(w.space(), &kept).unwrap();
    assert_eq!(back.name, "Гори");
    assert_eq!(slices::list(w.space()).len(), 1);
    assert!(slices::restore(w.space(), &kept).is_err());
    // a name taken meanwhile is not overwritten by a restore
    let kept = slices::delete(w.space(), &back.file).unwrap();
    slices::save(w.space(), "Гори", &f, None).unwrap();
    assert!(slices::restore(w.space(), &kept).unwrap_err().contains("уже є"));
    assert!(slices::restore(w.space(), "../x").is_err());
}


#[test]
fn labels_are_found_by_any_word_a_part_or_a_slip() {
    // the user, 2026-12-14: «мітка Crystal Plus Hester… починаю писати Plus — нічого не знаходить»
    let w = world();
    let mut a = Archive::open(w.space().join("skrynia.sqlite")).unwrap();
    let crystal = a
        .write(|con| Ok(label(con, "Crystal Plus Hester", "tag")))
        .unwrap();
    let con = w.con();
    labels::add_alias(&con, w.space(), &w.olya, "Ольга Петрівна").unwrap();
    let index = Index::load(&con, w.space()).unwrap();
    let first = |q: &str| {
        index
            .suggest(q, None, 5)
            .first()
            .map(|(l, a)| (l.id.clone(), a.map(str::to_string)))
    };
    for q in ["Plus", "plus", "hes crys", "lus", "crstl", "cph", "Hetser", "plsu", "CRYSTAL+HESTER"] {
        assert_eq!(first(q), Some((crystal.clone(), None)), "{q}");
    }
    // the start of a name still comes before a word inside another name
    let s: Vec<String> = index
        .suggest("шр", None, 5)
        .into_iter()
        .map(|(l, _)| l.name.clone())
        .collect();
    assert_eq!(s[..2], ["Шрайк", "Шрайк червоний"]);
    // «черв» is the start of a word of «Шрайк червоний»; «червний» a slip in it
    assert_eq!(first("черв").unwrap().0, w.red);
    assert_eq!(first("червний").unwrap().0, w.red);
    // an alias is found by its second word too, and told as the alias it was found by
    assert_eq!(
        first("петрівна"),
        Some((w.olya.clone(), Some("Ольга Петрівна".into())))
    );
    // letters picked from the middle of far words are not a hit
    assert!(index.suggest("ytr", None, 5).is_empty());
}
