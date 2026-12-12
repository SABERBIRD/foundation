//! What this device's check found and what the user confirmed, kept in the data folder under
//! `.skrynia/device/<computer name>.json` (one file a device, so a folder shared by two computers keeps
//! both). The proposal and the confirmed choice are kept apart: a new check only changes the proposal, and
//! only the user's «Прийняти» or their own pick changes what runs.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use skrynia_ocr::place::{self, Run};

use crate::bench::Bench;
use crate::probe::Probe;
use crate::profile::{choose, options, Job, Pick, Profile};

/// The folder of the device files in a data folder.
pub fn device_dir(data: &Path) -> PathBuf {
    data.join(".skrynia").join("device")
}

/// The file of one device: its computer name with anything unsafe in a file name replaced.
pub fn device_file(data: &Path, machine: &str) -> PathBuf {
    let safe: String = machine
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(60)
        .collect();
    let safe = if safe.is_empty() { "device".to_string() } else { safe };
    device_dir(data).join(format!("{safe}.json"))
}

/// One device's check and choice.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub machine: String,
    /// What the device was at the last check.
    pub probe: Probe,
    pub bench: Option<Bench>,
    pub tested_at: Option<String>,
    /// The check's proposal.
    pub suggested: Profile,
    /// What the user confirmed or chose, job by job (a job missing here runs as before the check: the
    /// graphics card where it can).
    pub confirmed: Profile,
    pub confirmed_at: Option<String>,
}

fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()
}

impl State {
    /// A device seen for the first time: its proposal from what it is, nothing confirmed.
    pub fn new(probe: Probe) -> State {
        State {
            machine: probe.machine.clone(),
            suggested: choose(&probe, None),
            probe,
            bench: None,
            tested_at: None,
            confirmed: Profile::default(),
            confirmed_at: None,
        }
    }

    pub fn load(data: &Path, machine: &str) -> Option<State> {
        let text = std::fs::read_to_string(device_file(data, machine)).ok()?;
        let v: Value = serde_json::from_str(&text).ok()?;
        Some(State {
            machine: v["machine"].as_str().unwrap_or(machine).to_string(),
            probe: Probe::from_json(&v["probe"]),
            bench: (!v["bench"].is_null()).then(|| Bench::from_json(&v["bench"])),
            tested_at: v["tested_at"].as_str().map(str::to_string),
            suggested: Profile::from_json(&v["suggested"]),
            confirmed: Profile::from_json(&v["confirmed"]),
            confirmed_at: v["confirmed_at"].as_str().map(str::to_string),
        })
    }

    /// Write the file (through a temporary file, so a crash never leaves half of it).
    pub fn save(&self, data: &Path) -> Result<(), String> {
        let file = device_file(data, &self.machine);
        std::fs::create_dir_all(device_dir(data)).map_err(|e| e.to_string())?;
        let v = json!({
            "version": 1, "machine": self.machine, "probe": self.probe.to_json(),
            "bench": self.bench.as_ref().map(Bench::to_json), "tested_at": self.tested_at,
            "suggested": self.suggested.to_json(), "confirmed": self.confirmed.to_json(),
            "confirmed_at": self.confirmed_at,
        });
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &file).map_err(|e| e.to_string())
    }

    /// A finished check: the new proposal; what the user confirmed stays as it is.
    pub fn tested(&mut self, probe: Probe, bench: Bench) {
        self.suggested = choose(&probe, Some(&bench));
        self.probe = probe;
        self.bench = Some(bench);
        self.tested_at = Some(now());
    }

    /// The user accepts the proposal for these jobs (all the jobs the program has when empty).
    pub fn accept(&mut self, jobs: &[Job]) {
        for p in &self.suggested.picks {
            // jobs not in the program yet stay a reference, never confirmed
            if (jobs.is_empty() && p.job.ready()) || jobs.contains(&p.job) {
                let mut p = p.clone();
                p.by_user = false;
                self.confirmed.put(p);
            }
        }
        self.confirmed.measured = self.suggested.measured;
        self.confirmed_at = Some(now());
    }

    /// The user's own choice for a job, one of [`options`] by its id.
    pub fn choose(&mut self, job: Job, id: &str) -> Result<&Pick, String> {
        let mut pick = options(job, &self.probe)
            .into_iter()
            .find(|o| o.id() == id)
            .ok_or_else(|| format!("для «{}» на цьому пристрої такого вибору немає", job.uk()))?;
        pick.by_user = true;
        pick.why = match self.suggested.get(job) {
            Some(s) if s.same(&pick) => s.why.clone(),
            _ => "твій вибір".to_string(),
        };
        self.confirmed.put(pick);
        self.confirmed_at = Some(now());
        Ok(self.confirmed.get(job).expect("just put"))
    }

    /// The jobs whose proposal differs from what is confirmed (a job never confirmed counts).
    pub fn differs(&self) -> Vec<Job> {
        self.suggested
            .picks
            .iter()
            .filter(|s| s.job.ready() && self.confirmed.get(s.job).is_none_or(|c| !c.same(s)))
            .map(|s| s.job)
            .collect()
    }

    /// Where the models of each job run now: the confirmed places, the rest as before the check.
    pub fn runs(&self) -> Vec<(&'static str, Run)> {
        let mut out = Vec::new();
        for job in Job::ALL {
            let Some(name) = job.place_job() else { continue };
            let run = self.confirmed.get(job).map_or(Run::default(), |p| Run {
                place: p.place,
                threads: p.threads,
            });
            out.push((name, run));
        }
        out
    }

    /// Tell the model loaders where to run (models already loaded keep their place until reloaded).
    pub fn apply(&self) {
        for (job, run) in self.runs() {
            place::set(job, run);
        }
    }

    /// A confirmed number of a job's settings.
    pub fn setting(&self, job: Job, key: &str) -> Option<f64> {
        self.confirmed.get(job)?.settings.get(key).copied()
    }
}

/// Where a device stands, for the window.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub state: State,
    /// No check has run on this device yet.
    pub never_tested: bool,
    /// The hardware is not what it was at the last check.
    pub hardware_changed: bool,
}

impl Status {
    /// Read the device's file and compare with what the device is now (a device without a file gets a
    /// proposal from what it is; nothing is written).
    pub fn of(data: &Path, now: Probe) -> Status {
        match State::load(data, &now.machine) {
            None => Status {
                never_tested: true,
                hardware_changed: false,
                state: State::new(now),
            },
            Some(mut s) => {
                let changed = s.probe.fingerprint() != now.fingerprint();
                if changed && s.tested_at.is_none() {
                    s.suggested = choose(&now, None);
                }
                if !changed {
                    // free memory and disk move; the hardware is the same
                    s.probe.ram_free_mb = now.ram_free_mb;
                    s.probe.disk_free_mb = now.disk_free_mb;
                }
                Status {
                    never_tested: s.tested_at.is_none(),
                    hardware_changed: changed,
                    state: s,
                }
            }
        }
    }

    /// The check should run (first time on this device, or new hardware).
    pub fn needs_test(&self) -> bool {
        self.never_tested || self.hardware_changed
    }

    pub fn to_json(&self, now: &Probe) -> Value {
        let s = &self.state;
        let picks: Vec<Value> = Job::ALL
            .iter()
            .map(|&job| {
                let suggested = s.suggested.get(job);
                let confirmed = s.confirmed.get(job);
                json!({
                    "job": job.key(), "job_uk": job.uk(), "ready": job.ready(),
                    "suggested": suggested.map(Pick::to_json),
                    "confirmed": confirmed.map(Pick::to_json),
                    "differs": match (suggested, confirmed) {
                        (Some(a), Some(b)) => !a.same(b),
                        (Some(_), None) => true,
                        _ => false,
                    },
                    "options": if job.ready() {
                        options(job, &s.probe).iter().map(|o| json!({"id": o.id(), "what": o.what_uk()})).collect::<Vec<_>>()
                    } else { Vec::new() },
                })
            })
            .collect();
        json!({
            "machine": s.machine,
            "never_tested": self.never_tested,
            "hardware_changed": self.hardware_changed,
            "needs_test": self.needs_test(),
            "tested_at": s.tested_at,
            "confirmed_at": s.confirmed_at,
            "any_confirmed": !s.confirmed.picks.is_empty(),
            "differs": s.differs().iter().map(|j| j.key()).collect::<Vec<_>>(),
            "device": now.lines_uk(),
            "device_then": if self.hardware_changed { s.probe.lines_uk() } else { Vec::new() },
            "bench": s.bench.as_ref().map(Bench::lines_uk),
            "notes": s.suggested.notes,
            "measured": s.suggested.measured,
            "picks": picks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::OnnxRun;
    use crate::probe::{Gpu, Vendor};
    use skrynia_ocr::place::Place;

    fn pc() -> Probe {
        Probe {
            os: "windows".into(),
            machine: "Мій ПК".into(),
            cpu: "cpu".into(),
            threads: 12,
            features: vec!["avx2".into()],
            ram_mb: 32768,
            ram_free_mb: 16000,
            gpus: vec![Gpu {
                name: "NVIDIA GeForce GTX 1070".into(),
                vendor: Vendor::Nvidia,
                vram_mb: 8192,
                compute: Some((6, 1)),
                driver: None,
            }],
            disk_free_mb: Some(500_000),
            has_battery: false,
        }
    }

    fn measured(cuda: Option<f64>) -> Bench {
        Bench {
            onnx: vec![
                OnnxRun { place: Place::Cpu, ms: Some(10.0), error: None },
                OnnxRun { place: Place::Cuda, ms: cuda, error: None },
                OnnxRun { place: Place::DirectMl, ms: Some(2.0), error: None },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn nothing_is_confirmed_until_the_user_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let st = Status::of(dir.path(), pc());
        assert!(st.never_tested && st.needs_test());
        assert!(st.state.confirmed.picks.is_empty());
        assert!(st.state.runs().iter().all(|(_, r)| r.place == Place::Auto));
        // nothing written by only looking
        assert!(!device_dir(dir.path()).exists());

        let mut s = st.state;
        s.tested(pc(), measured(None));
        s.save(dir.path()).unwrap();
        let again = Status::of(dir.path(), pc());
        assert!(!again.needs_test());
        assert!(again.state.confirmed.picks.is_empty());
        // the jobs not in the program yet are only a reference: never counted, never confirmed
        assert_eq!(again.state.differs().len(), Job::ALL.iter().filter(|j| j.ready()).count());

        let mut s = again.state;
        s.accept(&[]);
        assert!(s.differs().is_empty());
        assert!(s.confirmed.get(Job::Llm).is_none());
        let speech = s.runs().into_iter().find(|(j, _)| *j == place::SPEECH).unwrap().1;
        assert_eq!(speech.place, Place::DirectMl);
        s.save(dir.path()).unwrap();
        assert_eq!(State::load(dir.path(), "Мій ПК").unwrap(), s);
        assert!(device_file(dir.path(), "Мій ПК").ends_with("Мій_ПК.json"));
    }

    #[test]
    fn a_new_check_only_proposes() {
        let mut s = State::new(pc());
        s.tested(pc(), measured(None));
        s.accept(&[]);
        // CUDA installed later: the check now finds it faster
        s.tested(pc(), measured(Some(1.0)));
        assert_eq!(s.confirmed.get(Job::Speech).unwrap().place, Place::DirectMl);
        assert_eq!(s.suggested.get(Job::Speech).unwrap().place, Place::Cuda);
        let d = s.differs();
        assert!(d.contains(&Job::Speech) && d.contains(&Job::Ocr));
        assert!(!d.contains(&Job::Voices));
        s.accept(&[Job::Speech]);
        assert_eq!(s.confirmed.get(Job::Speech).unwrap().place, Place::Cuda);
        assert_eq!(s.confirmed.get(Job::Ocr).unwrap().place, Place::DirectMl);
    }

    #[test]
    fn the_user_overrides_any_pick() {
        let mut s = State::new(pc());
        let cpu = options(Job::Speech, &s.probe)
            .into_iter()
            .find(|o| o.place == Place::Cpu && o.model == "whisper-small" && o.variant == "int8")
            .unwrap();
        let p = s.choose(Job::Speech, &cpu.id()).unwrap();
        assert!(p.by_user);
        assert_eq!(p.why, "твій вибір");
        assert!(s.choose(Job::Speech, "nonsense").is_err());
        assert_eq!(s.runs().iter().find(|(j, _)| *j == place::SPEECH).unwrap().1.place, Place::Cpu);
        // other jobs are still as before the check
        assert_eq!(s.runs().iter().find(|(j, _)| *j == place::OCR).unwrap().1.place, Place::Auto);
        let draft = options(Job::Dictation, &s.probe).into_iter().nth(1).unwrap();
        s.choose(Job::Dictation, &draft.id()).unwrap();
        assert_eq!(s.setting(Job::Dictation, "draft_every"), Some(1.5));
    }

    #[test]
    fn new_hardware_is_noticed_and_the_old_choice_stays() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = State::new(pc());
        s.tested(pc(), measured(None));
        s.accept(&[]);
        s.save(dir.path()).unwrap();
        let mut new = pc();
        new.gpus[0] = Gpu {
            name: "NVIDIA GeForce RTX 3060".into(),
            vendor: Vendor::Nvidia,
            vram_mb: 12288,
            compute: Some((8, 6)),
            driver: None,
        };
        let st = Status::of(dir.path(), new.clone());
        assert!(st.hardware_changed && st.needs_test());
        assert_eq!(st.state.confirmed, s.confirmed);
        let j = st.to_json(&new);
        assert_eq!(j["hardware_changed"], true);
        assert!(j["device"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().contains("3060")));
        assert!(j["device_then"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().contains("1070")));
    }
}
