//! Branches of the label tree and the starting slice of a label (`skrynia.tree`, `slice_name`).

/// Branches in page order; the last two are the neutral and the service branch.
pub const BRANCHES: [&str; 11] = [
    "Події",
    "Люди",
    "Тварини",
    "Речі",
    "Місця",
    "Час",
    "Вигляд",
    "Вміст",
    "Проєкти",
    "Інше",
    "Метадані",
];
pub const SERVICE: &str = "Метадані";
pub const NEUTRAL: &str = "Інше";

/// Kind of a user or automatic label → branch and sub-branch.
pub const KIND_BRANCH: [(&str, (&str, Option<&str>)); 9] = [
    ("подія", ("Події", None)),
    ("людина", ("Люди", None)),
    ("тварина", ("Тварини", None)),
    ("виріб", ("Речі", Some("Вироби"))),
    ("бренд", ("Речі", Some("Бренди"))),
    ("місце", ("Місця", None)),
    ("проєкт", ("Проєкти", None)),
    ("документ", ("Вміст", None)),
    ("мітка", (NEUTRAL, None)),
];

/// Facets read or computed from the file (parent label name) → branch and sub-branch.
pub const FACET_BRANCH: [(&str, (&str, Option<&str>)); 14] = [
    ("Дата", ("Час", None)),
    ("Папка", (SERVICE, Some("Джерело"))),
    ("Тип", (SERVICE, Some("Тип"))),
    ("Формат", (SERVICE, Some("Формат"))),
    ("Місце (GPS)", ("Місця", None)),
    ("Колір", ("Вигляд", Some("Колір"))),
    ("Автор", ("Люди", None)),
    ("Від кого", ("Люди", None)),
    ("Телефон", ("Вміст", Some("Телефон"))),
    ("Email", ("Вміст", Some("Email"))),
    ("IBAN", ("Вміст", Some("IBAN"))),
    ("Номер авто", ("Вміст", Some("Номер авто"))),
    ("Номер", ("Вміст", Some("Номер"))),
    ("ЄДРПОУ", ("Вміст", Some("ЄДРПОУ"))),
];

const USER_ROLES: [&str; 4] = ["tag", "entity", "collection", "smart"];

fn kind_branch(kind: &str) -> Option<(&'static str, Option<&'static str>)> {
    KIND_BRANCH
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, v)| *v)
}

fn facet_branch(facet: &str) -> Option<(&'static str, Option<&'static str>)> {
    FACET_BRANCH
        .iter()
        .find(|(k, _)| *k == facet)
        .map(|(_, v)| *v)
}

/// Branch and sub-branch of a legacy label (`tree.branch_of`).
pub fn branch_of(role: &str, kind: Option<&str>, facet: Option<&str>) -> (String, Option<String>) {
    let own = |(b, g): (&str, Option<&str>)| (b.to_owned(), g.map(str::to_owned));
    if role == "event" {
        return own(("Події", None));
    }
    if USER_ROLES.contains(&role) {
        let kind = match kind {
            Some(k) if !k.is_empty() => k.to_lowercase(),
            _ => "мітка".to_owned(),
        };
        return own(kind_branch(&kind).unwrap_or((NEUTRAL, None)));
    }
    if role == "facet" {
        let name = facet.unwrap_or("");
        return match facet_branch(name) {
            Some(found) => own(found),
            None => (
                SERVICE.to_owned(),
                facet.filter(|f| !f.is_empty()).map(str::to_owned),
            ),
        };
    }
    if role == "letter" {
        return own(("Вміст", Some("Листи")));
    }
    own((SERVICE, None))
}

/// The slice a label starts in (`label_schema.slice_name`, SQL `legacy_slice`).
///
/// A user label of an unknown kind gets a slice named after the kind itself.
pub fn slice_name(role: &str, kind: Option<&str>, facet: Option<&str>) -> String {
    if let Some(k) = kind.filter(|k| !k.is_empty()) {
        if USER_ROLES.contains(&role) && kind_branch(&caseless::default_case_fold_str(k)).is_none()
        {
            let named = capitalize(python_strip(k));
            return if named.is_empty() {
                NEUTRAL.to_owned()
            } else {
                named
            };
        }
    }
    let (branch, group) = branch_of(role, kind, facet);
    group.unwrap_or(branch)
}

/// Python's `str.strip()`: whitespace as `str.isspace` sees it.
pub fn python_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// Python's `str.capitalize()`: first character in title case, the rest in lower case.
fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = title_case(first);
    out.push_str(&chars.as_str().to_lowercase());
    out
}

fn title_case(c: char) -> String {
    // The few letters whose title case differs from their upper case (digraphs).
    match c {
        'Ǆ' | 'ǅ' | 'ǆ' => "ǅ".into(),
        'Ǉ' | 'ǈ' | 'ǉ' => "ǈ".into(),
        'Ǌ' | 'ǋ' | 'ǌ' => "ǋ".into(),
        'Ǳ' | 'ǲ' | 'ǳ' => "ǲ".into(),
        other => other.to_uppercase().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_kinds_go_to_their_branch() {
        assert_eq!(slice_name("tag", Some("виріб"), None), "Вироби");
        assert_eq!(slice_name("tag", Some("Людина"), None), "Люди");
        assert_eq!(slice_name("event", None, None), "Події");
        assert_eq!(slice_name("facet", None, Some("Дата")), "Час");
        assert_eq!(slice_name("facet", None, Some("Камера")), "Камера");
    }

    #[test]
    fn unknown_kind_names_its_own_slice() {
        assert_eq!(
            slice_name("tag", Some("  колекція РЕЧЕЙ "), None),
            "Колекція речей"
        );
        assert_eq!(slice_name("tag", Some("   "), None), NEUTRAL);
    }
}
