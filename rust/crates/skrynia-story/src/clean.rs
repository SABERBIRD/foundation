//! The tidy version of what was said: the text the note keeps (the user's rule of 2026-12-12: «щоб
//! агенти підчищали … коми ставлять, … повторювані слова прибирали»). It runs on the computer, after the
//! accurate pass, and only tidies: it never adds a word, never changes one, and keeps paragraphs.
//!
//! - sounds of thinking («е», «ем», «мм»), «ну» (he named it himself) and words cut off half-way («кра-
//!   красоту») go;
//! - a word said as a pause between commas («, ну, », «, цей, », «, тобто, ») goes;
//! - a word or two said again at once («тоді, тоді, тоді», «щоб е, щоб») is kept once;
//! - nothing else changes: no word is replaced or moved, no paragraph is joined or split, the style stays
//!   his («нам не треба стилістично текст прикрашати, нам треба тільки пунктуаційно зробити його вірним і
//!   читабельним», 2026-12-12). It is a fixed set of rules, not a model that rewrites;
//! - spaces and commas around the punctuation are set right, a sentence starts with a capital letter and
//!   ends with a full stop.
//!
//! The raw text is not kept (the user's word of 2026-12-12): the original recording lies beside the note,
//! and the text can be heard again from it.

/// Sounds of thinking: always dropped.
const SOUNDS: [&str; 17] = [
    "ну", "е", "ее", "еее", "е-е", "е-е-е", "ем", "емм", "м", "мм", "ммм", "хм", "гм", "а-а",
    "е-м", "у-у", "ееее",
];

/// A comma that followed a sound of thinking (see [`tidy`]).
const SOFT: char = '\u{1}';

/// Words before which a comma belongs in Ukrainian; a soft comma stays only before them.
const NEEDS_COMMA: [&str; 18] = [
    "але",
    "а",
    "що",
    "як",
    "бо",
    "тому",
    "щоб",
    "коли",
    "де",
    "який",
    "яка",
    "яке",
    "які",
    "хоча",
    "якщо",
    "поки",
    "проте",
    "куди",
];

/// Words that fill a pause: dropped only when they stand alone between commas (or open a sentence with a
/// comma after them), where they carry no meaning.
const PAUSES: [&str; 12] = [
    "цей",
    "ця",
    "це саме",
    "этот",
    "это",
    "тобто",
    "значить",
    "короче",
    "типу",
    "як би",
    "ось",
    "от",
];

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    /// `,` `.` `!` `?` `;` `:` `…`
    Mark(char),
    /// A paragraph break.
    Break,
}

fn norm(w: &str) -> String {
    w.to_lowercase().replace(['’', 'ʼ', '`'], "'")
}

fn tokens(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    for (pi, para) in text.split("\n\n").enumerate() {
        if para.trim().is_empty() {
            continue;
        }
        if pi > 0 && !out.is_empty() {
            out.push(Tok::Break);
        }
        let mut word = String::new();
        let flush = |w: &mut String, out: &mut Vec<Tok>| {
            if !w.is_empty() {
                out.push(Tok::Word(std::mem::take(w)));
            }
        };
        for c in para.chars() {
            match c {
                ',' | '.' | '!' | '?' | ';' | ':' | '…' => {
                    flush(&mut word, &mut out);
                    out.push(Tok::Mark(c));
                }
                c if c.is_whitespace() => flush(&mut word, &mut out),
                c => word.push(c),
            }
        }
        flush(&mut word, &mut out);
    }
    out
}

fn is_end(t: Option<&Tok>) -> bool {
    matches!(
        t,
        None | Some(Tok::Break) | Some(Tok::Mark('.' | '!' | '?' | '…'))
    )
}

/// The text with the sounds of thinking, pause words and repeats taken out, and punctuation set right.
pub fn tidy(text: &str) -> String {
    let t = tokens(text);
    // sounds of thinking (with a hyphen or a dash between them too); the comma said after one belonged to
    // the pause, so it turns soft: kept only where a sentence needs it
    let sound = |x: &Tok| match x {
        Tok::Word(w) => {
            // a word cut off half-way («кра- красоту», «об-»)
            if w.chars().count() > 1 && (w.ends_with('-') || w.ends_with('—')) {
                return true;
            }
            let n = norm(w.trim_matches(|c: char| c == '-' || c == '—'));
            n.is_empty() || SOUNDS.contains(&n.as_str())
        }
        _ => false,
    };
    let mut kept = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        if sound(&t[i]) {
            if t.get(i + 1) == Some(&Tok::Mark(',')) {
                kept.push(Tok::Mark(SOFT));
                i += 1;
            }
        } else {
            kept.push(t[i].clone());
        }
        i += 1;
    }
    let mut t = kept;
    // pause words: one or two words alone between a comma (or a sentence's start) and a comma
    let mut changed = true;
    while changed {
        changed = false;
        let mut i = 0;
        while i < t.len() {
            for len in [2usize, 1] {
                if i + len >= t.len() {
                    continue;
                }
                let words: Option<Vec<String>> = t[i..i + len]
                    .iter()
                    .map(|x| match x {
                        Tok::Word(w) => Some(norm(w)),
                        _ => None,
                    })
                    .collect();
                let Some(words) = words else { continue };
                let phrase = words.join(" ");
                if !PAUSES.contains(&phrase.as_str()) {
                    continue;
                }
                let before = if i == 0 { None } else { t.get(i - 1) };
                let after = t.get(i + len);
                let comma = |x: Option<&Tok>| matches!(x, Some(Tok::Mark(',' | SOFT)));
                let opens = is_end(before) || comma(before);
                if opens && comma(after) {
                    // drop the words and the comma after them
                    t.drain(i..i + len + 1);
                    changed = true;
                    break;
                }
            }
            i += 1;
        }
    }
    // repeats: the same one or two words again at once, commas between them don't count
    let mut changed = true;
    while changed {
        changed = false;
        'outer: for len in [2usize, 1] {
            let words: Vec<(usize, String)> = t
                .iter()
                .enumerate()
                .filter_map(|(i, x)| match x {
                    Tok::Word(w) => Some((i, norm(w))),
                    _ => None,
                })
                .collect();
            for k in 0..words.len() {
                if k + 2 * len > words.len() {
                    break;
                }
                let first: Vec<&str> = words[k..k + len].iter().map(|(_, w)| w.as_str()).collect();
                let second: Vec<&str> = words[k + len..k + 2 * len]
                    .iter()
                    .map(|(_, w)| w.as_str())
                    .collect();
                if first != second {
                    continue;
                }
                // only commas (or nothing) may stand between and inside the two
                let from = words[k].0;
                let to = words[k + 2 * len - 1].0;
                if t[from..=to].iter().any(|x| {
                    matches!(x, Tok::Mark(c) if *c != ',' && *c != SOFT) || *x == Tok::Break
                }) {
                    continue;
                }
                let first_end = words[k + len - 1].0;
                t.drain(first_end + 1..=to);
                changed = true;
                break 'outer;
            }
        }
    }
    // punctuation: no comma at a sentence's start, no two marks together (the stronger stays)
    let mut out: Vec<Tok> = Vec::new();
    let n = t.len();
    let mut t = t;
    for i in 0..n {
        if t[i] == Tok::Mark(SOFT) {
            let next_needs = matches!(t.get(i + 1), Some(Tok::Word(w)) if NEEDS_COMMA.contains(&norm(w).as_str()));
            let prev_word = i > 0 && matches!(t[i - 1], Tok::Word(_));
            t[i] = if next_needs && prev_word {
                Tok::Mark(',')
            } else {
                Tok::Mark('\u{0}')
            };
        }
    }
    t.retain(|x| *x != Tok::Mark('\u{0}'));
    for x in t {
        match x {
            Tok::Mark(c) => match out.last().cloned() {
                None | Some(Tok::Break) => {}
                Some(Tok::Mark(p)) => {
                    if p == ',' && c != ',' {
                        out.pop();
                        out.push(Tok::Mark(c));
                    }
                }
                Some(Tok::Word(_)) => out.push(Tok::Mark(c)),
            },
            Tok::Break => {
                if let Some(Tok::Mark(',')) = out.last() {
                    out.pop();
                }
                if !matches!(out.last(), None | Some(Tok::Break)) {
                    out.push(Tok::Break);
                }
            }
            w => out.push(w),
        }
    }
    while matches!(out.last(), Some(Tok::Break) | Some(Tok::Mark(','))) {
        out.pop();
    }
    // write it out
    let mut s = String::new();
    let mut capital = true;
    let mut last_word = false;
    for (i, x) in out.iter().enumerate() {
        match x {
            Tok::Word(w) => {
                if last_word || matches!(out.get(i.wrapping_sub(1)), Some(Tok::Mark(_))) {
                    s.push(' ');
                }
                if capital {
                    let mut cs = w.chars();
                    if let Some(c) = cs.next() {
                        s.extend(c.to_uppercase());
                        s.push_str(cs.as_str());
                    }
                } else {
                    s.push_str(w);
                }
                capital = false;
                last_word = true;
            }
            Tok::Mark(c) => {
                s.push(*c);
                capital = matches!(c, '.' | '!' | '?' | '…');
                last_word = false;
            }
            Tok::Break => {
                if !matches!(
                    out.get(i.wrapping_sub(1)),
                    Some(Tok::Mark('.' | '!' | '?' | '…' | ':'))
                ) {
                    s.push('.');
                }
                s.push_str("\n\n");
                capital = true;
                last_word = false;
            }
        }
    }
    if !s.is_empty() && !matches!(out.last(), Some(Tok::Mark('.' | '!' | '?' | '…'))) {
        s.push('.');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::tidy;

    #[test]
    fn his_own_words() {
        // from the call of 2026-12-12, as speech recognition wrote it
        assert_eq!(
            tidy("Окей, тоді, тоді, тоді. І знову ж таки аудіо е, лежить е, як оригінальний файл."),
            "Окей, тоді. І знову ж таки аудіо лежить, як оригінальний файл."
        );
        assert_eq!(
            tidy("давай е, этот, давай реалізуємо зразу"),
            "Давай реалізуємо зразу."
        );
        assert_eq!(
            tidy("Ну, тобто робили красивий варіант. Правильно?"),
            "Тобто робили красивий варіант. Правильно?"
        );
    }

    #[test]
    fn keeps_what_means_something() {
        // «ну» inside a sentence, a word that repeats later (not at once), numbers
        assert_eq!(
            tidy("ми дуже втомились, але ми дійшли 12 грудня"),
            "Ми дуже втомились, але ми дійшли 12 грудня."
        );
        assert_eq!(
            tidy("Ми були в Карпатах з Андрієм."),
            "Ми були в Карпатах з Андрієм."
        );
        assert_eq!(tidy(""), "");
        assert_eq!(tidy("е, мм"), "");
    }

    fn content(text: &str) -> Vec<String> {
        text.split(|c: char| !(c.is_alphanumeric() || c == '\''))
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    }

    /// The tidy text's words, in order, are the said words with some left out: nothing new, nothing moved.
    fn kept_in_order(said: &str, tidy_text: &str) -> bool {
        let mut said = content(said).into_iter();
        content(tidy_text).iter().all(|w| said.any(|s| &s == w))
    }

    #[test]
    fn never_adds_or_moves_a_word() {
        for said in [
            "Тільки чуєш, тоді ж у нас там купа всього в фоні стоїть на черзі. об- м, щоб прочитати е, вміст фоток візуальний, ще там щось. Ну, коротше, в фоні купа всього працює.",
            "Там же головне, щоб коли при, е, розшифровка причісувалася, щоб її ніхто ж там сенс не міняв. а Чисто, от, чисто навести кра- красоту",
            "Не треба прям міняти абзаци тексту, щоб вивести якийсь сенс. Оце все нафіг.\n\nА в нас задача просто е, зробити текст більш читабельним.",
        ] {
            let t = tidy(said);
            assert!(kept_in_order(said, &t), "{said}\n→ {t}");
            assert_eq!(said.matches("\n\n").count(), t.matches("\n\n").count(), "paragraphs: {t}");
        }
    }

    #[test]
    fn repeats_of_two_words_and_paragraphs() {
        assert_eq!(
            tidy("це було це було на весіллі\n\nа потім ми поїхали додому,"),
            "Це було на весіллі.\n\nА потім ми поїхали додому."
        );
        assert_eq!(tidy("щоб е, щоб тоді"), "Щоб тоді.");
        assert_eq!(tidy(" , ну, так . "), "Так.");
    }
}
