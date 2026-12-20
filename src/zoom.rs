//! Page zoom levels (Ctrl+Plus / Ctrl+Minus / Ctrl+0 / Ctrl+Scroll).
//!
//! Zoom is remembered per site (host) in the database; a level of 100% is
//! never stored. Pure logic, unit-tested.

/// The steps users move through, like other browsers.
pub const LEVELS: [f64; 12] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5];
pub const MIN: f64 = 0.5;
pub const MAX: f64 = 2.5;

/// Clamp any value (from storage or the engine) into the supported range.
pub fn clamp(level: f64) -> f64 {
    if level.is_finite() { level.clamp(MIN, MAX) } else { 1.0 }
}

/// Next level up (`step > 0`) or down (`step < 0`) from `current`.
pub fn step(current: f64, step: i8) -> f64 {
    let current = clamp(current);
    if step > 0 {
        LEVELS.iter().copied().find(|&l| l > current + 0.001).unwrap_or(MAX)
    } else if step < 0 {
        LEVELS.iter().rev().copied().find(|&l| l < current - 0.001).unwrap_or(MIN)
    } else {
        current
    }
}

/// True when the level is (practically) 100%.
pub fn is_default(level: f64) -> bool {
    (level - 1.0).abs() < 0.005
}

/// Level as a whole percentage for the badge.
pub fn percent(level: f64) -> u32 {
    (clamp(level) * 100.0).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_walk_the_table_and_stop_at_the_ends() {
        assert_eq!(step(1.0, 1), 1.1);
        assert_eq!(step(1.0, -1), 0.9);
        assert_eq!(step(2.5, 1), 2.5);
        assert_eq!(step(0.5, -1), 0.5);
        // Off-table values (e.g. from WebView2's own Ctrl+Scroll) snap to the next step.
        assert_eq!(step(1.03, 1), 1.1);
        assert_eq!(step(1.03, -1), 1.0);
    }

    #[test]
    fn clamping_and_percentages() {
        assert_eq!(clamp(9.0), 2.5);
        assert_eq!(clamp(0.1), 0.5);
        assert_eq!(clamp(f64::NAN), 1.0);
        assert_eq!(percent(0.67), 67);
        assert_eq!(percent(1.25), 125);
        assert!(is_default(1.0));
        assert!(!is_default(1.1));
    }
}
