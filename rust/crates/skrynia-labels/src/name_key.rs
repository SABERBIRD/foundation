//! Name folding for label lookup (`skrynia.label_schema.name_key`).

use std::sync::OnceLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

/// Consonants after which an English long i (`Shrike`) is written «ай» in Ukrainian (`Шрайк`).
const LONG_I_CONSONANTS: &str = "bcdfghklmnprstvwz";

fn words() -> &'static Regex {
    // Python's `[^\W_]+`: characters for which `str.isalnum()` holds (letters and numbers).
    static WORDS: OnceLock<Regex> = OnceLock::new();
    WORDS.get_or_init(|| Regex::new(r"[\p{L}\p{N}]+").expect("valid pattern"))
}

/// Fold Ukrainian spelling and common English vowel spellings for label lookup.
///
/// Steps, as in the Python code: NFKC, case folding, split into words of letters and numbers,
/// English long-i spellings become `ay` in ASCII words, Ukrainian letters are transliterated,
/// words are joined by single spaces.
pub fn name_key(name: &str) -> String {
    let normal: String = name.nfkc().collect();
    let folded = caseless::default_case_fold_str(&normal);
    let mut out: Vec<String> = Vec::new();
    for found in words().find_iter(&folded) {
        let mut word = found.as_str().to_owned();
        if word.is_ascii() {
            word = long_i_before_e(&word);
            word = igh(&word);
        }
        out.push(transliterate(&word));
    }
    out.join(" ")
}

/// `re.sub(r"i([bcdfghklmnprstvwz]+)e$", r"ay\1", word)`.
fn long_i_before_e(word: &str) -> String {
    let bytes = word.as_bytes();
    let Some((&b'e', rest)) = bytes.split_last() else {
        return word.to_owned();
    };
    let run = rest
        .iter()
        .rev()
        .take_while(|b| LONG_I_CONSONANTS.as_bytes().contains(b))
        .count();
    if run == 0 || rest.len() <= run || rest[rest.len() - run - 1] != b'i' {
        return word.to_owned();
    }
    let i = rest.len() - run - 1;
    format!("{}ay{}", &word[..i], &word[i + 1..rest.len()])
}

/// `re.sub(r"igh(?=t|$)", "ay", word)`.
fn igh(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut rest = word;
    while let Some(at) = rest.find("igh") {
        let after = &rest[at + 3..];
        if after.is_empty() || after.starts_with('t') {
            out.push_str(&rest[..at]);
            out.push_str("ay");
        } else {
            out.push_str(&rest[..at + 3]);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn transliterate(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for c in word.chars() {
        let latin = match c {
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
            'ь' => "",
            'ю' => "yu",
            'я' => "ya",
            other => {
                out.push(other);
                continue;
            }
        };
        out.push_str(latin);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrike_in_both_alphabets_is_one_name() {
        assert_eq!(name_key("Шрайк"), "shrayk");
        assert_eq!(name_key("Shrike"), name_key("Шрайк"));
        assert_eq!(name_key("Night"), "nayt");
    }

    #[test]
    fn colour_variant_keeps_its_own_name() {
        // A colour variant is a different classification from the model, and its key differs.
        assert_ne!(name_key("Шрайк червоний"), name_key("Шрайк"));
    }

    #[test]
    fn long_i_needs_consonants_and_final_e() {
        assert_eq!(long_i_before_e("ie"), "ie");
        assert_eq!(long_i_before_e("e"), "e");
        assert_eq!(long_i_before_e("ice"), "ayc");
        assert_eq!(long_i_before_e("cream"), "cream");
        assert_eq!(igh("sighthigh"), "saythay");
        assert_eq!(igh("highs"), "highs");
    }
}
