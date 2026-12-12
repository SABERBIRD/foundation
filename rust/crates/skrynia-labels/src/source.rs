//! Where a membership statement comes from (`skrynia.uuid_labels.source`).

use std::fmt;

/// Roles of labels that the archive keeps for itself; the user never sets them.
pub const SERVICE_ROLES: [&str; 6] = ["service", "facet", "space", "copies", "similar", "letter"];

pub fn is_service_role(role: &str) -> bool {
    SERVICE_ROLES.contains(&role)
}

/// The Python function fails on this input, so the SQL call fails as well.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceError;

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("membership_source: a project statement without confidence")
    }
}

impl std::error::Error for SourceError {}

/// The stored source of a membership: `set` or `confirmed` (the user), `proposal` (the archive asks),
/// `derived` (the archive computed it) or `service`.
///
/// `provenance` is the old source name kept beside it (`user`, `signal`, `model` …), and `statement`
/// is what the user did when the provenance is `user`.
pub fn membership_source(
    role: Option<&str>,
    provenance: Option<&str>,
    model: Option<&str>,
    statement: Option<&str>,
    confidence: Option<f64>,
) -> Result<String, SourceError> {
    if role == Some("space") && model == Some("owner") {
        return Ok("service".into());
    }
    if provenance == Some("user") {
        return Ok(match statement {
            Some(s) if !s.is_empty() => s.to_owned(),
            _ => "set".into(),
        });
    }
    if role.is_some_and(is_service_role) {
        return Ok("service".into());
    }
    let proposal = matches!(model, Some("suggest") | Some("clip-suggest"))
        || (provenance == Some("model") && role == Some("event"));
    if proposal {
        return Ok("proposal".into());
    }
    if model == Some("project") {
        return match confidence {
            Some(c) if c < 1.0 => Ok("proposal".into()),
            Some(_) => Ok("derived".into()),
            None => Err(SourceError),
        };
    }
    Ok("derived".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_sets_unless_he_confirmed() {
        let s = |st| membership_source(Some("tag"), Some("user"), Some(""), st, Some(1.0)).unwrap();
        assert_eq!(s(None), "set");
        assert_eq!(s(Some("")), "set");
        assert_eq!(s(Some("confirmed")), "confirmed");
    }

    #[test]
    fn archive_guesses_are_proposals() {
        let s = |role, prov, model, c| {
            membership_source(Some(role), Some(prov), Some(model), None, Some(c)).unwrap()
        };
        assert_eq!(s("tag", "model", "suggest", 0.8), "proposal");
        assert_eq!(s("event", "model", "events-v1", 1.0), "proposal");
        assert_eq!(s("tag", "model", "project", 0.5), "proposal");
        assert_eq!(s("tag", "model", "project", 1.0), "derived");
        assert_eq!(s("facet", "signal", "", 1.0), "service");
        assert_eq!(s("space", "signal", "owner", 1.0), "service");
    }
}
