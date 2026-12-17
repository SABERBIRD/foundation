//! How a typed text finds a name (a label, its alias, a folder) — the user, 2026-12-14: «мітки, коли
//! шукаєш мітки… нема фузі пошуку», a label must be found by any of its words and by a part or a slip.
//!
//! Done the way the common fuzzy finders do it (fzf, Sublime Text's «Goto Anything», VS Code's quick
//! open, Helix through the `nucleo` matcher), in tiers so the obvious hit always comes first:
//!
//! 1. the whole name (case, accents and Ukrainian/Latin spelling folded);
//! 2. the name starts with the text;
//! 3. every typed word starts a word of the name, in any order («plus» → «Crystal Plus Hester»,
//!    «hes crys» too);
//! 4. the text sits inside the name («lus»);
//! 5. fuzzy: the letters come in order with gaps («crstl», «cphes»), scored by `nucleo` (fzf's
//!    algorithm: bonuses at word starts and for runs of letters, a cost per gap);
//! 6. a slip: each typed word is one letter off a word of the name (two for long words), a swapped pair
//!    counting as one (Damerau), as spell checkers and search engines forgive it.
//!
//! Each tier is tried on the name as written and on its name key (the same word in the other alphabet:
//! «плюс» finds «Plus»). An alias is a step behind the name in the same tier.

use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use skrynia_labels::name_key;

use crate::fold;

/// [`fold`] with the accents taken off Latin letters (`Café` → `cafe`), as nucleo and fzf do; Cyrillic
/// letters keep theirs, since «й» and «ї» are letters of their own, not «и» and «і» with a mark.
fn plain(s: &str) -> String {
    use unicode_normalization::char::is_combining_mark;
    use unicode_normalization::UnicodeNormalization;
    let mut out = String::with_capacity(s.len());
    let mut last_latin = false;
    for c in fold(s).nfd() {
        if is_combining_mark(c) && last_latin {
            continue;
        }
        last_latin = c.is_ascii_alphabetic();
        out.push(c);
    }
    out.nfc().collect()
}

/// How well a name matched: a smaller tier is better; inside a tier the name as written comes before an
/// alias, and both before the same word in the other alphabet (`step`); `score` orders fuzzy hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub tier: u8,
    pub step: u8,
    pub score: u32,
}

impl Hit {
    /// Sort key: tier, step, then the better score.
    pub fn key(&self) -> (u8, u8, std::cmp::Reverse<u32>) {
        (self.tier, self.step, std::cmp::Reverse(self.score))
    }
    /// The name was typed whole or from its start: the kind of hit Enter may take at once.
    pub fn from_start(&self) -> bool {
        self.tier <= Tier::Start as u8
    }
}

/// The tiers, in order.
#[derive(Debug, Clone, Copy)]
#[repr(u8)]
pub enum Tier {
    Whole = 0,
    Start = 1,
    Words = 2,
    Inside = 3,
    Fuzzy = 4,
    Slip = 5,
}

/// One typed text, prepared once and matched against many names.
pub struct Query {
    folded: String,
    key: String,
    words: Vec<String>,
    key_words: Vec<String>,
    fuzzy: Pattern,
    fuzzy_key: Pattern,
    matcher: std::cell::RefCell<Matcher>,
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Letters only, so «Crystal+ Hester» and «crystal hester» meet.
fn letters(s: &str) -> String {
    words(s).join(" ")
}

impl Query {
    /// `None` when nothing was typed.
    pub fn new(text: &str) -> Option<Query> {
        let folded = plain(text);
        if folded.is_empty() {
            return None;
        }
        let key = name_key(text);
        let pattern = |s: &str| {
            Pattern::new(
                s,
                CaseMatching::Ignore,
                Normalization::Smart,
                AtomKind::Fuzzy,
            )
        };
        Some(Query {
            words: words(&folded),
            key_words: words(&key),
            fuzzy: pattern(&letters(&folded)),
            fuzzy_key: pattern(&key),
            folded,
            key,
            matcher: std::cell::RefCell::new(Matcher::new(Config::DEFAULT)),
        })
    }

    /// How `name` matches; `alias` puts it a step behind the label's own name.
    pub fn hit(&self, name: &str, alias: bool) -> Option<Hit> {
        let n = plain(name);
        let k = name_key(name);
        let a = u8::from(alias);
        // `by_key`: found only through the other alphabet
        let at = |tier: Tier, by_key: bool, score: u32| {
            Some(Hit {
                tier: tier as u8,
                step: a + 2 * u8::from(by_key),
                score,
            })
        };
        let kk = !self.key.is_empty();
        if n == self.folded {
            return at(Tier::Whole, false, 0);
        }
        if kk && k == self.key {
            return at(Tier::Whole, true, 0);
        }
        if n.starts_with(&self.folded) {
            return at(Tier::Start, false, 0);
        }
        if kk && k.starts_with(&self.key) {
            return at(Tier::Start, true, 0);
        }
        let nw = words(&n);
        let kw = words(&k);
        if starts_words(&self.words, &nw) {
            return at(Tier::Words, false, 0);
        }
        if starts_words(&self.key_words, &kw) {
            return at(Tier::Words, true, 0);
        }
        let short = self.folded.chars().filter(|c| c.is_alphanumeric()).count();
        if short >= 2 && n.contains(&self.folded) {
            return at(Tier::Inside, false, 0);
        }
        if short >= 2 && kk && k.contains(&self.key) {
            return at(Tier::Inside, true, 0);
        }
        // a letter or two in order matches nearly every name: fuzzy and slips start at three
        if short < 3 {
            return None;
        }
        let mut m = self.matcher.borrow_mut();
        let mut buf = Vec::new();
        let best = [(&self.fuzzy, letters(&n)), (&self.fuzzy_key, k.clone())]
            .into_iter()
            .filter(|(p, h)| !p.atoms.is_empty() && !h.is_empty())
            .filter_map(|(p, h)| p.score(Utf32Str::new(&h, &mut buf), &mut m).map(|s| (s, h)))
            .filter(|(s, h)| tight(*s, &self.folded, h))
            .map(|(s, _)| s)
            .max();
        if let Some(s) = best {
            return at(Tier::Fuzzy, false, s);
        }
        if slips(&self.words, &nw) {
            return at(Tier::Slip, false, 0);
        }
        if slips(&self.key_words, &kw) {
            return at(Tier::Slip, true, 0);
        }
        None
    }
}

/// Every typed word starts a different word of the name (in any order).
fn starts_words(typed: &[String], name: &[String]) -> bool {
    if typed.is_empty() || typed.len() > name.len() {
        return false;
    }
    let mut used = vec![false; name.len()];
    // longer typed words first, so «c» does not take the word «crystal» needs
    let mut order: Vec<&String> = typed.iter().collect();
    order.sort_by_key(|w| std::cmp::Reverse(w.chars().count()));
    order.iter().all(|t| {
        match name
            .iter()
            .enumerate()
            .find(|(i, w)| !used[*i] && w.starts_with(t.as_str()))
        {
            Some((i, _)) => {
                used[i] = true;
                true
            }
            None => false,
        }
    })
}

/// fzf scores 16 a letter, adds for runs and word starts and takes off for every gap: letters picked
/// one by one from the middle of far words («ytr» from «crYsTal … hesteR») come to about 10 a letter,
/// real hits («crstl», «hstr», «гмнц», the word starts «cph») to 18 and more. Keep 15 a letter and up.
fn tight(score: u32, typed: &str, _name: &str) -> bool {
    let n = typed.chars().filter(|c| c.is_alphanumeric()).count() as u32;
    score >= n * 15
}

/// Each typed word (three letters or more) is a slip away from some word of the name or from its start:
/// one letter for words up to seven letters, two for longer ones.
fn slips(typed: &[String], name: &[String]) -> bool {
    if typed.is_empty() || name.is_empty() {
        return false;
    }
    typed.iter().all(|t| {
        let tc: Vec<char> = t.chars().collect();
        if tc.len() < 3 {
            return name.iter().any(|w| w.starts_with(t.as_str()));
        }
        let allowed = if tc.len() >= 8 { 2 } else { 1 };
        name.iter().any(|w| {
            let wc: Vec<char> = w.chars().collect();
            // the whole word, or its start as long as what was typed (and one longer or shorter)
            let lens = [wc.len(), tc.len().saturating_sub(1), tc.len(), tc.len() + 1];
            lens.iter()
                .filter(|&&l| l > 0 && l <= wc.len())
                .any(|&l| distance(&tc, &wc[..l]) <= allowed)
        })
    })
}

/// Edit distance with an adjacent transposition counted as one mistyped pair.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut before: Vec<usize> = (0..=b.len()).collect();
    let mut prev = before.clone();
    for i in 1..=a.len() {
        let mut cur = vec![i];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (cur[j - 1] + 1).min(prev[j] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(before[j - 2] + 1);
            }
            cur.push(best);
        }
        before = std::mem::replace(&mut prev, cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tier(q: &str, name: &str) -> Option<u8> {
        Query::new(q).unwrap().hit(name, false).map(|h| h.tier)
    }

    #[test]
    fn tiers() {
        let n = "Crystal Plus Hester";
        assert_eq!(tier("crystal plus hester", n), Some(Tier::Whole as u8));
        assert_eq!(tier("Crys", n), Some(Tier::Start as u8));
        assert_eq!(tier("Plus", n), Some(Tier::Words as u8));
        assert_eq!(tier("hes crys", n), Some(Tier::Words as u8));
        assert_eq!(tier("lus", n), Some(Tier::Inside as u8));
        assert_eq!(tier("crstl", n), Some(Tier::Fuzzy as u8));
        assert_eq!(tier("Hetser", n), Some(Tier::Slip as u8));
        assert_eq!(tier("plsu", n), Some(Tier::Slip as u8));
        assert_eq!(tier("xyz", n), None);
        // two letters never go fuzzy
        assert_eq!(tier("cr", "Сумка"), None);
    }

    #[test]
    fn signs_and_joined_words() {
        assert_eq!(
            tier("crystal hester", "Crystal+ Hester"),
            Some(Tier::Whole as u8)
        );
        assert_eq!(
            tier("hester crys", "Crystal+ Hester"),
            Some(Tier::Words as u8)
        );
        assert!(tier("plus", "CrystalPlus").is_some());
    }

    #[test]
    fn other_alphabet_and_accents() {
        assert_eq!(tier("Shrike", "Шрайк"), Some(Tier::Whole as u8));
        assert_eq!(tier("плюс", "Crystal Plus"), Some(Tier::Slip as u8));
        assert_eq!(
            tier("черв шрайк", "Shrike червоний"),
            Some(Tier::Words as u8)
        );
        assert_eq!(tier("cafe", "Café Lviv"), Some(Tier::Start as u8));
        assert_eq!(tier("червон", "Шрайк червоний"), Some(Tier::Words as u8));
        assert_eq!(tier("ЧЕРВ", "Шрайк червоний"), Some(Tier::Words as u8));
        assert_eq!(tier("червний", "Шрайк червоний"), Some(Tier::Fuzzy as u8));
    }

    #[test]
    fn alias_is_a_step_behind() {
        let q = Query::new("plus").unwrap();
        let alias = q.hit("Crystal Plus", true).unwrap();
        assert!(
            alias.tier == Tier::Words as u8
                && alias.key() > q.hit("Crystal Plus", false).unwrap().key()
        );
    }

    #[test]
    fn spread_letters_are_not_a_hit() {
        assert_eq!(tier("ytr", "Crystal Plus Hester"), None);
        // the starts of words are a strong hit, as in fzf
        assert_eq!(tier("cph", "Crystal Plus Hester"), Some(Tier::Fuzzy as u8));
    }
}
