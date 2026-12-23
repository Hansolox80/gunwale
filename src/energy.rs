//! Energy Saver mode & power-status policy.
//!
//! Pure policy logic — no OS or web-engine calls — so every rule (desktop vs.
//! laptop modes, battery threshold, background tab sleep capping) and the
//! reading of what each system reports are tested deterministically.
//!
//! What the system does not know counts as "plugged in": an unknown state must
//! never turn Energy Saver on.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Battery percentage threshold for [`EnergySaverMode::Below20`].
pub const LOW_BATTERY_THRESHOLD_PERCENT: u8 = 20;

/// Maximum background tab inactivity threshold (minutes) when Energy Saver is
/// active and the user already has Memory Saver enabled.
pub const ACTIVE_SLEEP_CAP_WITH_MEMORY_SAVER_MINS: u64 = 5;

/// Background tab inactivity threshold (minutes) when Energy Saver is active
/// and the user has Memory Saver disabled.
pub const ACTIVE_SLEEP_FALLBACK_MINS: u64 = 10;

/// User-selected Energy Saver activation policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum EnergySaverMode {
    #[default]
    Off,
    Below20,
    OnBattery,
    Always,
}

impl EnergySaverMode {
    /// Whether the mode depends on the battery, and so on what the system reports.
    pub fn follows_battery(self) -> bool {
        matches!(self, Self::Below20 | Self::OnBattery)
    }
}

/// Snapshot of the host device's power / battery state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PowerStatus {
    pub has_battery: bool,
    /// Known to be running on the battery, with no charger connected.
    pub on_battery: bool,
    pub battery_percent: Option<u8>,
}

impl PowerStatus {
    /// Windows: the fields of `SYSTEM_POWER_STATUS`.
    pub fn from_windows(ac_line_status: u8, battery_flag: u8, life_percent: u8) -> Self {
        const NO_BATTERY: u8 = 128;
        const UNKNOWN: u8 = 255;
        if battery_flag == UNKNOWN || battery_flag & NO_BATTERY != 0 {
            return Self::default();
        }
        Self {
            has_battery: true,
            on_battery: ac_line_status == 0,
            battery_percent: Some(life_percent).filter(|&p| p <= 100),
        }
    }

    /// Linux: the folder `/sys/class/power_supply`.
    ///
    /// A connected charger wins over a battery that says "Discharging": it does so for a while
    /// after the charger is plugged in, and when the charger is weaker than what the computer uses.
    pub fn from_sysfs(dir: &Path) -> Self {
        let Ok(entries) = fs::read_dir(dir) else { return Self::default() };
        let (mut batteries, mut discharging) = (Vec::new(), false);
        let (mut charger_seen, mut plugged) = (false, false);
        for entry in entries.flatten() {
            let path = entry.path();
            let read = |name: &str| fs::read_to_string(path.join(name)).map(|s| s.trim().to_string()).ok();
            let number = |name: &str| read(name).and_then(|s| s.parse::<u64>().ok());
            // The battery of a mouse, a keyboard or a phone says nothing about this computer.
            if read("scope").is_some_and(|s| s.eq_ignore_ascii_case("Device")) {
                continue;
            }
            match read("type").as_deref() {
                Some("Mains") => {
                    charger_seen = true;
                    plugged |= number("online") == Some(1);
                }
                // USB-C chargers. The port is listed without a charger too.
                Some("USB") => plugged |= number("online").is_some_and(|v| v > 0),
                Some("Battery") => {
                    if number("present") == Some(0) {
                        continue;
                    }
                    discharging |= read("status").is_some_and(|s| s.eq_ignore_ascii_case("Discharging"));
                    let size = number("energy_full").or_else(|| number("charge_full")).filter(|&v| v > 0);
                    batteries.push((number("capacity").filter(|&v| v <= 100), size));
                }
                _ => {}
            }
        }
        if batteries.is_empty() {
            return Self::default();
        }
        Self {
            has_battery: true,
            on_battery: !plugged && (discharging || charger_seen),
            battery_percent: total_percent(&batteries),
        }
    }

    /// macOS: the output of `pmset -g batt`.
    pub fn from_pmset(text: &str) -> Self {
        let Some(battery) = text.lines().find(|l| l.contains("InternalBattery") && !l.contains("present: false")) else {
            return Self::default();
        };
        let percent = battery.split_once('%').and_then(|(before, _)| {
            before.rsplit(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse::<u8>().ok())
        });
        Self {
            has_battery: true,
            on_battery: text.contains("'Battery Power'"),
            battery_percent: percent.filter(|&p| p <= 100),
        }
    }
}

/// Charge of all batteries together, from `(percent, size)`: laptops can have two.
fn total_percent(batteries: &[(Option<u64>, Option<u64>)]) -> Option<u8> {
    let known: Vec<(u64, Option<u64>)> = batteries.iter().filter_map(|&(p, size)| Some((p?, size))).collect();
    // Without the size of every battery they all count the same.
    let sized = known.iter().all(|(_, size)| size.is_some());
    let weight = |size: Option<u64>| u128::from(if sized { size.unwrap_or(1) } else { 1 });
    let total: u128 = known.iter().map(|&(_, size)| weight(size)).sum();
    let charge: u128 = known.iter().map(|&(p, size)| u128::from(p) * weight(size)).sum();
    charge.checked_div(total).and_then(|p| u8::try_from(p).ok())
}

/// Persisted Energy Saver settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EnergySaverConfig {
    pub mode: EnergySaverMode,
    pub show_toolbar_indicator: bool,
}

impl Default for EnergySaverConfig {
    fn default() -> Self {
        Self { mode: EnergySaverMode::Off, show_toolbar_indicator: true }
    }
}

/// Whether Energy Saver is currently active for `mode` given `status`.
///
/// On desktop machines without a battery (`!status.has_battery`), battery-based
/// modes (`Below20` and `OnBattery`) evaluate to `false`, while `Always` stays
/// `true`.
pub fn is_active(mode: EnergySaverMode, status: PowerStatus) -> bool {
    match mode {
        EnergySaverMode::Off => false,
        EnergySaverMode::Always => true,
        EnergySaverMode::OnBattery => status.has_battery && status.on_battery,
        EnergySaverMode::Below20 => {
            status.has_battery
                && status.on_battery
                && status.battery_percent.is_some_and(|pct| pct <= LOW_BATTERY_THRESHOLD_PERCENT)
        }
    }
}

/// Modes that make sense to expose in Settings for the current hardware.
pub fn available_modes(has_battery: bool) -> &'static [EnergySaverMode] {
    if has_battery {
        &[EnergySaverMode::Off, EnergySaverMode::Below20, EnergySaverMode::OnBattery, EnergySaverMode::Always]
    } else {
        &[EnergySaverMode::Off, EnergySaverMode::Always]
    }
}

/// Compute the effective background tab sleep threshold in minutes.
///
/// When Energy Saver is inactive, returns `user_minutes` unchanged.
/// When active, caps the threshold at 5 minutes if Memory Saver is enabled
/// (`Some(user_minutes)`), or enforces 10 minutes otherwise (`None`).
pub fn effective_sleep_minutes(user_minutes: Option<u64>, active: bool) -> Option<u64> {
    if !active {
        return user_minutes;
    }
    match user_minutes {
        Some(m) => Some(m.min(ACTIVE_SLEEP_CAP_WITH_MEMORY_SAVER_MINS)),
        None => Some(ACTIVE_SLEEP_FALLBACK_MINS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_serde() {
        let cfg = EnergySaverConfig::default();
        assert_eq!(cfg.mode, EnergySaverMode::Off);
        assert!(cfg.show_toolbar_indicator);

        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"mode\":\"off\""));
        assert!(json.contains("\"showToolbarIndicator\":true"));

        let parsed: EnergySaverConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, cfg);

        let below: EnergySaverMode = serde_json::from_str("\"below20\"").unwrap();
        assert_eq!(below, EnergySaverMode::Below20);
        let on_bat: EnergySaverMode = serde_json::from_str("\"onBattery\"").unwrap();
        assert_eq!(on_bat, EnergySaverMode::OnBattery);

        let status = PowerStatus { has_battery: true, on_battery: true, battery_percent: Some(18) };
        let status_json = serde_json::to_string(&status).unwrap();
        assert!(status_json.contains("\"hasBattery\":true"));
        assert!(status_json.contains("\"onBattery\":true"));
        assert!(status_json.contains("\"batteryPercent\":18"));
        assert_eq!(serde_json::from_str::<PowerStatus>(&status_json).unwrap(), status);
    }

    #[test]
    fn desktop_without_battery_evaluation() {
        let desktop = PowerStatus { has_battery: false, on_battery: false, battery_percent: None };
        assert!(!is_active(EnergySaverMode::Off, desktop));
        assert!(!is_active(EnergySaverMode::Below20, desktop));
        assert!(!is_active(EnergySaverMode::OnBattery, desktop));
        assert!(is_active(EnergySaverMode::Always, desktop));

        // Even if noisy OS data reports on_battery=true with has_battery=false,
        // battery modes stay inactive.
        let weird_desktop = PowerStatus { has_battery: false, on_battery: true, battery_percent: Some(10) };
        assert!(!is_active(EnergySaverMode::Below20, weird_desktop));
        assert!(!is_active(EnergySaverMode::OnBattery, weird_desktop));
        assert!(is_active(EnergySaverMode::Always, weird_desktop));
    }

    #[test]
    fn laptop_battery_evaluation() {
        let plugged_low = PowerStatus { has_battery: true, on_battery: false, battery_percent: Some(15) };
        assert!(!is_active(EnergySaverMode::Off, plugged_low));
        assert!(!is_active(EnergySaverMode::Below20, plugged_low));
        assert!(!is_active(EnergySaverMode::OnBattery, plugged_low));
        assert!(is_active(EnergySaverMode::Always, plugged_low));

        let battery_50 = PowerStatus { has_battery: true, on_battery: true, battery_percent: Some(50) };
        assert!(!is_active(EnergySaverMode::Off, battery_50));
        assert!(!is_active(EnergySaverMode::Below20, battery_50));
        assert!(is_active(EnergySaverMode::OnBattery, battery_50));
        assert!(is_active(EnergySaverMode::Always, battery_50));

        let battery_21 = PowerStatus { has_battery: true, on_battery: true, battery_percent: Some(21) };
        assert!(!is_active(EnergySaverMode::Below20, battery_21));

        let battery_20 = PowerStatus { has_battery: true, on_battery: true, battery_percent: Some(20) };
        assert!(is_active(EnergySaverMode::Below20, battery_20));
        assert!(is_active(EnergySaverMode::OnBattery, battery_20));

        let battery_unknown_pct = PowerStatus { has_battery: true, on_battery: true, battery_percent: None };
        assert!(!is_active(EnergySaverMode::Below20, battery_unknown_pct));
        assert!(is_active(EnergySaverMode::OnBattery, battery_unknown_pct));
    }

    #[test]
    fn available_modes_depend_on_battery_presence() {
        assert_eq!(available_modes(false), &[EnergySaverMode::Off, EnergySaverMode::Always]);
        assert_eq!(
            available_modes(true),
            &[EnergySaverMode::Off, EnergySaverMode::Below20, EnergySaverMode::OnBattery, EnergySaverMode::Always]
        );
    }

    #[test]
    fn effective_sleep_minutes_caps_when_active() {
        assert_eq!(effective_sleep_minutes(None, false), None);
        assert_eq!(effective_sleep_minutes(Some(15), false), Some(15));
        assert_eq!(effective_sleep_minutes(Some(60), false), Some(60));

        assert_eq!(effective_sleep_minutes(None, true), Some(10));
        assert_eq!(effective_sleep_minutes(Some(30), true), Some(5));
        assert_eq!(effective_sleep_minutes(Some(15), true), Some(5));
        assert_eq!(effective_sleep_minutes(Some(5), true), Some(5));
        assert_eq!(effective_sleep_minutes(Some(3), true), Some(3));
    }

    fn status(has_battery: bool, on_battery: bool, battery_percent: Option<u8>) -> PowerStatus {
        PowerStatus { has_battery, on_battery, battery_percent }
    }

    /// Every mode with every state: battery or not, charger or not, any charge, unknown charge.
    #[test]
    fn the_whole_activation_matrix() {
        for has_battery in [false, true] {
            for on_battery in [false, true] {
                for pct in (0..=100).map(Some).chain([None]) {
                    let s = status(has_battery, on_battery, pct);
                    let unplugged = has_battery && on_battery;
                    assert!(!is_active(EnergySaverMode::Off, s), "{s:?}");
                    assert!(is_active(EnergySaverMode::Always, s), "{s:?}");
                    assert_eq!(is_active(EnergySaverMode::OnBattery, s), unplugged, "{s:?}");
                    let low = pct.is_some_and(|p| p <= 20);
                    assert_eq!(is_active(EnergySaverMode::Below20, s), unplugged && low, "{s:?}");
                }
            }
        }
    }

    #[test]
    fn windows_readings() {
        // Laptop: plugged in, unplugged, charging (flag 8), critical (flag 4).
        assert_eq!(PowerStatus::from_windows(1, 8, 15), status(true, false, Some(15)));
        assert_eq!(PowerStatus::from_windows(0, 1, 80), status(true, true, Some(80)));
        assert_eq!(PowerStatus::from_windows(0, 4, 3), status(true, true, Some(3)));
        // Between "low" and "high" the flag is 0, and there is a battery.
        assert_eq!(PowerStatus::from_windows(0, 0, 50), status(true, true, Some(50)));
        // Nobody knows whether the charger is connected.
        assert_eq!(PowerStatus::from_windows(255, 1, 10), status(true, false, Some(10)));
        assert_eq!(PowerStatus::from_windows(0, 1, 255), status(true, true, None));
        // Desktops, and everything unknown.
        assert_eq!(PowerStatus::from_windows(1, 128, 255), PowerStatus::default());
        assert_eq!(PowerStatus::from_windows(0, 128, 0), PowerStatus::default());
        assert_eq!(PowerStatus::from_windows(255, 255, 255), PowerStatus::default());
    }

    #[test]
    fn sysfs_readings() {
        let read = |supplies: &[(&str, &[(&str, &str)])]| {
            let dir = tempfile::tempdir().unwrap();
            for (name, files) in supplies {
                fs::create_dir(dir.path().join(name)).unwrap();
                for (file, text) in *files {
                    fs::write(dir.path().join(name).join(file), format!("{text}\n")).unwrap();
                }
            }
            PowerStatus::from_sysfs(dir.path())
        };
        let ac = |online| ("AC", if online { &[("type", "Mains"), ("online", "1")] } else { &[("type", "Mains"), ("online", "0")] } as &[_]);
        let low: (&str, &[(&str, &str)]) = ("BAT0", &[("type", "Battery"), ("status", "Discharging"), ("capacity", "15")]);

        assert_eq!(PowerStatus::from_sysfs(Path::new("/nothing/here")), PowerStatus::default());
        assert_eq!(read(&[]), PowerStatus::default());
        assert_eq!(read(&[ac(true)]), PowerStatus::default(), "a desktop");
        assert_eq!(read(&[ac(false)]), PowerStatus::default());
        assert_eq!(read(&[ac(false), low]), status(true, true, Some(15)));
        assert_eq!(read(&[ac(true), low]), status(true, false, Some(15)), "the charger wins over the battery's word");
        assert_eq!(read(&[low]), status(true, true, Some(15)));
        assert_eq!(read(&[("BAT0", &[("type", "Battery"), ("status", "Charging"), ("capacity", "15")])]), status(true, false, Some(15)));
        assert_eq!(read(&[("BAT0", &[("type", "Battery"), ("status", "Unknown")])]), status(true, false, None));
        // USB-C charger, connected and not.
        assert_eq!(read(&[("ucsi", &[("type", "USB"), ("online", "1")]), low]), status(true, false, Some(15)));
        assert_eq!(read(&[("ucsi", &[("type", "USB"), ("online", "0")]), low]), status(true, true, Some(15)));
        // A mouse is not a laptop.
        let mouse: (&str, &[(&str, &str)]) =
            ("hidpp_battery_0", &[("type", "Battery"), ("scope", "Device"), ("status", "Discharging"), ("capacity", "5")]);
        assert_eq!(read(&[ac(true), mouse]), PowerStatus::default());
        assert_eq!(read(&[mouse, ac(false), low]), status(true, true, Some(15)));
        // Two batteries: one empty, the other (three times as big) full.
        let two: &[(&str, &[(&str, &str)])] = &[
            ("BAT0", &[("type", "Battery"), ("status", "Not charging"), ("capacity", "0"), ("energy_full", "10")]),
            ("BAT1", &[("type", "Battery"), ("status", "Discharging"), ("capacity", "100"), ("energy_full", "30")]),
        ];
        assert_eq!(read(two), status(true, true, Some(75)));
    }

    #[test]
    fn pmset_readings() {
        let ac = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=4653155)\t15%; charging; 1:02 remaining present: true\n";
        assert_eq!(PowerStatus::from_pmset(ac), status(true, false, Some(15)));
        let battery = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=4653155)\t100%; discharging; (no estimate) present: true\n";
        assert_eq!(PowerStatus::from_pmset(battery), status(true, true, Some(100)));
        assert_eq!(PowerStatus::from_pmset("Now drawing from 'AC Power'\n"), PowerStatus::default(), "a Mac mini");
        assert_eq!(PowerStatus::from_pmset(""), PowerStatus::default());
    }
}
