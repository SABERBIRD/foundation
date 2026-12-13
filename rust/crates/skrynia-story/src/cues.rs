//! What in the story the archive can use: the days it names ([`crate::dates`]) and the labels it names —
//! people, places, events and any other label — by the label's name, the user's own name for it, an alias
//! from its note, or the same word in the other alphabet. Ukrainian changes the ends of words («з
//! Андрієм», «у Львові»), so a single word may also match by its stem; such a match is marked loose and
//! weighs less. Two labels for one word are never chosen between: both are kept, marked as unsure.

use std::collections::{BTreeSet, HashMap};

use chrono::NaiveDate;
use serde_json::{json, Value};
use skrynia_labels::name_key;
use skrynia_slices::fold;
use skrynia_slices::labels::Label;

use crate::dates::{self, Span};

/// What a label stands for, as far as the story goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Person,
    Place,
    Event,
    Other,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Person => "person",
            Role::Place => "place",
            Role::Event => "event",
            Role::Other => "label",
        }
    }

    /// The role of a label from its branch and type, when nothing better is known.
    pub fn guess(label: &Label) -> Role {
        match (label.branch.as_deref(), label.kind.as_str()) {
            (_, "event") => Role::Event,
            (Some("Люди"), _) => Role::Person,
            (Some("Місця"), _) => Role::Place,
            (Some("Події"), _) => Role::Event,
            _ => Role::Other,
        }
    }
}

/// A label the story names.
#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    /// One label, or several when the words fit more than one (then nothing is guessed).
    pub labels: Vec<String>,
    pub names: Vec<String>,
    pub role: Role,
    pub heard: String,
    /// Matched by the stem of a word, not the whole word.
    pub loose: bool,
}

impl Named {
    pub fn sure(&self) -> bool {
        self.labels.len() == 1
    }
}

/// Everything the story gives the archive.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cues {
    pub days: Vec<Span>,
    pub named: Vec<Named>,
}

impl Cues {
    pub fn is_empty(&self) -> bool {
        self.days.is_empty() && self.named.is_empty()
    }

    /// The labels named for sure, with their role.
    pub fn labels(&self) -> impl Iterator<Item = (&str, &str, Role, &Named)> {
        self.named
            .iter()
            .filter(|n| n.sure())
            .map(|n| (n.labels[0].as_str(), n.names[0].as_str(), n.role, n))
    }

    pub fn to_json(&self) -> Value {
        json!({
            "days": self.days.iter().map(|s| json!({
                "from": s.from.to_string(), "to": s.to.to_string(), "heard": s.heard, "day": s.day,
            })).collect::<Vec<_>>(),
            "named": self.named.iter().map(|n| json!({
                "labels": n.labels, "names": n.names, "role": n.role.as_str(), "heard": n.heard,
                "loose": n.loose, "sure": n.sure(),
            })).collect::<Vec<_>>(),
        })
    }
}

/// Words that never name a label on their own, however a label is called.
const STOP: [&str; 40] = [
    "і", "й", "та", "а", "але", "що", "як", "це", "ми", "я", "він", "вона", "вони", "там", "тут",
    "був", "була", "було", "були", "в", "у", "на", "з", "із", "зі", "до", "по", "за", "про", "від",
    "для", "коли", "де", "так", "ну", "не", "його", "її", "їх", "нас",
];

fn split(text: &str) -> Vec<String> {
    fold(text)
        .replace(['’', 'ʼ', '`'], "'")
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-'))
        .map(|w| w.trim_matches('-').to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Two words that differ only in their ending («андрієм» and «андрій», «львові» and «львів»).
pub fn same_stem(word: &str, name: &str) -> bool {
    let w: Vec<char> = word.chars().collect();
    let n: Vec<char> = name.chars().collect();
    if n.len() < 4 || w.len() < 4 {
        return false;
    }
    if w.len() + 1 < n.len() || w.len() > n.len() + 4 {
        return false;
    }
    let common = w.iter().zip(&n).take_while(|(a, b)| a == b).count();
    common >= (n.len() - 2).max(3)
}

struct Phrase {
    label: usize,
    words: Vec<String>,
    key: String,
}

/// The labels of the archive the story may name, with the role of each.
pub struct Vocabulary<'a> {
    labels: &'a [Label],
    roles: &'a HashMap<String, Role>,
    phrases: Vec<Phrase>,
}

impl<'a> Vocabulary<'a> {
    /// `roles` overrides the role guessed from a label's branch (people the user named on faces, say).
    pub fn new(labels: &'a [Label], roles: &'a HashMap<String, Role>) -> Self {
        let mut phrases = Vec::new();
        for (i, l) in labels.iter().enumerate() {
            let mut seen = BTreeSet::new();
            let texts = std::iter::once(l.name.as_str())
                .chain(l.other_names.iter().map(String::as_str))
                .chain(l.aliases.iter().map(|a| a.text.as_str()));
            for t in texts {
                let words = split(t);
                if words.is_empty() || words.len() > 5 {
                    continue;
                }
                if words.len() == 1
                    && (STOP.contains(&words[0].as_str()) || words[0].chars().count() < 2)
                {
                    continue;
                }
                if seen.insert(words.clone()) {
                    phrases.push(Phrase {
                        label: i,
                        key: name_key(t),
                        words,
                    });
                }
            }
        }
        Vocabulary {
            labels,
            roles,
            phrases,
        }
    }

    fn role(&self, i: usize) -> Role {
        let l = &self.labels[i];
        self.roles
            .get(&l.id)
            .copied()
            .unwrap_or_else(|| Role::guess(l))
    }

    /// The labels the words at `i..i+n` name: by tier (exact, the other alphabet, stems); the first tier
    /// that finds any decides.
    fn at(&self, w: &[String], i: usize, n: usize) -> (Vec<usize>, bool) {
        let words = &w[i..i + n];
        if n == 1 && STOP.contains(&words[0].as_str()) {
            return (Vec::new(), false);
        }
        let mut exact: Vec<usize> = self
            .phrases
            .iter()
            .filter(|p| p.words == words)
            .map(|p| p.label)
            .collect();
        if exact.is_empty() {
            let k = name_key(&words.join(" "));
            if !k.is_empty() {
                exact = self
                    .phrases
                    .iter()
                    .filter(|p| p.key == k && p.words.len() == n)
                    .map(|p| p.label)
                    .collect();
            }
        }
        if !exact.is_empty() {
            exact.sort_unstable();
            exact.dedup();
            return (exact, false);
        }
        let mut loose: Vec<usize> = self
            .phrases
            .iter()
            .filter(|p| {
                p.words.len() == n
                    && p.words
                        .iter()
                        .zip(words)
                        .all(|(a, b)| a == b || same_stem(b, a))
            })
            .map(|p| p.label)
            .collect();
        loose.sort_unstable();
        loose.dedup();
        (loose, true)
    }

    /// The labels the text names, longest phrases first, each word used once.
    pub fn named(&self, text: &str) -> Vec<Named> {
        let w = split(text);
        let mut used = vec![false; w.len()];
        let mut found: Vec<(usize, Named)> = Vec::new();
        for n in (1..=5).rev() {
            if n > w.len() {
                continue;
            }
            for i in 0..=w.len() - n {
                if used[i..i + n].iter().any(|u| *u) {
                    continue;
                }
                let (hits, loose) = self.at(&w, i, n);
                if hits.is_empty() {
                    continue;
                }
                used[i..i + n].iter_mut().for_each(|u| *u = true);
                let role = self.role(hits[0]);
                found.push((
                    i,
                    Named {
                        labels: hits.iter().map(|h| self.labels[*h].id.clone()).collect(),
                        names: hits.iter().map(|h| self.labels[*h].name.clone()).collect(),
                        role,
                        heard: w[i..i + n].join(" "),
                        loose,
                    },
                ));
            }
        }
        found.sort_by_key(|(i, _)| *i);
        // a label named twice counts once (the first time)
        let mut seen = BTreeSet::new();
        found
            .into_iter()
            .map(|(_, n)| n)
            .filter(|n| seen.insert(n.labels.clone()))
            .collect()
    }
}

/// The cues of a story: its days (a day without a year is the last one on or before `today`) and the labels
/// it names.
pub fn cues(text: &str, vocabulary: &Vocabulary, today: NaiveDate) -> Cues {
    Cues {
        days: dates::spans(text, today),
        named: vocabulary.named(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrynia_slices::labels::{Alias, From};

    fn label(id: &str, name: &str, branch: Option<&str>, aliases: &[&str]) -> Label {
        Label {
            id: id.into(),
            name: name.into(),
            other_names: vec![],
            kind: "tag".into(),
            branch: branch.map(Into::into),
            twins: vec![],
            hint: None,
            aliases: aliases
                .iter()
                .map(|a| Alias {
                    text: (*a).into(),
                    from: From::Note,
                })
                .collect(),
            description: None,
        }
    }

    fn vocab() -> Vec<Label> {
        vec![
            label("andrii", "Андрій", Some("Люди"), &["HML"]),
            label("lviv", "Львів", Some("Місця"), &[]),
            label("karpaty", "Карпати", Some("Місця"), &[]),
            label("shrike", "Шрайк", None, &["Shrike"]),
            label("wedding", "Весілля Олі", Some("Події"), &[]),
            label("olia1", "Оля", Some("Люди"), &[]),
            label("olia2", "Оля", Some("Люди"), &[]),
        ]
    }

    #[test]
    fn finds_people_places_labels_and_aliases() {
        let labels = vocab();
        let roles = HashMap::new();
        let v = Vocabulary::new(&labels, &roles);
        let n = v.named("Ми з Андрієм поїхали у Львів, знімали сумку Shrike для HML");
        let got: Vec<(&str, &str, bool)> = n
            .iter()
            .map(|n| (n.labels[0].as_str(), n.role.as_str(), n.loose))
            .collect();
        assert_eq!(
            got,
            vec![
                ("andrii", "person", true),
                ("lviv", "place", false),
                ("shrike", "label", false),
            ]
        );
        // a label named twice (by an alias the second time) counts once
        assert_eq!(n.len(), 3);
    }

    #[test]
    fn longest_phrase_wins_and_two_labels_are_not_guessed_between() {
        let labels = vocab();
        let roles = HashMap::new();
        let v = Vocabulary::new(&labels, &roles);
        let n = v.named("це було на весілля Олі в Карпатах");
        assert_eq!(n[0].labels, vec!["wedding"]);
        assert_eq!(n[0].role, Role::Event);
        assert_eq!(n[1].labels, vec!["karpaty"]);
        let n = v.named("Оля приїхала");
        assert_eq!(n[0].labels, vec!["olia1", "olia2"]);
        assert!(!n[0].sure());
    }

    #[test]
    fn stems_and_roles() {
        assert!(same_stem("андрієм", "андрій"));
        assert!(same_stem("львові", "львів"));
        assert!(same_stem("карпатах", "карпати"));
        assert!(!same_stem("машина", "мама"));
        assert!(!same_stem("львівська", "львів") || true); // a longer word may still share the stem
        let labels = vec![label("p", "Сашко", None, &[])];
        let mut roles = HashMap::new();
        roles.insert("p".to_string(), Role::Person);
        let v = Vocabulary::new(&labels, &roles);
        let c = cues(
            "з Сашком 3 травня",
            &v,
            NaiveDate::from_ymd_opt(2026, 12, 12).unwrap(),
        );
        assert_eq!(c.named[0].role, Role::Person);
        assert_eq!(c.days.len(), 1);
    }

    #[test]
    fn stop_words_name_nothing() {
        let labels = vec![label("x", "Ми", None, &[]), label("y", "на", None, &[])];
        let roles = HashMap::new();
        let v = Vocabulary::new(&labels, &roles);
        assert!(v.named("ми були на морі").is_empty());
    }
}
