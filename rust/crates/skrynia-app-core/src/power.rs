//! Whether the device runs on battery, and whether the background work may run then. By default the
//! heavy background work (reading files, text on pictures, faces, speech in videos, playback copies) runs
//! only while the device is plugged in; a setting lets it run on battery too. Stories and voice notes are
//! the exception: they are light and the user waits for them, so they run always, on battery too.

use rusqlite::{Connection, OptionalExtension};

use serde_json::{json, Value};
use skrynia_store::Priority;

use crate::{err, Core, Res};

/// The `meta` key of the setting «працювати й від батареї» ('1' = yes).
pub const ON_BATTERY_KEY: &str = "work_on_battery";

/// The power the device runs on now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Power {
    Mains,
    Battery,
    /// Could not tell (a desktop with no battery reports mains): treated as plugged in.
    Unknown,
}

/// Ask the system.
pub fn now() -> Power {
    imp::now()
}

/// Whether heavy work may run with this power and this setting.
pub fn heavy_allowed(power: Power, on_battery: bool) -> bool {
    power != Power::Battery || on_battery
}

/// The setting: may the heavy work run on battery (no by default).
pub fn on_battery(con: &Connection) -> bool {
    con.query_row(
        "SELECT value FROM meta WHERE key=?",
        [ON_BATTERY_KEY],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()
    .ok()
    .flatten()
    .flatten()
    .is_some_and(|v| v == "1")
}

/// Change the setting (the user's choice in the window).
pub fn set_on_battery(con: &Connection, yes: bool) -> Res<()> {
    con.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES(?, ?)",
        [ON_BATTERY_KEY, if yes { "1" } else { "0" }],
    )
    .map_err(err)?;
    Ok(())
}

/// For the window: the power now and the setting.
pub fn state(core: &Core) -> Res<Value> {
    let yes = on_battery(&core.reader()?);
    let p = now();
    Ok(json!({"on_battery": yes, "battery": p == Power::Battery, "heavy": heavy_allowed(p, yes)}))
}

/// The user turned the setting on or off.
pub fn set(core: &Core, yes: bool) -> Res<Value> {
    core.writer()
        .submit(Priority::User, move |con| {
            con.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES(?, ?)",
                [ON_BATTERY_KEY, if yes { "1" } else { "0" }],
            )?;
            Ok(())
        })
        .wait()
        .map_err(err)?;
    state(core)
}

#[cfg(windows)]
mod imp {
    use super::Power;

    #[repr(C)]
    #[derive(Default)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
    }

    pub fn now() -> Power {
        let mut s = SystemPowerStatus::default();
        // SAFETY: the struct has the layout of SYSTEM_POWER_STATUS and lives through the call.
        if unsafe { GetSystemPowerStatus(&mut s) } == 0 {
            return Power::Unknown;
        }
        match s.ac_line_status {
            0 => Power::Battery,
            1 => Power::Mains,
            _ => Power::Unknown,
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Power;

    pub fn now() -> Power {
        let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") else {
            return Power::Unknown;
        };
        let mut battery = false;
        for e in dir.flatten() {
            let p = e.path();
            let kind = std::fs::read_to_string(p.join("type")).unwrap_or_default();
            match kind.trim() {
                "Mains" | "USB" => {
                    if std::fs::read_to_string(p.join("online")).is_ok_and(|v| v.trim() == "1") {
                        return Power::Mains;
                    }
                }
                "Battery" => battery = true,
                _ => {}
            }
        }
        if battery {
            Power::Battery
        } else {
            Power::Unknown
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::Power;

    pub fn now() -> Power {
        Power::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heavy_work_waits_for_the_plug_unless_allowed() {
        assert!(heavy_allowed(Power::Mains, false));
        assert!(heavy_allowed(Power::Unknown, false));
        assert!(!heavy_allowed(Power::Battery, false));
        assert!(heavy_allowed(Power::Battery, true));
        let _ = now();
    }

    #[test]
    fn the_setting_is_off_until_turned_on() {
        let con = Connection::open_in_memory().unwrap();
        con.execute_batch("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();
        assert!(!on_battery(&con));
        set_on_battery(&con, true).unwrap();
        assert!(on_battery(&con));
        set_on_battery(&con, false).unwrap();
        assert!(!on_battery(&con));
    }
}
