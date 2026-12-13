//! When the story says it happened: Ukrainian dates as people say them, each turned into a span of days.
//!
//! - «12 грудня», «дванадцятого грудня», «12 грудня 2025 року», «12.12.2025», «12.12»;
//! - «у грудні», «грудень 2025», «у 2023 році», «2019»;
//! - «сьогодні», «вчора», «позавчора», «минулого тижня», «на вихідних», «минулого місяця», «торік»,
//!   «цього року»;
//! - «влітку», «взимку 2022», «восени», «навесні»;
//! - «на Новий рік», «на Різдво».
//!
//! A date without a year is the last one on or before the reference day (the newest date among the
//! batch's files, or today): «12 грудня» said in March is last December.

use chrono::{Datelike, Duration, NaiveDate};

/// A span of days the story names (both ends included), with the words it was heard in.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub heard: String,
    /// A single day was named (not a month, a season or a year).
    pub day: bool,
}

const GENITIVE: [&str; 12] = [
    "січня",
    "лютого",
    "березня",
    "квітня",
    "травня",
    "червня",
    "липня",
    "серпня",
    "вересня",
    "жовтня",
    "листопада",
    "грудня",
];
const LOCATIVE: [&str; 12] = [
    "січні",
    "лютому",
    "березні",
    "квітні",
    "травні",
    "червні",
    "липні",
    "серпні",
    "вересні",
    "жовтні",
    "листопаді",
    "грудні",
];
const NOMINATIVE: [&str; 12] = [
    "січень",
    "лютий",
    "березень",
    "квітень",
    "травень",
    "червень",
    "липень",
    "серпень",
    "вересень",
    "жовтень",
    "листопад",
    "грудень",
];

/// Ordinal stems 1..=31 (the order matters: the longest stem that fits wins).
const ORDINALS: [(&str, u32); 21] = [
    ("дев'ятнадцят", 19),
    ("вісімнадцят", 18),
    ("сімнадцят", 17),
    ("шістнадцят", 16),
    ("п'ятнадцят", 15),
    ("чотирнадцят", 14),
    ("тринадцят", 13),
    ("дванадцят", 12),
    ("одинадцят", 11),
    ("тридцят", 30),
    ("двадцят", 20),
    ("четверт", 4),
    ("дев'ят", 9),
    ("десят", 10),
    ("восьм", 8),
    ("перш", 1),
    ("друг", 2),
    ("трет", 3),
    ("п'ят", 5),
    ("шост", 6),
    ("сьом", 7),
];

fn ordinal(word: &str) -> Option<u32> {
    for (stem, n) in ORDINALS {
        if let Some(rest) = word.strip_prefix(stem) {
            if ["ого", "е", "є", "ього", "ий", "ій", "ім", "ьому", "ому"].contains(&rest)
            {
                return Some(n);
            }
        }
    }
    None
}

/// A day of the month said as digits or words («25», «двадцять п'ятого»); how many words it took.
fn day_at(w: &[String], i: usize) -> Option<(u32, usize)> {
    let word = w.get(i)?;
    if let Ok(n) = word.parse::<u32>() {
        return (1..=31).contains(&n).then_some((n, 1));
    }
    if word == "двадцять" || word == "тридцять" {
        let tens = if word == "двадцять" { 20 } else { 30 };
        if let Some(n) = w.get(i + 1).and_then(|x| ordinal(x)).filter(|n| *n < 10) {
            return (tens + n <= 31).then_some((tens + n, 2));
        }
        return None;
    }
    ordinal(word).map(|n| (n, 1))
}

fn month_in(list: &[&str; 12], word: &str) -> Option<u32> {
    list.iter().position(|m| *m == word).map(|p| p as u32 + 1)
}

fn year_at(w: &[String], i: usize) -> Option<(i32, usize)> {
    let y: i32 = w.get(i)?.parse().ok()?;
    if !(1900..=2100).contains(&y) {
        return None;
    }
    let tail = match w.get(i + 1).map(String::as_str) {
        Some("року" | "рік" | "році" | "р") => 2,
        _ => 1,
    };
    Some((y, tail))
}

fn last_day(year: i32, month: u32) -> NaiveDate {
    let (y, m) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1).unwrap() - Duration::days(1)
}

/// The year for a day or month without one: the last such day on or before `today`.
fn year_for(today: NaiveDate, month: u32, day: u32) -> i32 {
    match NaiveDate::from_ymd_opt(today.year(), month, day.min(28)) {
        Some(d) if d <= today => today.year(),
        _ => today.year() - 1,
    }
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace(['’', 'ʼ', '`'], "'")
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '.' || c == '-'))
        .map(|w| w.trim_matches(|c| c == '.' || c == '-').to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

fn season(word: &str) -> Option<u32> {
    // the first month of the season
    match word {
        "взимку" | "зимою" | "узимку" | "зима" | "зимі" | "зиму" => {
            Some(12)
        }
        "навесні" | "весною" | "весна" | "весні" | "весну" => Some(3),
        "влітку" | "улітку" | "літом" | "літо" | "літа" | "літі" => {
            Some(6)
        }
        "восени" | "осінню" | "осінь" | "осені" => Some(9),
        _ => None,
    }
}

fn season_span(first: u32, year: i32) -> (NaiveDate, NaiveDate) {
    if first == 12 {
        // winter of a year: its December and the next January and February
        (
            NaiveDate::from_ymd_opt(year, 12, 1).unwrap(),
            last_day(year + 1, 2),
        )
    } else {
        (
            NaiveDate::from_ymd_opt(year, first, 1).unwrap(),
            last_day(year, first + 2),
        )
    }
}

/// Every span of days the text names, in the order said.
pub fn spans(text: &str, today: NaiveDate) -> Vec<Span> {
    let w = words(text);
    let mut out = Vec::new();
    let mut i = 0;
    let push =
        |out: &mut Vec<Span>, from: NaiveDate, to: NaiveDate, heard: &[String], day: bool| {
            out.push(Span {
                from,
                to,
                heard: heard.join(" "),
                day,
            })
        };
    while i < w.len() {
        let word = w[i].as_str();
        // 12.12.2025, 12.12.25, 12.12
        let parts: Vec<&str> = word.split('.').collect();
        if parts.len() >= 2
            && parts.len() <= 3
            && parts
                .iter()
                .all(|p| p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty())
        {
            let d: u32 = parts[0].parse().unwrap_or(0);
            let m: u32 = parts[1].parse().unwrap_or(0);
            let y = match parts.get(2) {
                Some(y) if y.len() == 2 => y.parse::<i32>().ok().map(|y| 2000 + y),
                Some(y) if y.len() == 4 => y.parse::<i32>().ok(),
                Some(_) => None,
                None => Some(year_for(today, m.clamp(1, 12), d.clamp(1, 31))),
            };
            if let Some(date) = y.and_then(|y| NaiveDate::from_ymd_opt(y, m, d)) {
                push(&mut out, date, date, &w[i..=i], true);
                i += 1;
                continue;
            }
        }
        // a day and a month («12 грудня», «двадцять п'ятого грудня»), maybe a year
        if let Some((d, n)) = day_at(&w, i) {
            if let Some(m) = w.get(i + n).and_then(|x| month_in(&GENITIVE, x)) {
                let (y, took) = match year_at(&w, i + n + 1) {
                    Some((y, t)) => (y, t),
                    None => (year_for(today, m, d), 0),
                };
                if let Some(date) = NaiveDate::from_ymd_opt(y, m, d) {
                    push(&mut out, date, date, &w[i..i + n + 1 + took], true);
                    i += n + 1 + took;
                    continue;
                }
            }
        }
        // a month alone («у грудні», «грудень 2025»)
        if let Some(m) = month_in(&LOCATIVE, word).or_else(|| month_in(&NOMINATIVE, word)) {
            let (y, took) = match year_at(&w, i + 1) {
                Some((y, t)) => (y, t),
                None => (year_for(today, m, 1), 0),
            };
            let from = NaiveDate::from_ymd_opt(y, m, 1).unwrap();
            push(&mut out, from, last_day(y, m), &w[i..=i + took], false);
            i += 1 + took;
            continue;
        }
        // a season, maybe with a year («влітку 2024», «минулого літа», «цього літа»)
        if let Some(first) = season(word) {
            let (y, took) = match year_at(&w, i + 1) {
                Some((y, t)) => (y, t),
                None => {
                    let start = if first == 12 { 12 } else { first };
                    let mut y = year_for(today, start, 1);
                    if i > 0 && w[i - 1] == "минулого" {
                        y -= 1;
                    }
                    (y, 0)
                }
            };
            let (from, to) = season_span(first, y);
            let from_i = if i > 0
                && ["минулого", "цього", "цієї", "минулої"].contains(&w[i - 1].as_str())
            {
                i - 1
            } else {
                i
            };
            push(&mut out, from, to, &w[from_i..=i + took], false);
            i += 1 + took;
            continue;
        }
        // a year alone («у 2023 році», «2019»)
        if let Some((y, took)) = year_at(&w, i) {
            push(
                &mut out,
                NaiveDate::from_ymd_opt(y, 1, 1).unwrap(),
                NaiveDate::from_ymd_opt(y, 12, 31).unwrap(),
                &w[i..i + took],
                false,
            );
            i += took;
            continue;
        }
        // relative days
        let next = w.get(i + 1).map(String::as_str);
        let rel: Option<(NaiveDate, NaiveDate, usize, bool)> = match (word, next) {
            ("сьогодні", _) => Some((today, today, 1, true)),
            ("вчора" | "учора", _) => Some((
                today - Duration::days(1),
                today - Duration::days(1),
                1,
                true,
            )),
            ("позавчора", _) => Some((
                today - Duration::days(2),
                today - Duration::days(2),
                1,
                true,
            )),
            ("минулого", Some("тижня")) | ("минулому", Some("тижні")) => {
                let monday =
                    today - Duration::days(i64::from(today.weekday().num_days_from_monday()) + 7);
                Some((monday, monday + Duration::days(6), 2, false))
            }
            ("вихідних" | "вихідні", _) => {
                // the last Saturday and Sunday before today
                let mut sat = today - Duration::days(1);
                while sat.weekday() != chrono::Weekday::Sat {
                    sat -= Duration::days(1);
                }
                Some((sat, sat + Duration::days(1), 1, false))
            }
            ("минулого", Some("місяця")) => {
                let first = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap()
                    - Duration::days(1);
                Some((
                    NaiveDate::from_ymd_opt(first.year(), first.month(), 1).unwrap(),
                    first,
                    2,
                    false,
                ))
            }
            ("торік", _) | ("минулого", Some("року")) => {
                let y = today.year() - 1;
                Some((
                    NaiveDate::from_ymd_opt(y, 1, 1).unwrap(),
                    NaiveDate::from_ymd_opt(y, 12, 31).unwrap(),
                    if word == "торік" { 1 } else { 2 },
                    false,
                ))
            }
            ("цього", Some("року")) => Some((
                NaiveDate::from_ymd_opt(today.year(), 1, 1).unwrap(),
                today,
                2,
                false,
            )),
            ("новий", Some("рік")) => {
                let y = if today.month() == 12 && today.day() == 31 {
                    today.year()
                } else {
                    today.year() - 1
                };
                let eve = NaiveDate::from_ymd_opt(y, 12, 31).unwrap();
                Some((eve, eve + Duration::days(1), 2, false))
            }
            (w0, _) if w0.starts_with("новорічн") => {
                let y = if today.month() == 12 && today.day() == 31 {
                    today.year()
                } else {
                    today.year() - 1
                };
                let eve = NaiveDate::from_ymd_opt(y, 12, 31).unwrap();
                Some((eve, eve + Duration::days(1), 1, false))
            }
            (w0, _) if w0.starts_with("різдв") => {
                let y = year_for(today, 12, 24);
                let d = NaiveDate::from_ymd_opt(y, 12, 24).unwrap();
                Some((d, d + Duration::days(1), 1, false))
            }
            _ => None,
        };
        if let Some((from, to, took, day)) = rel {
            push(&mut out, from, to, &w[i..i + took], day);
            i += took;
            continue;
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn one(text: &str, today: NaiveDate) -> (NaiveDate, NaiveDate, bool) {
        let s = spans(text, today);
        assert_eq!(s.len(), 1, "{text}: {s:?}");
        (s[0].from, s[0].to, s[0].day)
    }

    #[test]
    fn days_as_said() {
        let today = d(2026, 12, 12);
        assert_eq!(
            one("це було 12 грудня", today),
            (d(2026, 12, 12), d(2026, 12, 12), true)
        );
        assert_eq!(
            one("дванадцятого грудня", today),
            (d(2026, 12, 12), d(2026, 12, 12), true)
        );
        // not yet this year: last year's
        assert_eq!(
            one("двадцять п'ятого грудня", today),
            (d(2025, 12, 25), d(2025, 12, 25), true)
        );
        assert_eq!(one("3 травня 2019 року", today).0, d(2019, 5, 3));
        assert_eq!(one("фото від 05.06.2021", today).0, d(2021, 6, 5));
        assert_eq!(one("12.12.25", today).0, d(2025, 12, 12));
        assert_eq!(one("першого вересня", today).0, d(2026, 9, 1));
        let s = spans("12 грудня 2025 року", today);
        assert_eq!(s[0].heard, "12 грудня 2025 року");
    }

    #[test]
    fn months_seasons_years() {
        let today = d(2026, 3, 10);
        assert_eq!(
            one("у грудні", today),
            (d(2025, 12, 1), d(2025, 12, 31), false)
        );
        assert_eq!(
            one("грудень 2023", today),
            (d(2023, 12, 1), d(2023, 12, 31), false)
        );
        assert_eq!(
            one("у 2019 році", today),
            (d(2019, 1, 1), d(2019, 12, 31), false)
        );
        assert_eq!(one("влітку", today), (d(2025, 6, 1), d(2025, 8, 31), false));
        assert_eq!(
            one("взимку 2022", today),
            (d(2022, 12, 1), d(2023, 2, 28), false)
        );
        assert_eq!(
            one("на Новий рік", today),
            (d(2025, 12, 31), d(2026, 1, 1), false)
        );
        assert_eq!(
            one("на Різдво", today),
            (d(2025, 12, 24), d(2025, 12, 25), false)
        );
    }

    #[test]
    fn relative_days() {
        let today = d(2026, 12, 12); // a Saturday
        assert_eq!(one("вчора", today).0, d(2026, 12, 11));
        assert_eq!(one("позавчора", today).0, d(2026, 12, 10));
        assert_eq!(
            one("минулого тижня", today),
            (d(2026, 11, 30), d(2026, 12, 6), false)
        );
        assert_eq!(
            one("на вихідних", today),
            (d(2026, 12, 5), d(2026, 12, 6), false)
        );
        assert_eq!(
            one("минулого місяця", today),
            (d(2026, 11, 1), d(2026, 11, 30), false)
        );
        assert_eq!(one("торік", today).0, d(2025, 1, 1));
    }

    #[test]
    fn nothing_where_nothing_is_said() {
        let today = d(2026, 12, 12);
        assert!(spans("ми гуляли з Андрієм у Карпатах, 3 фото", today).is_empty());
        assert!(spans("купили 12 яблук", today).is_empty());
    }
}
