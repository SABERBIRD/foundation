//! Which model describes photos (`skrynia-describe`): the list with whether each fits this device, the
//! user's pick and the user's own model by its Hugging Face name. Choosing changes only which model the
//! «Опис фото» feature installs and uses; nothing is downloaded until the user presses «Встановити».

use serde_json::Value;
use skrynia_device::probe::Probe;

use crate::{install, Core, Res};

/// The models with whether each fits here, the recommended one, the one in use, and the feature's state.
pub fn options(core: &Core) -> Res<Value> {
    let mut v = skrynia_describe::options(&core.data, &Probe::recent(&core.data));
    v["features"] = install::list(&core.data);
    Ok(v)
}

/// The user picks a model from the list.
pub fn choose(core: &Core, id: &str) -> Res<Value> {
    skrynia_describe::choose(&core.data, id)?;
    options(core)
}

/// The user adds a model by its Hugging Face name or page; it is looked up (only its list of files is
/// read), kept and chosen. The error is a plain sentence for the window.
pub fn add(core: &Core, name: &str) -> Res<Value> {
    let m = skrynia_describe::lookup(name)?;
    skrynia_describe::add_own(&core.data, &m)?;
    skrynia_describe::choose(&core.data, &m.id)?;
    options(core)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_archive_lists_models_and_offers_one() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open_or_create(dir.path()).unwrap();
        let v = options(&core).unwrap();
        assert!(v["models"].as_array().unwrap().len() >= 5);
        assert!(v["current"].is_string());
        let f = v["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "describe")
            .unwrap();
        assert_ne!(f["state"], "installed");
        let v = choose(&core, "qwen3-vl-2b").unwrap();
        assert_eq!(v["current"], "qwen3-vl-2b");
        assert!(choose(&core, "nothing").is_err());
        assert!(add(&core, "not a name")
            .unwrap_err()
            .contains("Hugging Face"));
    }
}
