//! Energy Saver mode & power-status policy.
//!
//! Pure policy logic — no OS or web-engine calls — so every rule (desktop vs.
//! laptop modes, battery threshold, background tab sleep capping) is tested
//! deterministically.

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

/// Snapshot of the host device's power / battery state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PowerStatus {
    pub has_battery: bool,
    pub on_battery: bool,
    pub battery_percent: Option<u8>,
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
}
