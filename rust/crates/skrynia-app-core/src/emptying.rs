//! The bin empties itself (docs/decisions.md, "The trash empties itself"): the window's side of
//! [`skrynia_import::emptying`]. His choice in «Параметри» → «Кошик», the question before a choice that would erase
//! files at once, and the look the keeper's thread takes.

use serde_json::{json, Value};
use skrynia_import::emptying::{self, Done, Rule};
use skrynia_store::Priority;

use crate::{err, Core, Res};

/// His choice and how much lies in the bin: `{days, gb, bytes}` (0: never, no limit), with the choices there are.
pub fn state(core: &Core) -> Res<Value> {
    let con = core.reader()?;
    let rule = Rule::read(&con).map_err(err)?;
    let bytes = emptying::holds(&con).map_err(err)?;
    Ok(json!({"days": rule.days, "gb": rule.gb, "bytes": bytes, "all_days": emptying::DAYS, "all_gb": emptying::SIZES}))
}

/// He chose when files leave the bin. A choice that would erase files at once changes nothing yet and comes back as
/// `{ask: {files, bytes}}`; with `sure` they are erased here, and `erased` says what went. A choice that keeps files
/// longer waits for nothing, also not for an emptying under way.
pub fn choose(core: &Core, rule: Rule, sure: bool) -> Res<Value> {
    if !rule.is_known() {
        return Err("Такого вибору немає.".into());
    }
    let now = Rule::read(&core.reader()?).map_err(err)?;
    if rule.stricter_than(&now) && !sure && core.own_originals()? {
        let look = emptying::look(core.writer(), Some(rule), true).map_err(err)?;
        if !look.due.is_empty() {
            let bytes: i64 = look.due.iter().map(|d| d.bytes).sum();
            return Ok(json!({"days": now.days, "gb": now.gb, "ask": {"files": look.due.len(), "bytes": bytes}}));
        }
    }
    core.writer().submit(Priority::User, move |con| rule.save(con)).wait().map_err(err)?;
    let mut out = json!({"days": rule.days, "gb": rule.gb});
    if sure {
        let done = empty(core, &mut || true)?;
        out["erased"] = json!({"files": done.files, "bytes": done.bytes, "failed": done.failed});
    }
    Ok(out)
}

/// One look at the bin of a space, with the erasing it calls for. A copy of an archive whose originals lie elsewhere
/// erases nothing there.
pub fn empty(core: &Core, go: &mut dyn FnMut() -> bool) -> Res<Done> {
    if !core.own_originals()? {
        return Ok(Done::default());
    }
    let done = emptying::run(core.writer(), go).map_err(err)?;
    if done.gone > 0 {
        core.touch();
    }
    Ok(done)
}
