//! Telling voices apart in one recording: who said each phrase («Мовець 1», «Мовець 2» …).
//!
//! Each phrase long enough to judge gets a voice print from a speaker model ([`VoiceEngine`]); prints
//! that sound alike are grouped (average linkage on cosine similarity, merged while the groups are at
//! least [`Options::same`] alike), a group heard for only a moment joins the nearest larger one, and a
//! phrase too short to judge takes the voice of the phrase nearest in time. Voices are numbered in the
//! order they first speak, and a new paragraph starts where the voice changes.
//!
//! Each voice keeps its print, so a later step can *propose* that a voice is a person the user named in
//! another recording. Nothing here names anyone or joins recordings: that is the user's call.

use serde_json::{json, Value};

use crate::decode::{paragraphs, Options as DecodeOptions, Segment, Transcript};
use crate::mel::RATE;

/// A speaker model: a voice print of a stretch of 16 kHz mono sound.
pub trait VoiceEngine {
    /// The name results note the voices were told apart with.
    fn name(&self) -> &str;
    /// The voice print (any length; compared by direction only).
    fn embed(&mut self, samples: &[f32]) -> Result<Vec<f32>, String>;
}

/// How voices are told apart.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// Groups at least this alike (cosine similarity of their prints) are one voice.
    pub same: f32,
    /// Phrases shorter than this (seconds) are not judged; they take a neighbour's voice.
    pub min_phrase: f64,
    /// A long phrase is judged in pieces of up to this many seconds, their prints averaged.
    pub piece: f64,
    /// A voice heard for less than this in all (seconds) joins the most alike voice heard longer.
    pub min_voice: f64,
    /// At most this many phrases are judged (the longest); the rest take a neighbour's voice.
    pub max_phrases: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            same: 0.5,
            min_phrase: 1.0,
            piece: 10.0,
            min_voice: 3.0,
            max_phrases: 3000,
        }
    }
}

/// One voice heard in a recording.
#[derive(Debug, Clone, PartialEq)]
pub struct Speaker {
    /// «Мовець 1», «Мовець 2» … in the order they first speak.
    pub label: String,
    /// Seconds of phrases given to this voice.
    pub seconds: f64,
    /// The voice's print: the average of its judged phrases, length 1.
    pub voice: Vec<f32>,
}

impl Speaker {
    pub fn to_json(&self) -> Value {
        json!({
            "label": self.label,
            "seconds": (self.seconds * 100.0).round() / 100.0,
            "voice": self.voice.iter().map(|v| (v * 10_000.0).round() / 10_000.0).collect::<Vec<_>>(),
        })
    }
}

fn unit(mut v: Vec<f32>) -> Option<Vec<f32>> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if !n.is_finite() || n == 0.0 {
        return None;
    }
    v.iter_mut().for_each(|x| *x /= n);
    Some(v)
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn span<'a>(samples: &'a [f32], seg: &Segment) -> &'a [f32] {
    let at = |t: f64| ((t * RATE as f64).round().max(0.0) as usize).min(samples.len());
    let (a, b) = (at(seg.start), at(seg.end));
    &samples[a..b.max(a)]
}

/// The print of a phrase: of each piece, averaged and made length 1.
fn print(
    engine: &mut dyn VoiceEngine,
    sound: &[f32],
    opt: &Options,
) -> Result<Option<Vec<f32>>, String> {
    let piece = (opt.piece * RATE as f64) as usize;
    let least = (opt.min_phrase * RATE as f64) as usize;
    let mut sum: Option<Vec<f32>> = None;
    let mut at = 0;
    while at < sound.len() {
        let mut end = (at + piece).min(sound.len());
        if sound.len() - end < least {
            end = sound.len(); // a short tail goes with the last piece
        }
        if let Some(p) = unit(engine.embed(&sound[at..end])?) {
            match &mut sum {
                Some(s) if s.len() == p.len() => s.iter_mut().zip(&p).for_each(|(a, b)| *a += b),
                Some(_) => return Err("модель голосу дала відбитки різної довжини".into()),
                None => sum = Some(p),
            }
        }
        at = end;
    }
    Ok(sum.and_then(unit))
}

/// Average-linkage grouping of length-1 prints: the group of each print. Groups merge while they are at
/// least `same` alike on average (nearest-neighbour chain, so it takes n² time, not n³).
pub fn group(prints: &[Vec<f32>], same: f32) -> Vec<usize> {
    let n = prints.len();
    if n == 0 {
        return Vec::new();
    }
    // distances (1 − similarity), updated in place as groups merge (Lance–Williams)
    let mut d = vec![0f32; n * n];
    for i in 0..n {
        for j in i + 1..n {
            let v = 1.0 - dot(&prints[i], &prints[j]);
            d[i * n + j] = v;
            d[j * n + i] = v;
        }
    }
    let mut size = vec![1usize; n];
    let mut active = vec![true; n];
    let mut left = n;
    let mut merges: Vec<(f32, usize, usize)> = Vec::new();
    let mut chain: Vec<usize> = Vec::new();
    while left > 1 {
        if chain.is_empty() {
            chain.push(active.iter().position(|a| *a).expect("one left"));
        }
        let a = *chain.last().expect("not empty");
        let prev = chain.len().checked_sub(2).map(|i| chain[i]);
        let mut best = prev;
        let mut best_d = prev.map_or(f32::INFINITY, |p| d[a * n + p]);
        for x in 0..n {
            if active[x] && x != a && d[a * n + x] < best_d {
                best_d = d[a * n + x];
                best = Some(x);
            }
        }
        let b = best.expect("another left");
        if Some(b) == prev {
            chain.truncate(chain.len() - 2);
            merges.push((best_d, a.min(b), a.max(b)));
            let (keep, gone) = (a.min(b), a.max(b));
            let (sk, sg) = (size[keep] as f32, size[gone] as f32);
            for x in 0..n {
                if active[x] && x != keep && x != gone {
                    let v = (sk * d[keep * n + x] + sg * d[gone * n + x]) / (sk + sg);
                    d[keep * n + x] = v;
                    d[x * n + keep] = v;
                }
            }
            size[keep] += size[gone];
            active[gone] = false;
            left -= 1;
        } else {
            chain.push(b);
        }
    }
    // the merges closer than the cut, nearest first (average linkage never merges closer later)
    merges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for (dist, a, b) in merges {
        if dist > 1.0 - same {
            break;
        }
        let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
        parent[ra.max(rb)] = ra.min(rb);
    }
    let mut ids: Vec<usize> = Vec::new();
    (0..n)
        .map(|i| {
            let r = root(&mut parent, i);
            match ids.iter().position(|x| *x == r) {
                Some(k) => k,
                None => {
                    ids.push(r);
                    ids.len() - 1
                }
            }
        })
        .collect()
}

/// Tell the voices of a read recording apart: sets each phrase's speaker, the speakers and the
/// paragraphs (a new one where the voice changes). Leaves the transcript as it was when no phrase is
/// long enough to judge.
pub fn assign(
    t: &mut Transcript,
    samples: &[f32],
    engine: &mut dyn VoiceEngine,
    opt: &Options,
    decode: &DecodeOptions,
) -> Result<(), String> {
    let long = |s: &Segment| s.end - s.start;
    let mut judged: Vec<usize> = (0..t.segments.len())
        .filter(|i| long(&t.segments[*i]) >= opt.min_phrase)
        .collect();
    if judged.len() > opt.max_phrases {
        judged.sort_by(|a, b| long(&t.segments[*b]).total_cmp(&long(&t.segments[*a])));
        judged.truncate(opt.max_phrases);
        judged.sort_unstable();
    }
    let mut prints = Vec::new();
    let mut which = Vec::new();
    for i in judged {
        if let Some(p) = print(engine, span(samples, &t.segments[i]), opt)? {
            prints.push(p);
            which.push(i);
        }
    }
    if prints.is_empty() {
        return Ok(());
    }
    let mut groups = group(&prints, opt.same);
    let count = groups.iter().max().map_or(0, |m| m + 1);
    let centre = |groups: &[usize], g: usize| {
        let mut s = vec![0f32; prints[0].len()];
        for (p, _) in prints.iter().zip(groups).filter(|(_, k)| **k == g) {
            s.iter_mut().zip(p).for_each(|(a, b)| *a += b);
        }
        unit(s)
    };
    // a voice heard for a moment joins the most alike voice heard longer
    let heard = |groups: &[usize], g: usize| -> f64 {
        which
            .iter()
            .zip(groups)
            .filter(|(_, k)| **k == g)
            .map(|(i, _)| long(&t.segments[*i]))
            .sum()
    };
    let long_voices: Vec<usize> = (0..count)
        .filter(|g| heard(&groups, *g) >= opt.min_voice)
        .collect();
    if !long_voices.is_empty() {
        let centres: Vec<Option<Vec<f32>>> = (0..count).map(|g| centre(&groups, g)).collect();
        for g in (0..count).filter(|g| !long_voices.contains(g)) {
            let Some(c) = &centres[g] else { continue };
            let to = long_voices
                .iter()
                .copied()
                .max_by(|a, b| {
                    let s = |k: usize| centres[k].as_ref().map_or(f32::MIN, |x| dot(c, x));
                    s(*a).total_cmp(&s(*b))
                })
                .expect("not empty");
            groups.iter_mut().filter(|k| **k == g).for_each(|k| *k = to);
        }
    }
    // the judged phrases' voices; numbered in the order they first speak
    let mut order: Vec<usize> = Vec::new();
    for g in &groups {
        if !order.contains(g) {
            order.push(*g);
        }
    }
    for seg in &mut t.segments {
        seg.speaker = None;
    }
    for (i, g) in which.iter().zip(&groups) {
        t.segments[*i].speaker = order.iter().position(|x| x == g);
    }
    // the rest: the voice of the judged phrase nearest in time (the one before on a tie)
    let known: Vec<(f64, f64, usize)> = which
        .iter()
        .map(|i| {
            let s = &t.segments[*i];
            (s.start, s.end, s.speaker.expect("set"))
        })
        .collect();
    for seg in t.segments.iter_mut().filter(|s| s.speaker.is_none()) {
        let gap = |k: &(f64, f64, usize)| {
            if k.1 <= seg.start {
                seg.start - k.1
            } else if k.0 >= seg.end {
                k.0 - seg.end + 1e-9
            } else {
                0.0
            }
        };
        seg.speaker = known
            .iter()
            .min_by(|a, b| gap(a).total_cmp(&gap(b)))
            .map(|k| k.2);
    }
    t.speakers = order
        .iter()
        .enumerate()
        .map(|(n, g)| Speaker {
            label: format!("Мовець {}", n + 1),
            seconds: t
                .segments
                .iter()
                .filter(|s| s.speaker == Some(n))
                .map(long)
                .sum(),
            voice: centre(&groups, *g).unwrap_or_default(),
        })
        .collect();
    t.paragraphs = paragraphs(&t.segments, decode);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stand_in::{tone, Voices};

    fn seg(start: f64, end: f64, text: &str) -> Segment {
        Segment {
            start,
            end,
            text: text.into(),
            logprob: 0.0,
            speaker: None,
        }
    }

    #[test]
    fn grouping_cuts_where_asked() {
        let v = |x: f32, y: f32| unit(vec![x, y]).unwrap();
        let prints = [
            v(1.0, 0.0),
            v(0.95, 0.1),
            v(0.0, 1.0),
            v(0.1, 0.95),
            v(1.0, 0.05),
        ];
        assert_eq!(group(&prints, 0.5), [0, 0, 1, 1, 0]);
        assert_eq!(group(&prints, 0.9999), [0, 1, 2, 3, 4]);
        assert_eq!(group(&prints, -1.0), [0, 0, 0, 0, 0]);
        assert!(group(&[], 0.5).is_empty());
    }

    #[test]
    fn two_voices_a_moment_and_short_phrases() {
        // a low voice, a high voice, the low again, a short reply, and a one-second cough of a third
        let mut samples = Vec::new();
        for (hz, secs) in [
            (220.0, 3.0),
            (1800.0, 4.0),
            (220.0, 3.0),
            (1800.0, 0.6),
            (5000.0, 1.2),
        ] {
            samples.extend(tone(hz, secs));
        }
        let mut t = Transcript {
            language: Some("uk".into()),
            language_probability: 1.0,
            duration: 11.8,
            segments: vec![
                seg(0.0, 3.0, "Привіт."),
                seg(3.0, 7.0, "Як справи?"),
                seg(7.0, 10.0, "Добре."),
                seg(10.0, 10.6, "Так."),
                seg(10.6, 11.8, "Кхе."),
            ],
            paragraphs: vec![vec![0, 1, 2, 3, 4]],
            speakers: Vec::new(),
        };
        let mut engine = Voices::default();
        assign(
            &mut t,
            &samples,
            &mut engine,
            &Options::default(),
            &DecodeOptions::default(),
        )
        .unwrap();
        let who: Vec<_> = t.segments.iter().map(|s| s.speaker).collect();
        // the short «Так.» takes the voice nearest in time (the low voice before it); the cough was
        // heard for a moment and joins a longer voice
        assert_eq!(who[..4], [Some(0), Some(1), Some(0), Some(0)]);
        assert!(who[4].is_some());
        assert_eq!(t.speakers.len(), 2);
        assert_eq!(t.speakers[0].label, "Мовець 1");
        assert_eq!(t.speakers[1].label, "Мовець 2");
        let heard: f64 = t.speakers.iter().map(|s| s.seconds).sum();
        assert!((heard - 11.8).abs() < 1e-9);
        assert!((dot(&t.speakers[0].voice, &t.speakers[0].voice) - 1.0).abs() < 1e-4);
        // a paragraph at every change of voice
        assert_eq!(t.paragraphs[..3], [vec![0], vec![1], vec![2, 3]]);
        // judged in pieces: 3 s, 4 s, 3 s and 1.2 s phrases are one piece each
        assert_eq!(engine.calls, 4);
        let j = t.to_json();
        assert_eq!(j["segments"][1]["speaker"], 1);
        assert_eq!(j["speakers"][0]["label"], "Мовець 1");
    }

    #[test]
    fn nothing_long_enough_leaves_it_as_it_was() {
        let samples = tone(220.0, 0.5);
        let mut t = Transcript {
            language: None,
            language_probability: 0.0,
            duration: 0.5,
            segments: vec![seg(0.0, 0.5, "Так.")],
            paragraphs: vec![vec![0]],
            speakers: Vec::new(),
        };
        let before = t.clone();
        assign(
            &mut t,
            &samples,
            &mut Voices::default(),
            &Options::default(),
            &DecodeOptions::default(),
        )
        .unwrap();
        assert_eq!(t, before);
    }

    #[test]
    fn long_phrases_are_judged_in_pieces() {
        let samples = tone(220.0, 25.5);
        let mut t = Transcript {
            language: None,
            language_probability: 0.0,
            duration: 25.5,
            segments: vec![seg(0.0, 25.5, "Довго.")],
            paragraphs: vec![vec![0]],
            speakers: Vec::new(),
        };
        let mut engine = Voices::default();
        assign(
            &mut t,
            &samples,
            &mut engine,
            &Options::default(),
            &DecodeOptions::default(),
        )
        .unwrap();
        // 10 + 10 + 5.5 (a tail under a second would join the last piece)
        assert_eq!(engine.calls, 3);
        assert_eq!(t.speakers.len(), 1);
        assert_eq!(t.segments[0].speaker, Some(0));
    }
}
