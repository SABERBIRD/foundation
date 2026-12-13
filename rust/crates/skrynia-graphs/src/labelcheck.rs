//! The four label checks (docs/decisions.md, «The archive's job with labels»): a file that lacks one of
//! the user's labels, a label that does not fit a file, two labels that are one, and a label that covers
//! two different things. Every check starts from his own labels and asks him; nothing is changed here.
//!
//! The method is the usual one for finding label mistakes:
//! * every file is read by its look (the picture vectors) and its nearest labelled neighbours vote for
//!   their labels (k nearest neighbours, Zhou et al. 2004 style label spreading in one step);
//! * a label's own files vote for it too, leaving each one out: the average of those votes is how well
//!   the look can tell that label at all (its self-confidence). A label the look cannot tell (a client,
//!   a month) gets no question from the look, only from what he said;
//! * a file is proposed for a label only when its vote reaches the label's own self-confidence, and a
//!   label is called extra only when its file votes clearly for another label instead (confident
//!   learning, Northcutt et al. 2021);
//! * a file is never proposed when its nearest file of the label is farther than the label's own files
//!   are from each other: being in the same place, or on the same background, alone is not enough.
//!
//! Place, folder and time are not read here at all.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::{json, Value};

/// Neighbours that vote.
pub const K: usize = 15;
/// The most labelled files read as neighbours (sampled evenly from every label) so a large archive
/// stays quick.
pub const MAX_REFERENCE: usize = 4000;

#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    /// The label is missing on these files.
    Missing,
    /// The label does not fit these files; `other` is the label they look like.
    Extra,
    /// `label` and `other` look like one label.
    Merge,
    /// `label` covers two things; `files` is the smaller one, to get a name of its own.
    Split,
}

impl Ask {
    pub fn as_str(&self) -> &'static str {
        match self {
            Ask::Missing => "missing",
            Ask::Extra => "extra",
            Ask::Merge => "merge",
            Ask::Split => "split",
        }
    }
    pub fn parse(s: &str) -> Option<Ask> {
        Some(match s {
            "missing" => Ask::Missing,
            "extra" => Ask::Extra,
            "merge" => Ask::Merge,
            "split" => Ask::Split,
            _ => return None,
        })
    }
    fn index(&self) -> usize {
        match self {
            Ask::Missing => 0,
            Ask::Extra => 1,
            Ask::Merge => 2,
            Ask::Split => 3,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Check {
    pub ask: Ask,
    pub label: String,
    pub other: Option<String>,
    /// File indices, most certain first: the files the question is about.
    pub files: Vec<usize>,
    /// The sets to show side by side: for a merge, each label's files; for a split, the part that
    /// stays and the part that would get its own name; for an extra label, the label's other files
    /// and the files it seems not to fit.
    pub sets: Vec<Vec<usize>>,
    /// 0..1, how sure the check is (for the order of the cards).
    pub score: f64,
}

/// What the checks read. Indices are into `looks`.
#[derive(Debug, Default, Clone)]
pub struct Input {
    pub looks: Vec<Option<Vec<f32>>>,
    /// The user's labels: label → files he put it on (or confirmed).
    pub yes: BTreeMap<String, BTreeSet<usize>>,
    /// Files he said do not carry the label.
    pub no: BTreeMap<String, BTreeSet<usize>>,
    /// Files he kept the label on when asked whether it was extra.
    pub kept: BTreeMap<String, BTreeSet<usize>>,
    /// Label names, for the merge check (two names of one thing) and the colour rule.
    pub names: BTreeMap<String, String>,
    /// Pairs he said are different labels.
    pub distinct: HashSet<BTreeSet<String>>,
    /// Labels he said not to split, with their size then: asked again only once they grew by a fifth.
    pub split_no: BTreeMap<String, usize>,
    /// His answers so far: [yes, no] for missing, extra, merge, split. Many «ні» make a check stricter.
    pub answers: [[u32; 2]; 4],
}

/// How much stricter a check gets from his «ні»: 0 with no answers, up to 0.5 when he says «ні» to
/// nearly everything (Beta(1,3) prior: the archive starts out assuming one in four is wrong).
pub fn strictness(answers: [u32; 2]) -> f64 {
    let (y, n) = (answers[0] as f64, answers[1] as f64);
    let no_rate = (n + 1.0) / (y + n + 4.0);
    ((no_rate - 0.25) / 0.75).clamp(0.0, 1.0) * 0.5
}

fn unit(v: &[f32]) -> Option<Vec<f32>> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    (n > 0.0 && n.is_finite()).then(|| v.iter().map(|x| x / n).collect())
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// One file's nearest labelled neighbours: (reference position, cosine), nearest first.
type Nearest = Vec<(usize, f32)>;

struct Space {
    /// Unit vectors (None: no look).
    v: Vec<Option<Vec<f32>>>,
    /// The labelled files read as neighbours.
    reference: Vec<usize>,
    /// For each file with a look: its nearest references (never itself).
    near: Vec<Nearest>,
    /// Labels of every file.
    labels_of: Vec<BTreeSet<String>>,
}

fn sample_reference(input: &Input, has_look: &[bool]) -> Vec<usize> {
    let labelled: BTreeSet<usize> = input
        .yes
        .values()
        .flatten()
        .copied()
        .filter(|&i| has_look[i])
        .collect();
    if labelled.len() <= MAX_REFERENCE {
        return labelled.into_iter().collect();
    }
    // evenly from every label, so a small label is never crowded out by a large one
    let per = (MAX_REFERENCE / input.yes.len().max(1)).max(20);
    let mut out: BTreeSet<usize> = BTreeSet::new();
    for files in input.yes.values() {
        let have: Vec<usize> = files.iter().copied().filter(|&i| has_look[i]).collect();
        let step = (have.len() as f64 / per as f64).max(1.0);
        let mut x = 0.0;
        while (x as usize) < have.len() {
            out.insert(have[x as usize]);
            x += step;
        }
    }
    out.into_iter().collect()
}

fn build(input: &Input, k: usize) -> Space {
    let n = input.looks.len();
    let v: Vec<Option<Vec<f32>>> = input
        .looks
        .iter()
        .map(|l| l.as_deref().and_then(unit))
        .collect();
    let has: Vec<bool> = v.iter().map(Option::is_some).collect();
    let reference = sample_reference(input, &has);
    let mut labels_of: Vec<BTreeSet<String>> = vec![BTreeSet::new(); n];
    for (l, files) in &input.yes {
        for &f in files {
            if f < n {
                labels_of[f].insert(l.clone());
            }
        }
    }
    let threads = std::thread::available_parallelism()
        .map_or(1, |p| p.get())
        .clamp(1, 8);
    let chunk = n.div_ceil(threads).max(1);
    let mut near: Vec<Nearest> = vec![Vec::new(); n];
    std::thread::scope(|s| {
        for (c, out) in near.chunks_mut(chunk).enumerate() {
            let v = &v;
            let reference = &reference;
            s.spawn(move || {
                for (j, slot) in out.iter_mut().enumerate() {
                    let i = c * chunk + j;
                    let Some(a) = &v[i] else { continue };
                    let mut best: Vec<(usize, f32)> = Vec::with_capacity(k + 1);
                    for (r, &f) in reference.iter().enumerate() {
                        if f == i {
                            continue;
                        }
                        let Some(b) = &v[f] else { continue };
                        let c = dot(a, b);
                        if best.len() < k || c > best[best.len() - 1].1 {
                            let at = best.partition_point(|x| x.1 >= c);
                            best.insert(at, (r, c));
                            best.truncate(k);
                        }
                    }
                    *slot = best;
                }
            });
        }
    });
    Space {
        v,
        reference,
        near,
        labels_of,
    }
}

impl Space {
    /// The vote of a file's neighbours for every label: weights fall off fast with distance, so the
    /// nearest pictures say most.
    fn votes(&self, i: usize) -> HashMap<&str, f64> {
        let near = &self.near[i];
        let mut out: HashMap<&str, f64> = HashMap::new();
        let Some(top) = near.first().map(|x| x.1) else {
            return out;
        };
        let mut total = 0.0;
        for &(r, c) in near {
            let w = (((c - top) / 0.05) as f64).exp();
            total += w;
            for l in &self.labels_of[self.reference[r]] {
                *out.entry(l.as_str()).or_default() += w;
            }
        }
        if total > 0.0 {
            for x in out.values_mut() {
                *x /= total;
            }
        }
        out
    }

    /// How many of the file's neighbours carry the label.
    fn carriers(&self, i: usize, label: &str) -> usize {
        self.near[i]
            .iter()
            .filter(|(r, _)| self.labels_of[self.reference[*r]].contains(label))
            .count()
    }

    fn cos(&self, a: usize, b: usize) -> Option<f32> {
        Some(dot(self.v[a].as_ref()?, self.v[b].as_ref()?))
    }

    /// The nearest file of `among` to `i` (not `i` itself), by look.
    fn nearest_in(&self, i: usize, among: &BTreeSet<usize>) -> Option<f32> {
        let a = self.v[i].as_ref()?;
        among
            .iter()
            .filter(|&&j| j != i)
            .filter_map(|&j| Some(dot(a, self.v[j].as_ref()?)))
            .fold(None, |m: Option<f32>, c| Some(m.map_or(c, |m| m.max(c))))
    }
}

/// What the look knows about one label.
struct LabelStats {
    /// Files of the label that have a look.
    files: BTreeSet<usize>,
    /// The average vote of its own files for it, each left out: how well the look tells it.
    self_conf: f64,
    /// How far apart its files are: the 10th percentile of each file's nearest other file of the label.
    spread: f32,
}

fn stats(space: &Space, input: &Input) -> BTreeMap<String, LabelStats> {
    let mut out = BTreeMap::new();
    for (l, files) in &input.yes {
        let files: BTreeSet<usize> = files
            .iter()
            .copied()
            .filter(|&f| space.v.get(f).is_some_and(Option::is_some))
            .collect();
        if files.len() < 3 {
            continue;
        }
        let votes: Vec<f64> = files
            .iter()
            .map(|&f| space.votes(f).get(l.as_str()).copied().unwrap_or(0.0))
            .collect();
        let self_conf = votes.iter().sum::<f64>() / votes.len() as f64;
        let mut nn: Vec<f32> = files
            .iter()
            .filter_map(|&f| space.nearest_in(f, &files))
            .collect();
        nn.sort_by(|a, b| a.total_cmp(b));
        let spread = nn.get(nn.len() / 10).copied().unwrap_or(1.0);
        out.insert(
            l.clone(),
            LabelStats {
                files,
                self_conf,
                spread,
            },
        );
    }
    out
}

/// The look can tell this label: its own files mostly vote for it.
const VISUAL: f64 = 0.5;

/// Colour and variant words: two labels that differ by one of these are a colour variant of one model,
/// a different classification that is never merged (his rule, 2026-12-12).
const VARIANT_WORDS: &[&str] = &[
    "чорний",
    "чорна",
    "чорне",
    "білий",
    "біла",
    "біле",
    "червоний",
    "червона",
    "червоне",
    "синій",
    "синя",
    "синє",
    "зелений",
    "зелена",
    "зелене",
    "жовтий",
    "жовта",
    "жовте",
    "коричневий",
    "коричнева",
    "коричневе",
    "сірий",
    "сіра",
    "сіре",
    "рудий",
    "руда",
    "руде",
    "бежевий",
    "бежева",
    "помаранчевий",
    "помаранчева",
    "рожевий",
    "рожева",
    "фіолетовий",
    "фіолетова",
    "блакитний",
    "блакитна",
    "black",
    "white",
    "red",
    "blue",
    "green",
    "yellow",
    "brown",
    "grey",
    "gray",
    "tan",
    "beige",
    "orange",
    "pink",
    "purple",
    "вишивка",
    "мінімал",
    "шовкодрук",
    "embroidery",
];

fn words(name: &str) -> Vec<String> {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Ukrainian letters in Latin, so «Грем» and «Graham» can be compared.
fn latin(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        let t = match c {
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "h",
            'ґ' => "g",
            'д' => "d",
            'е' => "e",
            'є' => "ye",
            'ж' => "zh",
            'з' => "z",
            'и' => "y",
            'і' => "i",
            'ї' => "yi",
            'й' => "y",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' => "u",
            'ф' => "f",
            'х' => "kh",
            'ц' => "ts",
            'ч' => "ch",
            'ш' => "sh",
            'щ' => "shch",
            'ь' | '\'' | '’' => "",
            'ю' => "yu",
            'я' => "ya",
            c if c.is_alphanumeric() => {
                out.push(c);
                continue;
            }
            _ => " ",
        };
        out.push_str(t);
    }
    out
}

fn jaro(a: &[char], b: &[char]) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let window = (a.len().max(b.len()) / 2).saturating_sub(1);
    let mut am = vec![false; a.len()];
    let mut bm = vec![false; b.len()];
    let mut m = 0usize;
    for i in 0..a.len() {
        let lo = i.saturating_sub(window);
        let hi = (i + window + 1).min(b.len());
        for j in lo..hi {
            if !bm[j] && a[i] == b[j] {
                am[i] = true;
                bm[j] = true;
                m += 1;
                break;
            }
        }
    }
    if m == 0 {
        return 0.0;
    }
    let (mut t, mut j) = (0usize, 0usize);
    for i in 0..a.len() {
        if am[i] {
            while !bm[j] {
                j += 1;
            }
            if a[i] != b[j] {
                t += 1;
            }
            j += 1;
        }
    }
    let m = m as f64;
    (m / a.len() as f64 + m / b.len() as f64 + (m - t as f64 / 2.0) / m) / 3.0
}

/// Jaro–Winkler similarity of two words.
pub fn jaro_winkler(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let j = jaro(&a, &b);
    let prefix = a.iter().zip(&b).take(4).take_while(|(x, y)| x == y).count() as f64;
    j + prefix * 0.1 * (1.0 - j)
}

/// How alike two label names are (0..1), word by word, in Latin letters.
pub fn name_likeness(a: &str, b: &str) -> f64 {
    let wa: Vec<String> = words(&latin(a));
    let wb: Vec<String> = words(&latin(b));
    if wa.is_empty() || wb.is_empty() {
        return 0.0;
    }
    let best = |x: &str, ys: &[String]| ys.iter().map(|y| jaro_winkler(x, y)).fold(0.0, f64::max);
    let ab = wa.iter().map(|x| best(x, &wb)).sum::<f64>() / wa.len() as f64;
    let ba = wb.iter().map(|y| best(y, &wa)).sum::<f64>() / wb.len() as f64;
    ab.min(ba)
}

/// Two names that differ by a colour or variant word: a variant, never merged.
pub fn variant_apart(a: &str, b: &str) -> bool {
    let (wa, wb): (BTreeSet<String>, BTreeSet<String>) = (
        words(a).into_iter().collect(),
        words(b).into_iter().collect(),
    );
    let only_a = wa
        .difference(&wb)
        .any(|w| VARIANT_WORDS.contains(&w.as_str()));
    let only_b = wb
        .difference(&wa)
        .any(|w| VARIANT_WORDS.contains(&w.as_str()));
    only_a || only_b
}

fn missing(
    space: &Space,
    input: &Input,
    st: &BTreeMap<String, LabelStats>,
    strict: f64,
) -> Vec<Check> {
    let n = input.looks.len();
    let mut out = Vec::new();
    // votes once per file
    let votes: Vec<HashMap<&str, f64>> = (0..n).map(|i| space.votes(i)).collect();
    for (l, s) in st {
        if s.self_conf < VISUAL {
            continue;
        }
        let has = &input.yes[l];
        let no = input.no.get(l);
        let bar = (s.self_conf * (0.8 + strict)).max(0.5);
        let mut found: Vec<(usize, f64)> = Vec::new();
        for (i, v) in votes.iter().enumerate() {
            if has.contains(&i) || no.is_some_and(|x| x.contains(&i)) {
                continue;
            }
            let p = v.get(l.as_str()).copied().unwrap_or(0.0);
            if p < bar || space.carriers(i, l) < 3 {
                continue;
            }
            // as close to the label's files as they are to each other: a shared background or place
            // alone keeps a file farther than that
            let Some(c) = space.nearest_in(i, &s.files) else {
                continue;
            };
            if c < s.spread {
                continue;
            }
            found.push((i, p));
        }
        if found.is_empty() {
            continue;
        }
        found.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let score = found.iter().map(|x| x.1).sum::<f64>() / found.len() as f64;
        out.push(Check {
            ask: Ask::Missing,
            label: l.clone(),
            other: None,
            files: found.into_iter().map(|x| x.0).collect(),
            sets: Vec::new(),
            score,
        });
    }
    out
}

/// Share of the smaller label's files the two share.
fn overlap(a: &BTreeSet<usize>, b: &BTreeSet<usize>) -> f64 {
    let small = a.len().min(b.len()).max(1);
    a.intersection(b).count() as f64 / small as f64
}

/// Groups of a label's files that hang together by look: two files join when they are about as close
/// as the label's files usually are to their nearest one. Largest first.
fn clumps(space: &Space, files: &BTreeSet<usize>) -> Vec<Vec<usize>> {
    let list: Vec<usize> = files
        .iter()
        .copied()
        .filter(|&f| space.v[f].is_some())
        .collect();
    let n = list.len();
    if n < 2 {
        return vec![list];
    }
    let mut cos = vec![vec![0.0f32; n]; n];
    for i in 0..n {
        for j in i + 1..n {
            let c = space.cos(list[i], list[j]).unwrap_or(-1.0);
            cos[i][j] = c;
            cos[j][i] = c;
        }
    }
    // each file's nearest other file of the label; the label's usual closeness is their median
    let mut nn: Vec<f32> = (0..n)
        .map(|i| {
            (0..n)
                .filter(|&j| j != i)
                .map(|j| cos[i][j])
                .fold(f32::MIN, f32::max)
        })
        .collect();
    nn.sort_by(|a, b| a.total_cmp(b));
    let bar = nn[n / 2] - 0.1;
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for i in 0..n {
        for j in i + 1..n {
            if cos[i][j] >= bar {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                parent[a] = b;
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        let r = root(&mut parent, i);
        groups.entry(r).or_default().push(list[i]);
    }
    let mut out: Vec<Vec<usize>> = groups.into_values().collect();
    out.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    out
}

/// The vote for every label of the files around `part`, leaving `part` itself out (files mislabelled
/// together vote for each other, so they are not asked about themselves).
fn outside_votes(space: &Space, part: &[usize]) -> HashMap<String, f64> {
    let inside: HashSet<usize> = part.iter().copied().collect();
    let mut total: HashMap<String, f64> = HashMap::new();
    for &i in part {
        let Some(a) = &space.v[i] else { continue };
        let mut best: Vec<(usize, f32)> = Vec::with_capacity(K + 1);
        for &f in &space.reference {
            if inside.contains(&f) {
                continue;
            }
            let Some(b) = &space.v[f] else { continue };
            let c = dot(a, b);
            if best.len() < K || c > best[best.len() - 1].1 {
                let at = best.partition_point(|x| x.1 >= c);
                best.insert(at, (f, c));
                best.truncate(K);
            }
        }
        let Some(top) = best.first().map(|x| x.1) else {
            continue;
        };
        let mut sum = 0.0;
        let mut v: HashMap<&str, f64> = HashMap::new();
        for &(f, c) in &best {
            let w = (((c - top) / 0.05) as f64).exp();
            sum += w;
            for l in &space.labels_of[f] {
                *v.entry(l.as_str()).or_default() += w;
            }
        }
        for (l, w) in v {
            *total.entry(l.to_owned()).or_default() += w / sum / part.len() as f64;
        }
    }
    total
}

/// The label's sub-labels: his labels that sit (almost) entirely inside it, like a colour inside a
/// model.
fn sub_labels<'a>(input: &'a Input, label: &str) -> Vec<(&'a String, &'a BTreeSet<usize>)> {
    let own = &input.yes[label];
    input
        .yes
        .iter()
        .filter(|(m, f)| {
            m.as_str() != label && !f.is_empty() && f.intersection(own).count() * 10 >= f.len() * 8
        })
        .collect()
}

/// He already tells the two parts apart: each has a sub-label of its own (on most of it, on little of
/// the other).
fn named_apart(input: &Input, label: &str, a: &[usize], b: &[usize]) -> bool {
    let share = |files: &BTreeSet<usize>, part: &[usize]| {
        part.iter().filter(|f| files.contains(f)).count() as f64 / part.len().max(1) as f64
    };
    let subs = sub_labels(input, label);
    let own = |p: &[usize], q: &[usize]| {
        subs.iter()
            .any(|(_, f)| share(f, p) >= 0.6 && share(f, q) <= 0.1)
    };
    own(a, b) && own(b, a)
}

/// Extra and split come from one picture of a label: its files fall into clumps by look. A small
/// clump that the pictures around it call another label is an extra label on it; two large clumps
/// that he has not told apart are a label to split.
fn extra_and_split(
    space: &Space,
    input: &Input,
    st: &BTreeMap<String, LabelStats>,
    strict: [f64; 2],
) -> Vec<Check> {
    let mut out = Vec::new();
    for (l, s) in st {
        if s.files.len() < 5 {
            continue;
        }
        let parts = clumps(space, &s.files);
        let main = &parts[0];
        let kept = input.kept.get(l);
        let subs = sub_labels(input, l);
        // extra: a clump of under a third of the label that looks like another label (only for a
        // label the look can tell; a clump one of its own sub-labels names, a colour of a model, is
        // where it belongs)
        for part in parts[1..].iter().filter(|_| s.self_conf >= VISUAL) {
            let named = subs
                .iter()
                .any(|(_, f)| part.iter().filter(|x| f.contains(x)).count() * 10 >= part.len() * 6);
            if named {
                continue;
            }
            let part: Vec<usize> = part
                .iter()
                .copied()
                .filter(|f| !kept.is_some_and(|k| k.contains(f)))
                .collect();
            if part.is_empty() || part.len() * 3 > s.files.len() {
                continue;
            }
            let v = outside_votes(space, &part);
            let own = v.get(l).copied().unwrap_or(0.0);
            let inside: BTreeSet<usize> = part.iter().copied().collect();
            let rest: BTreeSet<usize> = s.files.difference(&inside).copied().collect();
            let instead = v
                .iter()
                .filter(|(m, _)| m.as_str() != l)
                .filter(|(m, p)| {
                    // a label that rarely shares files with the rest of this one (a model and its
                    // colour are on the same files and never stand in for each other)
                    **p >= 0.5 + strict[0] * 0.4
                        && input
                            .yes
                            .get(m.as_str())
                            .is_some_and(|f| overlap(&rest, f) < 0.1)
                })
                .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0)));
            if let Some((m, p)) = instead {
                if own <= 0.2 {
                    out.push(Check {
                        ask: Ask::Extra,
                        label: l.clone(),
                        other: Some(m.clone()),
                        files: part.clone(),
                        sets: vec![main.clone(), part.clone()],
                        score: *p,
                    });
                }
            }
        }
        // split: two clumps of three in ten or more each, far apart, that he has not told apart
        let files: Vec<usize> = s.files.iter().copied().collect();
        let Some((a, b, sil)) = two_means(space, &files) else {
            continue;
        };
        let (main, second) = if a.len() >= b.len() {
            (&a, &b)
        } else {
            (&b, &a)
        };
        if sil < 0.25 + strict[1] * 0.3 {
            continue;
        }
        if second.len() * 10 < s.files.len() * 3 || second.len() < 3 {
            continue;
        }
        if input
            .split_no
            .get(l)
            .is_some_and(|&n| (s.files.len() as f64) < n as f64 * 1.2)
        {
            continue;
        }
        if named_apart(input, l, main, second) {
            continue;
        }
        let mean_cos = |p: &[usize], q: &[usize]| {
            let (mut t, mut n) = (0.0, 0usize);
            for &x in p {
                for &y in q {
                    if x != y {
                        if let Some(c) = space.cos(x, y) {
                            t += c as f64;
                            n += 1;
                        }
                    }
                }
            }
            if n == 0 {
                0.0
            } else {
                t / n as f64
            }
        };
        let within = mean_cos(main, main).min(mean_cos(second, second));
        let across = mean_cos(main, second);
        if within - across < 0.2 + strict[1] * 0.2 {
            continue;
        }
        out.push(Check {
            ask: Ask::Split,
            label: l.clone(),
            other: None,
            files: second.clone(),
            sets: vec![main.clone(), second.clone()],
            score: sil.clamp(0.0, 1.0),
        });
    }
    out
}

/// Two clumps by look: k-means with two centres, started from the two files farthest apart, and the
/// silhouette of the result (how much nearer each file is to its own clump than to the other).
fn two_means(space: &Space, files: &[usize]) -> Option<(Vec<usize>, Vec<usize>, f64)> {
    let ids: Vec<usize> = files
        .iter()
        .copied()
        .filter(|&f| space.v[f].is_some())
        .collect();
    let v: Vec<&Vec<f32>> = ids.iter().filter_map(|&f| space.v[f].as_ref()).collect();
    if v.len() < 6 {
        return None;
    }
    let mean = |side: &[bool], want: bool| -> Vec<f32> {
        let mut m = vec![0.0f32; v[0].len()];
        for (x, _) in v.iter().zip(side).filter(|(_, s)| **s == want) {
            for (a, b) in m.iter_mut().zip(x.iter()) {
                *a += b;
            }
        }
        unit(&m).unwrap_or(m)
    };
    let far = |from: &[f32]| -> usize {
        (0..v.len())
            .min_by(|&a, &b| dot(from, v[a]).total_cmp(&dot(from, v[b])).then(a.cmp(&b)))
            .unwrap_or(0)
    };
    let a0 = far(v[0]);
    let b0 = far(v[a0]);
    let (mut ca, mut cb) = (v[a0].clone(), v[b0].clone());
    let mut side = vec![false; v.len()];
    for _ in 0..20 {
        let next: Vec<bool> = v.iter().map(|x| dot(x, &cb) > dot(x, &ca)).collect();
        if next == side {
            break;
        }
        side = next;
        if side.iter().all(|x| *x) || side.iter().all(|x| !*x) {
            return None;
        }
        ca = mean(&side, false);
        cb = mean(&side, true);
    }
    let d = |x: usize, y: usize| 1.0 - dot(v[x], v[y]) as f64;
    let mut sil = 0.0;
    for i in 0..v.len() {
        let mean_to = |want: bool| {
            let o: Vec<f64> = (0..v.len())
                .filter(|&j| j != i && side[j] == want)
                .map(|j| d(i, j))
                .collect();
            if o.is_empty() {
                0.0
            } else {
                o.iter().sum::<f64>() / o.len() as f64
            }
        };
        let (a, b) = (mean_to(side[i]), mean_to(!side[i]));
        sil += if a.max(b) > 0.0 {
            (b - a) / a.max(b)
        } else {
            0.0
        };
    }
    sil /= v.len() as f64;
    let pick = |want: bool| -> Vec<usize> {
        (0..v.len())
            .filter(|&i| side[i] == want)
            .map(|i| ids[i])
            .collect()
    };
    Some((pick(false), pick(true), sil))
}

/// Two labels on nearly the same files (nine in ten of the larger one's files are shared): one label
/// under two names. Labels that are only related are never offered (his words, 2026-12-13).
fn merge(input: &Input, strict: f64) -> Vec<Check> {
    let name = |l: &String| input.names.get(l).cloned().unwrap_or_default();
    let labels: Vec<(&String, &BTreeSet<usize>)> =
        input.yes.iter().filter(|(_, f)| f.len() >= 2).collect();
    let bar = (0.9 + strict * 0.1).min(0.99);
    let mut out = Vec::new();
    for (x, (a, fa)) in labels.iter().enumerate() {
        for (b, fb) in labels.iter().skip(x + 1) {
            let common = fa.intersection(fb).count();
            if (common as f64) < bar * fa.len().max(fb.len()) as f64 {
                continue;
            }
            let pair: BTreeSet<String> = [(*a).clone(), (*b).clone()].into_iter().collect();
            if input.distinct.contains(&pair) || variant_apart(&name(a), &name(b)) {
                continue;
            }
            let mut files: Vec<usize> = fa.union(fb).copied().collect();
            files.sort();
            out.push(Check {
                ask: Ask::Merge,
                label: (*a).clone(),
                other: Some((*b).clone()),
                files,
                sets: vec![fa.iter().copied().collect(), fb.iter().copied().collect()],
                score: common as f64 / fa.len().max(fb.len()) as f64,
            });
        }
    }
    out
}

/// All four checks. Files without a look take part only through what he said.
pub fn find(input: &Input) -> Vec<Check> {
    let space = build(input, K);
    let st = stats(&space, input);
    let s = |a: Ask| strictness(input.answers[a.index()]);
    let mut out = Vec::new();
    out.extend(missing(&space, input, &st, s(Ask::Missing)));
    out.extend(extra_and_split(
        &space,
        input,
        &st,
        [s(Ask::Extra), s(Ask::Split)],
    ));
    out.extend(merge(input, s(Ask::Merge)));
    // one card per label and the label its files look like
    let mut joined: Vec<Check> = Vec::new();
    for c in out {
        match joined.iter_mut().find(|j| {
            j.ask == Ask::Extra && c.ask == Ask::Extra && j.label == c.label && j.other == c.other
        }) {
            Some(j) => {
                j.files.extend(c.files.iter().copied());
                if let Some(last) = j.sets.last_mut() {
                    last.extend(c.files.iter().copied());
                }
                j.score = j.score.max(c.score);
            }
            None => joined.push(c),
        }
    }
    let mut out = joined;
    // a file asked to lose a label is not asked to get it at the same time
    let extra_pairs: HashSet<(String, usize)> = out
        .iter()
        .filter(|c| c.ask == Ask::Extra)
        .flat_map(|c| c.files.iter().map(|&f| (c.label.clone(), f)))
        .collect();
    for c in out.iter_mut().filter(|c| c.ask == Ask::Missing) {
        c.files
            .retain(|f| !extra_pairs.contains(&(c.label.clone(), *f)));
    }
    out.retain(|c| !c.files.is_empty());
    out
}

/// The checks as stored in meta `label_checks`: file ids in place of indices.
pub fn to_json(checks: &[Check], ids: &[String]) -> Value {
    Value::Array(
        checks
            .iter()
            .map(|c| {
                let names = |v: &[usize]| v.iter().map(|&i| ids[i].clone()).collect::<Vec<_>>();
                json!({"ask": c.ask.as_str(), "label": c.label, "other": c.other,
                       "files": names(&c.files),
                       "sets": c.sets.iter().map(|s| names(s)).collect::<Vec<_>>(),
                       "score": (c.score * 1000.0).round() / 1000.0})
            })
            .collect(),
    )
}

fn meta_json(con: &rusqlite::Connection, key: &str) -> rusqlite::Result<Value> {
    use rusqlite::OptionalExtension;
    Ok(con
        .query_row("SELECT value FROM meta WHERE key=?", [key], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or(Value::Null))
}

/// Files by label from a meta map {label: [file ids]}.
fn by_label(v: &Value, index: &HashMap<String, usize>) -> BTreeMap<String, BTreeSet<usize>> {
    let mut out: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for (l, files) in v.as_object().into_iter().flatten() {
        for f in files
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if let Some(&i) = index.get(f) {
                out.entry(l.clone()).or_default().insert(i);
            }
        }
    }
    out
}

/// Read what the checks need from the archive: every file he may see with its look, his labels and
/// his answers. Returns the input and the file ids in its order.
pub fn load(con: &rusqlite::Connection) -> skrynia_store::Result<(Input, Vec<String>)> {
    let ids: Vec<String> = con
        .prepare("SELECT id FROM files WHERE trashed_at IS NULL AND sensitive=0 ORDER BY id")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let index: HashMap<String, usize> = ids
        .iter()
        .enumerate()
        .map(|(i, f)| (f.clone(), i))
        .collect();
    let mut input = Input {
        looks: vec![None; ids.len()],
        ..Input::default()
    };
    {
        let mut st = con.prepare("SELECT file_id, vec FROM embeddings WHERE model=?")?;
        let mut rows = st.query([crate::facts::clip_model_name()])?;
        while let Some(r) = rows.next()? {
            let fid: String = r.get(0)?;
            let Some(&i) = index.get(&fid) else { continue };
            let blob: Vec<u8> = r.get(1)?;
            let v: Vec<f32> = blob
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            if !v.is_empty() {
                input.looks[i] = Some(v);
            }
        }
    }
    {
        let mut st = con.prepare(
            "SELECT s.file_id, s.label_id, s.value, coalesce(pn.name, l.name, '')
             FROM trusted_label_statements s JOIN labels l ON l.id = s.label_id
             LEFT JOIN personal_label_names pn ON pn.label_id = l.id AND pn.user_id = 1
             WHERE s.user_id = 1 AND l.service = 0
               AND (l.level = 'shared' OR l.author IS NULL OR l.author = 1)",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let fid: String = r.get(0)?;
            let Some(&i) = index.get(&fid) else { continue };
            let lid: String = r.get(1)?;
            let value: f64 = r.get(2)?;
            input.names.insert(lid.clone(), r.get(3)?);
            if value > 0.0 {
                input.yes.entry(lid).or_default().insert(i);
            } else if value < 0.0 {
                input.no.entry(lid).or_default().insert(i);
            }
        }
    }
    input.kept = by_label(&meta_json(con, "label_checks_kept")?, &index);
    for pair in meta_json(con, "labels_distinct")?
        .as_array()
        .into_iter()
        .flatten()
    {
        let p: BTreeSet<String> = pair
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect();
        if p.len() == 2 {
            input.distinct.insert(p);
        }
    }
    for (l, n) in meta_json(con, "label_checks_split_no")?
        .as_object()
        .into_iter()
        .flatten()
    {
        input
            .split_no
            .insert(l.clone(), n.as_u64().unwrap_or(0) as usize);
    }
    let answers = meta_json(con, "label_checks_answers")?;
    for a in [Ask::Missing, Ask::Extra, Ask::Merge, Ask::Split] {
        let v = &answers[a.as_str()];
        input.answers[a.index()] = [
            v[0].as_u64().unwrap_or(0) as u32,
            v[1].as_u64().unwrap_or(0) as u32,
        ];
    }
    Ok((input, ids))
}

/// The checks of the archive as it is now, ready for meta `label_checks`.
pub fn review(con: &rusqlite::Connection) -> skrynia_store::Result<Value> {
    let (input, ids) = load(con)?;
    let checks = find(&input);
    Ok(json!({"computed": skrynia_store::now(), "checks": to_json(&checks, &ids)}))
}

/// Keep the checks; a card that was already there keeps the day it was first found.
pub fn store(con: &rusqlite::Connection, result: &Value) -> skrynia_store::Result<usize> {
    let old = meta_json(con, "label_checks")?;
    let key = |c: &Value| format!("{}|{}|{}", c["ask"], c["label"], c["other"]);
    let mut first: HashMap<String, Value> = HashMap::new();
    for c in old["checks"].as_array().into_iter().flatten() {
        if let Some(f) = c.get("found") {
            first.insert(key(c), f.clone());
        }
    }
    let mut result = result.clone();
    let now = result["computed"].clone();
    let mut n = 0;
    if let Some(list) = result["checks"].as_array_mut() {
        n = list.len();
        for c in list.iter_mut() {
            let f = first.get(&key(c)).cloned().unwrap_or_else(|| now.clone());
            c["found"] = f;
        }
    }
    con.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES('label_checks',?)",
        [skrynia_store::dumps(&result)],
    )?;
    Ok(n)
}

/// Count one answer of his (it makes the check stricter or looser for the next run).
pub fn count_answer(con: &rusqlite::Connection, ask: &str, yes: bool) -> skrynia_store::Result<()> {
    let mut v = meta_json(con, "label_checks_answers")?;
    if !v.is_object() {
        v = json!({});
    }
    let cur = &v[ask];
    let mut pair = [cur[0].as_u64().unwrap_or(0), cur[1].as_u64().unwrap_or(0)];
    pair[if yes { 0 } else { 1 }] += 1;
    v[ask] = json!(pair);
    con.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES('label_checks_answers',?)",
        [skrynia_store::dumps(&v)],
    )?;
    Ok(())
}

/// Add files to a meta map {label: [file ids]} (kept labels).
pub fn remember(
    con: &rusqlite::Connection,
    key: &str,
    label: &str,
    files: &[String],
) -> skrynia_store::Result<()> {
    let mut v = meta_json(con, key)?;
    if !v.is_object() {
        v = json!({});
    }
    let mut list: BTreeSet<String> = v[label]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_owned))
        .collect();
    list.extend(files.iter().cloned());
    v[label] = json!(list);
    con.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES(?,?)",
        rusqlite::params![key, skrynia_store::dumps(&v)],
    )?;
    Ok(())
}

/// «Не розділяти»: the label is not offered for a split again until it grows by a fifth.
pub fn keep_whole(
    con: &rusqlite::Connection,
    label: &str,
    size: usize,
) -> skrynia_store::Result<()> {
    let mut v = meta_json(con, "label_checks_split_no")?;
    if !v.is_object() {
        v = json!({});
    }
    v[label] = json!(size);
    con.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES('label_checks_split_no',?)",
        [skrynia_store::dumps(&v)],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn new(seed: u64) -> Rng {
            Rng(seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407))
        }
        fn unit(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        }
        fn normal(&mut self) -> f64 {
            (-2.0 * self.unit().ln()).sqrt() * (std::f64::consts::TAU * self.unit()).cos()
        }
    }

    fn dir(r: &mut Rng, dim: usize) -> Vec<f64> {
        let v: Vec<f64> = (0..dim).map(|_| r.normal()).collect();
        let n = v.iter().map(|x| x * x).sum::<f64>().sqrt();
        v.into_iter().map(|x| x / n).collect()
    }

    /// Pictures made of a shared part, a background, a thing and noise.
    fn pic(r: &mut Rng, parts: &[(&Vec<f64>, f64)]) -> Vec<f32> {
        let dim = parts[0].0.len();
        let noise = dir(r, dim);
        let mut v = vec![0.0; dim];
        for (p, w) in parts.iter().chain([(&noise, 0.25)].iter()) {
            for (a, b) in v.iter_mut().zip(p.iter()) {
                *a += w.sqrt() * b;
            }
        }
        v.into_iter().map(|x| x as f32).collect()
    }

    fn set(r: std::ops::Range<usize>) -> BTreeSet<usize> {
        r.collect()
    }

    #[test]
    fn finds_a_missing_label_and_not_from_the_background() {
        let mut r = Rng::new(7);
        let all = dir(&mut r, 64);
        let studio = dir(&mut r, 64);
        let bag = dir(&mut r, 64);
        let wallet = dir(&mut r, 64);
        let land = dir(&mut r, 64);
        let mut looks = Vec::new();
        for _ in 0..12 {
            looks.push(Some(pic(
                &mut r,
                &[(&all, 0.25), (&studio, 0.2), (&bag, 0.3)],
            )));
        }
        for _ in 0..12 {
            looks.push(Some(pic(
                &mut r,
                &[(&all, 0.25), (&studio, 0.2), (&wallet, 0.3)],
            )));
        }
        // twenty landscapes on one background, never labelled
        for _ in 0..20 {
            looks.push(Some(pic(&mut r, &[(&all, 0.25), (&land, 0.5)])));
        }
        let mut input = Input {
            looks,
            ..Input::default()
        };
        input.yes.insert("bag".into(), set(0..9)); // 9, 10, 11 lack it
        input.yes.insert("wallet".into(), set(12..24));
        input.names.insert("bag".into(), "Сумка".into());
        input.names.insert("wallet".into(), "Гаманець".into());
        let checks = find(&input);
        let m: Vec<&Check> = checks.iter().filter(|c| c.ask == Ask::Missing).collect();
        assert_eq!(m.len(), 1, "{checks:?}");
        assert_eq!(m[0].label, "bag");
        let got: BTreeSet<usize> = m[0].files.iter().copied().collect();
        assert_eq!(got, set(9..12));
        // he says «ні» on one: never asked again
        input.no.insert("bag".into(), [10].into_iter().collect());
        let again = find(&input);
        let m = again.iter().find(|c| c.ask == Ask::Missing).unwrap();
        assert!(!m.files.contains(&10));
    }

    #[test]
    fn extra_merge_split_and_the_colour_rule() {
        let mut r = Rng::new(11);
        let all = dir(&mut r, 64);
        let studio = dir(&mut r, 64);
        let shrike = dir(&mut r, 64);
        let black = dir(&mut r, 64);
        let red = dir(&mut r, 64);
        let graham = dir(&mut r, 64);
        let dacha = dir(&mut r, 64);
        let mut looks = Vec::new();
        let mut add = |n: usize, parts: &[(&Vec<f64>, f64)], r: &mut Rng| {
            let s = looks.len();
            for _ in 0..n {
                looks.push(Some(pic(r, parts)));
            }
            s..s + n
        };
        let b = add(
            12,
            &[(&all, 0.2), (&studio, 0.2), (&shrike, 0.15), (&black, 0.2)],
            &mut r,
        );
        let rd = add(
            12,
            &[(&all, 0.2), (&studio, 0.2), (&shrike, 0.15), (&red, 0.2)],
            &mut r,
        );
        let g1 = add(10, &[(&all, 0.2), (&studio, 0.2), (&graham, 0.35)], &mut r);
        let g2 = add(10, &[(&all, 0.2), (&studio, 0.2), (&graham, 0.35)], &mut r);
        let d = add(10, &[(&all, 0.2), (&dacha, 0.55)], &mut r);
        let mut input = Input {
            looks,
            ..Input::default()
        };
        let mut black_files = set(b.clone());
        black_files.extend([g1.start, g1.start + 1]); // two Graham pictures wrongly «black»
        input.yes.insert("black".into(), black_files);
        input.yes.insert("red".into(), set(rd.clone()));
        let mut model = set(b.clone());
        model.extend(rd.clone());
        input.yes.insert("model".into(), model);
        input.yes.insert("g1".into(), set(g1.start + 2..g1.end));
        input.yes.insert("g2".into(), set(g2.clone()));
        let mut lump = set(d.clone());
        lump.extend(g2.start..g2.start + 6);
        input.yes.insert("lump".into(), lump);
        for (k, v) in [
            ("black", "Shrike чорний"),
            ("red", "Shrike червоний"),
            ("model", "Shrike"),
            ("g1", "Graham руда"),
            ("g2", "Грем руда"),
            ("lump", "Нове"),
        ] {
            input.names.insert(k.into(), v.into());
        }
        let checks = find(&input);
        let of = |a: Ask| checks.iter().filter(|c| c.ask == a).collect::<Vec<_>>();
        let extra = of(Ask::Extra);
        let off: BTreeSet<usize> = extra
            .iter()
            .filter(|c| c.label == "black")
            .flat_map(|c| c.files.clone())
            .collect();
        assert_eq!(
            off,
            [g1.start, g1.start + 1].into_iter().collect(),
            "{checks:#?}"
        );
        // Graham's two names are on different files: related, not one label, so never offered
        assert!(of(Ask::Merge).is_empty(), "{checks:#?}");
        let split = of(Ask::Split);
        assert!(split.iter().any(|c| c.label == "lump"), "{checks:#?}");
        // the model label covers black and red, which he named apart: no split
        assert!(!split.iter().any(|c| c.label == "model"), "{checks:#?}");
        // a second name on nearly the same files is one label under two names
        let mut alias = set(rd.clone());
        alias.remove(&rd.start);
        input.yes.insert("alias".into(), alias.clone());
        input.names.insert("alias".into(), "Червоний Шрайк".into());
        // and a model whose only colour so far is red is on the same files, but it is a colour variant
        input.yes.insert("model2".into(), set(rd.clone()));
        input.names.insert("model2".into(), "Shrike".into());
        let m: Vec<Check> = find(&input)
            .into_iter()
            .filter(|c| c.ask == Ask::Merge)
            .collect();
        assert!(
            m.iter()
                .any(|c| c.label == "alias" && c.other.as_deref() == Some("red")),
            "{m:#?}"
        );
        assert!(
            !m.iter()
                .any(|c| c.label == "model2" || c.other.as_deref() == Some("model2")),
            "{m:#?}"
        );
        assert_eq!(m[0].sets.len(), 2);
        // «Це різні»: the pair is not asked again
        input.distinct.insert(
            ["alias".to_string(), "red".to_string()]
                .into_iter()
                .collect(),
        );
        assert!(!find(&input)
            .iter()
            .any(|c| c.ask == Ask::Merge && c.label == "alias"));
    }

    #[test]
    fn names_compare_across_alphabets() {
        assert!(name_likeness("Graham руда", "Грем руда") > 0.8);
        assert!(name_likeness("Сумка", "Гаманець") < 0.7);
        assert!(variant_apart("Shrike чорний", "Shrike червоний"));
        assert!(!variant_apart("Graham руда", "Грем руда"));
        assert!(strictness([0, 0]) == 0.0);
        assert!(strictness([1, 20]) > 0.3);
    }
}
