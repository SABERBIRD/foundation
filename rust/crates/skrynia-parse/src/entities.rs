//! `entities.py` and `secrets.py`: what code alone finds in a text — phone numbers, e-mail addresses,
//! IBANs, car plates, contract numbers, company codes, sums and dates; and keys, tokens and passwords.
//!
//! The patterns are Python's, with Python's `\w` written as `[\p{L}\p{N}_]` and `\s` with the four
//! separator characters Python also counts as space.

use std::sync::OnceLock;

use fancy_regex::Regex;

/// `entities.CODE_EXT`: code and markup, where numbers and "addresses" are noise.
pub const CODE_EXT: [&str; 25] = [
    ".css", ".scss", ".less", ".js", ".mjs", ".ts", ".json", ".xml", ".svg", ".map", ".py", ".php",
    ".java", ".c", ".cpp", ".h", ".cs", ".go", ".rs", ".sql", ".yml", ".yaml", ".ini", ".cfg",
    ".log",
];

const FILE_EXT: [&str; 26] = [
    "png", "jpg", "jpeg", "gif", "svg", "webp", "bmp", "ico", "css", "js", "json", "xml", "html",
    "htm", "pdf", "txt", "mp4", "mp3", "woff", "woff2", "ttf", "eot", "map", "php", "py", "zip",
];

/// `entities.LABEL_KINDS`: the kinds that become labels; sums and dates stay data only.
pub const LABEL_KINDS: [&str; 6] = ["телефон", "email", "IBAN", "номер авто", "номер", "ЄДРПОУ"];

macro_rules! pattern {
    ($name:ident, $re:expr) => {
        fn $name() -> &'static Regex {
            static RE: OnceLock<Regex> = OnceLock::new();
            RE.get_or_init(|| Regex::new($re).expect(stringify!($name)))
        }
    };
}

pattern!(
    phone,
    r"(?<![\d+])(?:\+?38)?[\s\x1c-\x1f(]*0\d{2}[\s\x1c-\x1f)\-]*\d{3}[\s\x1c-\x1f\-]?\d{2}[\s\x1c-\x1f\-]?\d{2}(?!\d)"
);
pattern!(
    email,
    r"(?i)(?<![\p{L}\p{N}_.+-])[\p{L}\p{N}_.+-]+@(?:[a-z0-9-]+\.)+([a-z]{2,24})(?![\p{L}\p{N}_.-])"
);
pattern!(iban, r"\bUA[\s\x1c-\x1f]?\d{2}(?:[\s\x1c-\x1f]?\d){25}\b");
pattern!(
    plate,
    r"(?<![\p{L}\p{N}_А-ЯІЇЄҐ])([ABCEHIKMOPTXАВСЕНІКМОРТХ]{2})[\s\x1c-\x1f]?(\d{4})[\s\x1c-\x1f]?([ABCEHIKMOPTXАВСЕНІКМОРТХ]{2})(?![\p{L}\p{N}_А-ЯІЇЄҐ])"
);
pattern!(
    number,
    r"(?i)(?:№|N°|No\.?|номер)[\s\x1c-\x1f]*([A-ZА-ЯІЇЄҐ]{0,4}[-/]?\d[\d\-/]{3,20})"
);
pattern!(edrpou, r"(?i)(?:ЄДРПОУ|ЕДРПОУ|код)\D{0,10}(\d{8})(?!\d)");
pattern!(
    amount,
    r"(?i)(\d[\d\s\x1c-\x1f]{0,9}[.,]\d{2})[\s\x1c-\x1f]?(грн|uah|₴|\$|usd|€|eur)"
);
pattern!(
    date,
    r"(?<!\d)(0?[1-9]|[12]\d|3[01])[./](0?[1-9]|1[0-2])[./]((?:19|20)\d{2})(?!\d)"
);
pattern!(not_digit, r"\D");
pattern!(space, r"[\s\x1c-\x1f]");

fn phone_of(s: &str) -> Option<String> {
    let mut d = not_digit().replace_all(s, "").into_owned();
    if d.chars().count() == 10 && d.starts_with('0') {
        d = format!("38{d}");
    }
    (d.chars().count() == 12 && d.starts_with("380")).then(|| format!("+{d}"))
}

const CYR: &str = "АВСЕНІКМОРТХ";
const LAT: &str = "ABCEHIKMOPTX";

fn to_latin(s: &str) -> String {
    s.chars()
        .map(|c| {
            CYR.chars()
                .position(|x| x == c)
                .and_then(|i| LAT.chars().nth(i))
                .unwrap_or(c)
        })
        .collect()
}

/// `entities.extract`: `[(kind, [values…])]` in Python's order, only kinds with values, at most `limit`
/// different values each.
pub fn extract(text: &str, limit: usize) -> Vec<(&'static str, Vec<String>)> {
    let t = crate::text::head(text, 200_000);
    let mut out: Vec<(&'static str, Vec<String>)> = Vec::new();
    let mut add = |kind: &'static str, val: Option<String>| {
        let slot = match out.iter().position(|(k, _)| *k == kind) {
            Some(i) => i,
            None => {
                out.push((kind, Vec::new()));
                out.len() - 1
            }
        };
        if let Some(val) = val.filter(|v| !v.is_empty()) {
            let list = &mut out[slot].1;
            if !list.contains(&val) && list.len() < limit {
                list.push(val);
            }
        }
    };
    let caps = |re: &'static Regex, s: &str| -> Vec<Vec<Option<String>>> {
        re.captures_iter(s)
            .filter_map(Result::ok)
            .map(|c| {
                (0..c.len())
                    .map(|i| c.get(i).map(|m| m.as_str().to_string()))
                    .collect()
            })
            .collect()
    };
    for c in caps(phone(), t) {
        add("телефон", c[0].as_deref().and_then(phone_of));
    }
    for c in caps(email(), t) {
        let tld = c[1].clone().unwrap_or_default().to_lowercase();
        if !FILE_EXT.contains(&tld.as_str()) {
            add(
                "email",
                c[0].as_ref()
                    .map(|m| m.to_lowercase().trim_matches('.').to_string()),
            );
        }
    }
    for c in caps(iban(), t) {
        add(
            "IBAN",
            c[0].as_ref()
                .map(|m| space().replace_all(m, "").into_owned()),
        );
    }
    let upper = t.to_uppercase();
    for c in caps(plate(), &upper) {
        let joined: String = c[1..]
            .iter()
            .map(|g| g.clone().unwrap_or_default())
            .collect();
        add("номер авто", Some(to_latin(&joined)));
    }
    for c in caps(number(), t) {
        add(
            "номер",
            c[1].as_ref()
                .map(|m| m.trim_matches(['-', '/']).to_string()),
        );
    }
    for c in caps(edrpou(), t) {
        add("ЄДРПОУ", c[1].clone());
    }
    for c in caps(amount(), t) {
        let sum = space()
            .replace_all(c[1].as_deref().unwrap_or(""), "")
            .into_owned();
        add(
            "сума",
            Some(format!(
                "{sum} {}",
                c[2].as_deref().unwrap_or("").to_lowercase()
            )),
        );
    }
    for c in caps(date(), t) {
        let n = |i: usize| {
            c[i].as_deref()
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(0)
        };
        add(
            "дата",
            Some(format!(
                "{}-{:02}-{:02}",
                c[3].as_deref().unwrap_or(""),
                n(2),
                n(1)
            )),
        );
    }
    out.retain(|(_, v)| !v.is_empty());
    out
}

/// What `secrets.scan` found: the kinds of sure finds and of maybe-finds, each once, in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Secrets {
    pub strong: Vec<&'static str>,
    pub weak: Vec<&'static str>,
}

fn strong() -> &'static [(&'static str, Regex)] {
    static ALL: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    ALL.get_or_init(|| {
        [
            ("приватний ключ", r"-----BEGIN (?:[A-Z]+ )?PRIVATE KEY-----"),
            ("токен GitHub", r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{30,}\b|\bgithub_pat_[A-Za-z0-9_]{40,}\b"),
            ("ключ AWS", r"\bAKIA[0-9A-Z]{16}\b"),
            ("ключ Google", r"\bAIza[0-9A-Za-z_\-]{35}\b"),
            ("ключ OpenAI/Anthropic", r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_\-]{20,}\b"),
            ("токен Slack", r"\bxox[abprs]-[A-Za-z0-9\-]{10,}\b"),
            ("токен Telegram-бота", r"\b\d{8,10}:[A-Za-z0-9_\-]{35}\b"),
            ("ключ 2FA (otpauth)", r"otpauth://[^\s\x1c-\x1f]+"),
            ("JWT-токен", r"\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}"),
            (
                "пароль",
                r"(?im)^[\s\x1c-\x1f]*(?:password|passwd|pass|пароль|парол)[\s\x1c-\x1f]*[:=][\s\x1c-\x1f]*[^\s\x1c-\x1f]{4,}",
            ),
            (
                "резервні коди 2FA",
                r"(?is)(?:backup|recovery|резервн[\p{L}\p{N}_]*)[\s\x1c-\x1f]+(?:codes?|код[\p{L}\p{N}_]*).{0,200}?(?:\b\d{4}[ -]?\d{4}\b.*?){4,}",
            ),
        ]
        .into_iter()
        .map(|(k, p)| (k, Regex::new(p).expect(k)))
        .collect()
    })
}

fn weak() -> &'static [(&'static str, Regex)] {
    static ALL: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    ALL.get_or_init(|| {
        [
            (
                "згадка пароля",
                r"(?i)\b(?:password|пароль|парол[ьяі]|pin-?код|секретн[\p{L}\p{N}_]+ ключ|api[ _-]?key|token|токен)\b",
            ),
            (
                "схоже на ключ",
                r"\b(?=[A-Za-z0-9_\-]*[A-Z])(?=[A-Za-z0-9_\-]*[a-z])(?=[A-Za-z0-9_\-]*\d)[A-Za-z0-9_\-]{32,}\b",
            ),
        ]
        .into_iter()
        .map(|(k, p)| (k, Regex::new(p).expect(k)))
        .collect()
    })
}

/// `secrets.scan` (the kinds; where each find is, the page works out when it masks the text).
pub fn scan_secrets(text: &str) -> Secrets {
    let t = crate::text::head(text, 300_000);
    let mut out = Secrets::default();
    for (kind, rx) in strong() {
        if rx.is_match(t).unwrap_or(false) && !out.strong.contains(kind) {
            out.strong.push(kind);
        }
    }
    for (kind, rx) in weak() {
        if rx.is_match(t).unwrap_or(false) && !out.weak.contains(kind) {
            out.weak.push(kind);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_like_python() {
        let t = "Тел. 067 123-45-67, ivan@Example.COM, logo@2x.png, авто АА1234ВВ, договір № АБ-12345/7, \
                 ЄДРПОУ: 12345678, 1 250,50 грн, 03.04.2021, UA21 3223 1300 0002 6007 2335 6600 1";
        let found = extract(t, 30);
        let get = |k: &str| {
            found
                .iter()
                .find(|(x, _)| *x == k)
                .map(|x| x.1.clone())
                .unwrap_or_default()
        };
        assert_eq!(get("телефон"), ["+380671234567"]);
        assert_eq!(get("email"), ["ivan@example.com"]);
        assert_eq!(get("номер авто"), ["AA1234BB"]);
        assert_eq!(get("ЄДРПОУ"), ["12345678"]);
        assert_eq!(get("дата"), ["2021-04-03"]);
        assert_eq!(get("IBAN"), ["UA213223130000026007233566001"]);
    }

    #[test]
    fn secrets_strong_and_weak() {
        let s = scan_secrets("password: hunter22\nsome token here");
        assert_eq!(s.strong, ["пароль"]);
        assert_eq!(s.weak, ["згадка пароля"]);
    }
}
