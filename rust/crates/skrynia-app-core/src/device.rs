//! The device check in the window: what this device is, the speed test, the proposal of models for each
//! job and what the user confirmed (`skrynia-device`). Looking changes nothing; the test only proposes;
//! «Прийняти» or the user's own pick changes where the models run, and the background work reloads its
//! models then. Nothing is downloaded.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde_json::Value;
use skrynia_device::probe::{machine_name, Probe};
use skrynia_device::state::{device_dir, State, Status};
use skrynia_device::{bench, Job};
use skrynia_ocr::place;

use crate::{power, Core, Res};

/// What the user confirmed on this device, if anything.
pub fn confirmed(data: &Path) -> Option<State> {
    State::load(data, &machine_name())
}

/// Tell the model loaders where this device's confirmed choice runs them (as before the check when
/// nothing is confirmed).
pub fn apply(data: &Path) -> Option<State> {
    place::clear();
    let s = confirmed(data)?;
    s.apply();
    Some(s)
}

/// A confirmed number of a job's settings on this device.
pub fn setting(data: &Path, job: Job, key: &str) -> Option<f64> {
    confirmed(data)?.setting(job, key)
}

fn with_power(mut v: Value) -> Value {
    v["on_battery"] = (power::now() == power::Power::Battery).into();
    v
}

/// For the window: the device now, the last check, the proposal and what is confirmed, job by job.
pub fn status(core: &Core) -> Res<Value> {
    let now = Probe::detect(&core.data);
    Ok(with_power(
        Status::of(&core.data, now.clone()).to_json(&now),
    ))
}

/// Run the check (a few seconds; `step` gets each step's name). Only the proposal changes.
pub fn test(core: &Core, stop: &AtomicBool, step: impl FnMut(&str)) -> Res<Value> {
    let probe = Probe::detect(&core.data);
    let mut s =
        State::load(&core.data, &probe.machine).unwrap_or_else(|| State::new(probe.clone()));
    let b = bench::run(&core.data, &device_dir(&core.data), stop, step);
    s.tested(probe, b);
    s.save(&core.data)?;
    status(core)
}

fn load_or_new(data: &Path) -> State {
    confirmed(data).unwrap_or_else(|| State::new(Probe::detect(data)))
}

/// The user accepts the proposal for these jobs (all when empty).
pub fn accept(core: &Core, jobs: &[String]) -> Res<Value> {
    let jobs: Vec<Job> = jobs
        .iter()
        .map(|k| Job::from_key(k).ok_or_else(|| format!("невідома робота «{k}»")))
        .collect::<Res<_>>()?;
    let mut s = load_or_new(&core.data);
    s.accept(&jobs);
    s.save(&core.data)?;
    apply(&core.data);
    status(core)
}

/// The user's own choice for one job (an option's id from [`status`]).
pub fn choose(core: &Core, job: &str, id: &str) -> Res<Value> {
    let job = Job::from_key(job).ok_or_else(|| format!("невідома робота «{job}»"))?;
    let mut s = load_or_new(&core.data);
    s.choose(job, id)?;
    s.save(&core.data)?;
    apply(&core.data);
    status(core)
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrynia_ocr::place::Place;

    #[test]
    fn check_proposes_and_only_accepting_changes_where_models_run() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open_or_create(dir.path()).unwrap();
        let v = status(&core).unwrap();
        assert_eq!(v["needs_test"], true);
        assert_eq!(v["any_confirmed"], false);
        assert!(!device_dir(dir.path()).exists());

        let mut steps = Vec::new();
        let v = test(&core, &AtomicBool::new(false), |s| {
            steps.push(s.to_string())
        })
        .unwrap();
        assert_eq!(steps.len(), bench::STEPS.len());
        assert_eq!(v["needs_test"], false);
        assert_eq!(v["any_confirmed"], false);
        // no runtime in a fresh data folder: the model test says why
        assert!(v["bench"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l.as_str().unwrap().contains("ONNX Runtime")));
        assert!(apply(dir.path()).is_some());
        assert_eq!(place::get(place::SPEECH).place, Place::Auto);

        let v = accept(&core, &["speech".into()]).unwrap();
        assert_eq!(v["any_confirmed"], true);
        let speech = v["picks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["job"] == "speech")
            .unwrap();
        assert_eq!(speech["differs"], false);
        assert!(accept(&core, &["teleport".into()]).is_err());

        let opts = speech["options"].as_array().unwrap();
        let cpu = opts
            .iter()
            .find(|o| o["id"].as_str().unwrap().contains("|cpu|"))
            .unwrap();
        let v = choose(&core, "speech", cpu["id"].as_str().unwrap()).unwrap();
        let speech = v["picks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["job"] == "speech")
            .unwrap();
        assert_eq!(speech["confirmed"]["by_user"], true);
        assert_eq!(place::get(place::SPEECH).place, Place::Cpu);
        place::clear();
    }
}
