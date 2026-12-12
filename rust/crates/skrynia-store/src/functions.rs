//! SQL functions that the archive's views and triggers call. The Python code registers the same names
//! (`label_schema.register`, `uuid_labels.register`), and both must give the same answers.

use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, Error};

use skrynia_labels::{membership_source, name_key, slice_name};

fn user_error(message: impl Into<String>) -> Error {
    Error::UserFunctionError(message.into().into())
}

fn text<'a>(ctx: &'a Context<'_>, i: usize, function: &str) -> rusqlite::Result<Option<&'a str>> {
    match ctx.get_raw(i) {
        ValueRef::Null => Ok(None),
        ValueRef::Text(bytes) => std::str::from_utf8(bytes)
            .map(Some)
            .map_err(|e| user_error(format!("{function}: argument {i} is not UTF-8: {e}"))),
        other => Err(user_error(format!(
            "{function}: argument {i} must be text, got {:?}",
            other.data_type()
        ))),
    }
}

/// Register `label_uuid`, `label_name_key`, `legacy_slice` and `membership_source` on a connection.
pub fn register(con: &Connection) -> rusqlite::Result<()> {
    let pure = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    con.create_scalar_function("label_uuid", 0, FunctionFlags::SQLITE_UTF8, |_| {
        Ok(uuid::Uuid::new_v4().to_string())
    })?;
    con.create_scalar_function("label_name_key", 1, pure, |ctx| {
        let name = text(ctx, 0, "label_name_key")?
            .ok_or_else(|| user_error("label_name_key: the name is NULL"))?;
        Ok(name_key(name))
    })?;
    con.create_scalar_function("legacy_slice", 3, pure, |ctx| {
        let role = text(ctx, 0, "legacy_slice")?.unwrap_or("");
        let kind = match ctx.get_raw(1) {
            ValueRef::Integer(0) => None,
            ValueRef::Real(0.0) => None,
            ValueRef::Integer(_) | ValueRef::Real(_) | ValueRef::Blob(_)
                if ["tag", "entity", "collection", "smart"].contains(&role) =>
            {
                return Err(user_error(
                    "legacy_slice: the kind of a user label must be text",
                ));
            }
            ValueRef::Text(_) => text(ctx, 1, "legacy_slice")?,
            _ => None,
        };
        let facet = text(ctx, 2, "legacy_slice")?;
        Ok(slice_name(role, kind, facet))
    })?;
    con.create_scalar_function("membership_source", 5, pure, |ctx| {
        let confidence = match ctx.get_raw(4) {
            ValueRef::Null => None,
            ValueRef::Integer(i) => Some(i as f64),
            ValueRef::Real(r) => Some(r),
            _ => return Err(user_error("membership_source: confidence must be a number")),
        };
        membership_source(
            text(ctx, 0, "membership_source")?,
            text(ctx, 1, "membership_source")?,
            text(ctx, 2, "membership_source")?,
            text(ctx, 3, "membership_source")?,
            confidence,
        )
        .map_err(|e| user_error(e.to_string()))
    })?;
    Ok(())
}
