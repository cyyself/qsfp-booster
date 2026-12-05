//! Fan control from the hottest module.
//!
//! In auto mode the fan follows the hottest module that reports a
//! temperature:
//! * off while every module is cooler than `start_c - hysteresis_c` (and has
//!   been for `off_delay_s`), and with no module that reports a temperature;
//! * from `start_c` up, `min_duty` rising linearly to 100 % at `full_c`;
//! * full speed when a module comes within `warn_margin_c` of its own high
//!   temperature warning threshold, or flags a high temperature itself;
//! * at least `failsafe_duty` while a module that should report a
//!   temperature cannot be read.
//!
//! The last two hold in manual mode too: a fixed duty (or "off") never
//! overrides them.
//!
//! The temperature is smoothed (fast when it rises, slow when it falls) and
//! the duty rises at most 10 %/s and falls at most 2 %/s, so the fan does not
//! hunt. Each start runs the fan at full speed for `kick_ms` to get it
//! turning; with the tachometer, a fan driven at least at `min_duty` that
//! stays at 0 rpm is reported as stalled and kicked again every 15 s.

use serde::{Deserialize, Serialize};

use crate::port::ThermalInput;

/// Duty rise per second in auto mode.
const RISE_PER_S: f32 = 10.0;
/// Duty fall per second in auto mode.
const FALL_PER_S: f32 = 2.0;
/// Temperature smoothing per second, rising and falling.
const SMOOTH_UP_PER_S: f32 = 0.6;
const SMOOTH_DOWN_PER_S: f32 = 0.15;
/// 0 rpm for this long while driven: stalled.
const STALL_AFTER_MS: u64 = 5_000;
/// A stalled fan is kicked again this often.
const STALL_RETRY_MS: u64 = 15_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FanMode {
    #[default]
    Auto,
    Manual,
}

/// The fan settings (stored on the board). The temperatures are f64: the
/// Xtensa LLVM backend cannot compile serde_json's f32 parser.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FanConfig {
    pub mode: FanMode,
    /// The duty in manual mode, % (0: off).
    pub manual_duty: u8,
    /// The fan starts (at `min_duty`) at this module temperature.
    pub start_c: f64,
    /// Full speed at this module temperature.
    pub full_c: f64,
    /// The fan stops this far below `start_c`.
    pub hysteresis_c: f64,
    /// The lowest duty while running, %.
    pub min_duty: u8,
    /// The least duty while a module cannot be read, %.
    pub failsafe_duty: u8,
    /// Full speed this close to a module's own high temperature warning.
    pub warn_margin_c: f64,
    /// Running time below the stop temperature before the fan stops, s.
    pub off_delay_s: u32,
    /// Full speed for this long at each start, ms (0: no kick).
    pub kick_ms: u32,
    /// Tachometer pulses per revolution (2 for PC fans).
    pub pulses_per_rev: u8,
    /// Report a fan at 0 rpm and kick it again.
    pub stall_detect: bool,
}

impl Default for FanConfig {
    fn default() -> Self {
        FanConfig {
            mode: FanMode::Auto,
            manual_duty: 50,
            start_c: 40.0,
            full_c: 60.0,
            hysteresis_c: 3.0,
            min_duty: 25,
            failsafe_duty: 70,
            warn_margin_c: 3.0,
            off_delay_s: 60,
            kick_ms: 1500,
            pulses_per_rev: 2,
            stall_detect: true,
        }
    }
}

impl FanConfig {
    /// Check the settings; the reason when they do not make sense.
    pub fn validate(&self) -> Result<(), String> {
        let temp_ok = |t: f64| (0.0..=100.0).contains(&t);
        if !temp_ok(self.start_c) || !temp_ok(self.full_c) {
            return Err("temperatures must be within 0-100 C".into());
        }
        if self.full_c < self.start_c + 2.0 {
            return Err("the full speed temperature must be at least 2 C above the start temperature".into());
        }
        if !(0.0..=20.0).contains(&self.hysteresis_c) {
            return Err("hysteresis must be within 0-20 C".into());
        }
        if !(0.0..=20.0).contains(&self.warn_margin_c) {
            return Err("the warning margin must be within 0-20 C".into());
        }
        if self.manual_duty > 100 || self.min_duty > 100 || self.failsafe_duty > 100 {
            return Err("duties are 0-100 %".into());
        }
        if self.min_duty == 0 {
            return Err("the minimum duty must be at least 1 %".into());
        }
        if self.off_delay_s > 3600 || self.kick_ms > 10_000 {
            return Err("off delay at most 3600 s, kick at most 10000 ms".into());
        }
        if !(1..=8).contains(&self.pulses_per_rev) {
            return Err("pulses per revolution must be 1-8".into());
        }
        Ok(())
    }
}

/// Why the fan runs as it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FanReason {
    /// Auto mode, no module reports a temperature.
    NoModules,
    /// Auto mode, the hottest module is cool.
    Cool,
    /// Auto mode, following the curve.
    Curve,
    /// Auto mode, cooled below the stop temperature, waiting for the off delay.
    OffDelay,
    /// A module is near or over its own warning threshold.
    Hot,
    /// A module cannot be read.
    Failsafe,
    Manual,
    /// Full speed to start the fan.
    Kick,
    /// No 12 V input: the fan has no power.
    NoPower,
}

impl FanReason {
    pub fn label(self) -> &'static str {
        match self {
            FanReason::NoModules => "no module reports a temperature",
            FanReason::Cool => "modules are cool",
            FanReason::Curve => "following the hottest module",
            FanReason::OffDelay => "cooling down before stopping",
            FanReason::Hot => "a module is near its temperature warning",
            FanReason::Failsafe => "a module cannot be read",
            FanReason::Manual => "manual",
            FanReason::Kick => "starting",
            FanReason::NoPower => "no 12 V input",
        }
    }
}

/// What the controller decided.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FanOutput {
    /// The fan's 12 V is switched on.
    pub power: bool,
    /// The PWM duty the fan sees, %.
    pub duty: u8,
    /// Where the duty is heading, %.
    pub target: u8,
    pub reason: FanReason,
    /// The hottest module and its (unsmoothed) temperature.
    pub hottest_port: Option<usize>,
    pub hottest_c: Option<f32>,
    /// The smoothed temperature the curve uses.
    pub control_c: Option<f32>,
    pub stalled: bool,
}

#[derive(Debug, Default)]
pub struct FanController {
    running: bool,
    duty: f32,
    smoothed: Option<f32>,
    last_ms: Option<u64>,
    kick_until: u64,
    below_since: Option<u64>,
    zero_rpm_since: Option<u64>,
    last_kick: u64,
    stalled: bool,
}

/// The duty of the curve at `t` (min_duty at start_c, 100 at full_c).
fn curve(cfg: &FanConfig, t: f32) -> f32 {
    let min = f32::from(cfg.min_duty);
    let (start, full) = (cfg.start_c as f32, cfg.full_c as f32);
    let x = ((t - start) / (full - start)).clamp(0.0, 1.0);
    min + (100.0 - min) * x
}

impl FanController {
    pub fn new() -> FanController {
        FanController::default()
    }

    /// The fan has no power (no 12 V): off, and start afresh later.
    pub fn no_power(&mut self, now: u64) -> FanOutput {
        *self = FanController { last_ms: Some(now), ..FanController::default() };
        FanOutput {
            power: false,
            duty: 0,
            target: 0,
            reason: FanReason::NoPower,
            hottest_port: None,
            hottest_c: None,
            control_c: None,
            stalled: false,
        }
    }

    /// One control step, about once a second. `rpm`: the measured speed (None
    /// if there is no tachometer reading).
    pub fn step(&mut self, cfg: &FanConfig, now: u64, sources: &[ThermalInput], rpm: Option<u32>) -> FanOutput {
        let (start_c, hysteresis_c, warn_margin_c) = (cfg.start_c as f32, cfg.hysteresis_c as f32, cfg.warn_margin_c as f32);
        let dt = match self.last_ms {
            Some(last) => (now.saturating_sub(last) as f32 / 1000.0).clamp(0.0, 5.0),
            None => 1.0,
        };
        self.last_ms = Some(now);

        let hottest = sources
            .iter()
            .filter_map(|s| s.temperature_c.map(|t| (s.port, t)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        self.smoothed = match (hottest, self.smoothed) {
            (None, _) => None,
            (Some((_, t)), None) => Some(t),
            (Some((_, t)), Some(s)) => {
                let rate = if t > s { SMOOTH_UP_PER_S } else { SMOOTH_DOWN_PER_S };
                Some(s + (t - s) * (rate * dt).min(1.0))
            }
        };

        let hot = sources.iter().any(|s| {
            s.over_temperature
                || matches!((s.temperature_c, s.high_warn_c), (Some(t), Some(w)) if t >= w - warn_margin_c)
        });
        let unknown = sources.iter().any(|s| s.unknown);

        // the duty the mode asks for, and whether it may jump there at once
        let (mode_target, mode_reason, mode_jump) = match cfg.mode {
            FanMode::Manual => (f32::from(cfg.manual_duty.min(100)), FanReason::Manual, true),
            FanMode::Auto => {
                let (duty, reason) = match self.smoothed {
                    None => (0.0, FanReason::NoModules),
                    Some(t) if t >= start_c => {
                        self.below_since = None;
                        (curve(cfg, t), FanReason::Curve)
                    }
                    Some(t) if t < start_c - hysteresis_c => {
                        if self.running {
                            let since = *self.below_since.get_or_insert(now);
                            if now.saturating_sub(since) >= u64::from(cfg.off_delay_s) * 1000 {
                                (0.0, FanReason::Cool)
                            } else {
                                (f32::from(cfg.min_duty), FanReason::OffDelay)
                            }
                        } else {
                            (0.0, FanReason::Cool)
                        }
                    }
                    // within the hysteresis band: keep running or keep off
                    Some(_) => {
                        self.below_since = None;
                        if self.running {
                            (f32::from(cfg.min_duty), FanReason::Curve)
                        } else {
                            (0.0, FanReason::Cool)
                        }
                    }
                };
                (duty, reason, false)
            }
        };
        // the protections hold in every mode: full speed near a module's
        // warning, at least the failsafe duty while a module cannot be read;
        // `floor` is enforced on the applied duty, after the rate limit
        let floor = if hot {
            100.0
        } else if unknown {
            f32::from(cfg.failsafe_duty)
        } else {
            0.0
        };
        let (target, reason, jump) = if hot {
            (100.0, FanReason::Hot, true)
        } else if mode_target < floor {
            (floor, FanReason::Failsafe, true)
        } else {
            (mode_target, mode_reason, mode_jump)
        };
        if target <= 0.0 {
            self.running = false;
            self.duty = 0.0;
            self.kick_until = 0;
            self.below_since = None;
            self.zero_rpm_since = None;
            self.stalled = false;
        } else if !self.running {
            self.running = true;
            self.duty = target;
            self.kick_until = now + u64::from(cfg.kick_ms);
            self.last_kick = now;
        } else if jump {
            self.duty = target;
        } else if target > self.duty {
            self.duty = (self.duty + RISE_PER_S * dt).min(target);
        } else {
            self.duty = (self.duty - FALL_PER_S * dt).max(target);
        }
        if self.running {
            self.duty = self.duty.max(floor);
        }

        // stall: driven at least at the minimum running duty, not kicking,
        // and the tachometer reads 0
        let stall_min = f32::from(cfg.min_duty.max(1));
        if self.running && cfg.stall_detect && now >= self.kick_until && self.duty >= stall_min {
            match rpm {
                Some(0) => {
                    let since = *self.zero_rpm_since.get_or_insert(now);
                    if now.saturating_sub(since) >= STALL_AFTER_MS {
                        self.stalled = true;
                        if now.saturating_sub(self.last_kick) >= STALL_RETRY_MS {
                            self.kick_until = now + u64::from(cfg.kick_ms.max(2000));
                            self.last_kick = now;
                        }
                    }
                }
                Some(_) => {
                    self.zero_rpm_since = None;
                    self.stalled = false;
                }
                None => {}
            }
        } else if rpm.is_some_and(|r| r > 0) || !self.running {
            self.zero_rpm_since = None;
            self.stalled = false;
        }

        let kicking = self.running && now < self.kick_until;
        let duty = if kicking { 100 } else { self.duty.round().clamp(0.0, 100.0) as u8 };
        FanOutput {
            power: self.running,
            duty,
            target: target.round().clamp(0.0, 100.0) as u8,
            reason: if kicking { FanReason::Kick } else { reason },
            hottest_port: hottest.map(|h| h.0),
            hottest_c: hottest.map(|h| h.1),
            control_c: self.smoothed,
            stalled: self.stalled,
        }
    }
}

/// The fan for the console and the web interface.
#[derive(Clone, Debug, Serialize)]
pub struct FanStatus {
    #[serde(flatten)]
    pub output: FanOutput,
    pub rpm: Option<u32>,
    /// A fan hardware problem (no PWM, no tachometer, no power switch).
    pub fault: Option<String>,
    pub config: FanConfig,
}

/// Fan speed from the tachometer: `pulses` counted in `interval_ms`.
pub fn rpm_from_pulses(pulses: u32, interval_ms: u32, pulses_per_rev: u8) -> u32 {
    if interval_ms == 0 || pulses_per_rev == 0 {
        return 0;
    }
    (u64::from(pulses) * 60_000 / (u64::from(interval_ms) * u64::from(pulses_per_rev))) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(port: usize, t: Option<f32>) -> ThermalInput {
        ThermalInput { port, temperature_c: t, high_warn_c: Some(70.0), over_temperature: false, unknown: false }
    }

    /// Run the controller once a second from `from` for `secs` seconds.
    fn run(c: &mut FanController, cfg: &FanConfig, from: u64, secs: u64, s: &[ThermalInput]) -> FanOutput {
        let mut out = None;
        for i in 0..secs {
            out = Some(c.step(cfg, from + i * 1000, s, Some(1500)));
        }
        out.unwrap()
    }

    #[test]
    fn off_without_modules_and_when_cool() {
        let cfg = FanConfig::default();
        let mut c = FanController::new();
        let out = c.step(&cfg, 0, &[], None);
        assert!(!out.power);
        assert_eq!(out.reason, FanReason::NoModules);
        let out = c.step(&cfg, 1000, &[src(2, Some(30.0))], None);
        assert!(!out.power);
        assert_eq!(out.reason, FanReason::Cool);
        assert_eq!(out.hottest_c, Some(30.0));
    }

    #[test]
    fn follows_the_hottest_module_with_kick() {
        let cfg = FanConfig::default();
        let mut c = FanController::new();
        let sources = [src(2, Some(35.0)), src(3, Some(50.0))];
        let out = c.step(&cfg, 0, &sources, Some(0));
        assert!(out.power);
        assert_eq!(out.reason, FanReason::Kick);
        assert_eq!(out.duty, 100);
        assert_eq!(out.hottest_port, Some(3));
        // after the kick: the curve at 50 C: 25 + 75 * 0.5 = 62.5
        let out = run(&mut c, &cfg, 1000, 3, &sources);
        assert_eq!(out.reason, FanReason::Curve);
        assert_eq!(out.target, 63);
        assert_eq!(out.duty, 63);
    }

    #[test]
    fn slew_limited_rise_and_fall() {
        let cfg = FanConfig { kick_ms: 0, ..FanConfig::default() };
        let mut c = FanController::new();
        let out = run(&mut c, &cfg, 0, 30, &[src(2, Some(42.0))]);
        assert_eq!(out.duty, 33); // 25 + 75 * 2 / 20 = 32.5
        // a jump to 58 C: the smoothed temperature and the duty follow within seconds
        let out = c.step(&cfg, 30_000, &[src(2, Some(58.0))], Some(1500));
        assert!(out.duty <= 33 + 10);
        let out = run(&mut c, &cfg, 31_000, 10, &[src(2, Some(58.0))]);
        assert!((92..=93).contains(&out.duty)); // 25 + 75 * 18 / 20 = 92.5
        // cooling to 45 C: the duty falls 2 %/s at most
        let before = out.duty;
        let out = c.step(&cfg, 41_000, &[src(2, Some(45.0))], Some(1500));
        assert!(before - out.duty <= 2);
    }

    #[test]
    fn hysteresis_and_off_delay() {
        let cfg = FanConfig { kick_ms: 0, off_delay_s: 10, ..FanConfig::default() };
        let mut c = FanController::new();
        let out = run(&mut c, &cfg, 0, 5, &[src(2, Some(41.0))]);
        assert!(out.power);
        // 38.5 C: in the band (37-40): keeps running at the minimum
        let out = run(&mut c, &cfg, 5000, 60, &[src(2, Some(38.5))]);
        assert!(out.power);
        assert_eq!(out.duty, cfg.min_duty);
        // 30 C: the smoothed temperature falls below 37, then 10 s of off delay
        let out = run(&mut c, &cfg, 65_000, 5, &[src(2, Some(30.0))]);
        assert!(out.power);
        let out = run(&mut c, &cfg, 70_000, 30, &[src(2, Some(30.0))]);
        assert!(!out.power);
        // and stays off in the band
        let out = run(&mut c, &cfg, 100_000, 60, &[src(2, Some(38.5))]);
        assert!(!out.power);
    }

    #[test]
    fn full_speed_near_module_warning() {
        let cfg = FanConfig { kick_ms: 0, ..FanConfig::default() };
        let mut c = FanController::new();
        run(&mut c, &cfg, 0, 10, &[src(2, Some(45.0))]);
        // a module whose own warning is at 70 C reaches 67.5 C
        let out = c.step(&cfg, 10_000, &[src(2, Some(45.0)), src(3, Some(67.5))], Some(1500));
        assert_eq!((out.duty, out.reason), (100, FanReason::Hot));
        let flagged = ThermalInput { over_temperature: true, ..src(3, Some(40.0)) };
        let out = c.step(&cfg, 11_000, &[flagged], Some(1500));
        assert_eq!(out.reason, FanReason::Hot);
    }

    #[test]
    fn failsafe_for_unreadable_module() {
        let cfg = FanConfig { kick_ms: 0, ..FanConfig::default() };
        let mut c = FanController::new();
        let unknown = ThermalInput { unknown: true, ..src(3, None) };
        let out = c.step(&cfg, 0, &[src(2, Some(30.0)), unknown], Some(1500));
        assert_eq!((out.power, out.duty, out.reason), (true, 70, FanReason::Failsafe));
    }

    #[test]
    fn manual_mode() {
        let mut cfg = FanConfig { mode: FanMode::Manual, manual_duty: 40, kick_ms: 0, ..FanConfig::default() };
        let mut c = FanController::new();
        let out = c.step(&cfg, 0, &[], Some(900));
        assert_eq!((out.power, out.duty, out.reason), (true, 40, FanReason::Manual));
        cfg.manual_duty = 0;
        let out = c.step(&cfg, 1000, &[], Some(0));
        assert!(!out.power);
    }

    #[test]
    fn stall_detection_and_retry() {
        let cfg = FanConfig { mode: FanMode::Manual, manual_duty: 60, kick_ms: 1000, ..FanConfig::default() };
        let mut c = FanController::new();
        let mut out = c.step(&cfg, 0, &[], Some(0));
        for t in 1..=7 {
            out = c.step(&cfg, t * 1000, &[], Some(0));
        }
        assert!(out.stalled);
        // kicked again 15 s after the last kick
        let out = c.step(&cfg, 15_000, &[], Some(0));
        assert_eq!(out.reason, FanReason::Kick);
        let out = c.step(&cfg, 18_000, &[], Some(1200));
        assert!(!out.stalled);
    }

    #[test]
    fn protections_hold_in_manual_mode() {
        let cfg = FanConfig { mode: FanMode::Manual, manual_duty: 0, kick_ms: 0, ..FanConfig::default() };
        let mut c = FanController::new();
        let hot = ThermalInput { over_temperature: true, ..src(3, Some(66.0)) };
        let out = c.step(&cfg, 0, &[hot], Some(1500));
        assert_eq!((out.power, out.duty, out.reason), (true, 100, FanReason::Hot));
        let unknown = ThermalInput { unknown: true, ..src(3, None) };
        let out = c.step(&cfg, 1000, &[unknown], Some(1500));
        assert_eq!((out.power, out.duty, out.reason), (true, 70, FanReason::Failsafe));
        let out = c.step(&cfg, 2000, &[src(3, Some(30.0))], Some(0));
        assert!(!out.power);
    }

    #[test]
    fn failsafe_floor_applies_to_the_slewing_duty() {
        let cfg = FanConfig { kick_ms: 0, ..FanConfig::default() };
        let mut c = FanController::new();
        run(&mut c, &cfg, 0, 30, &[src(2, Some(41.0))]); // ~29 %
        // the curve now asks for more than the failsafe, but the duty is
        // still rising: a module that cannot be read lifts it at once
        let unknown = ThermalInput { unknown: true, ..src(3, None) };
        let out = c.step(&cfg, 30_000, &[src(2, Some(58.0)), unknown], Some(1500));
        assert!(out.duty >= 70, "{out:?}");
    }

    #[test]
    fn stall_detected_at_minimum_duty() {
        let cfg = FanConfig { mode: FanMode::Manual, manual_duty: 25, kick_ms: 0, ..FanConfig::default() };
        let mut c = FanController::new();
        let mut out = c.step(&cfg, 0, &[], Some(0));
        for t in 1..=6 {
            out = c.step(&cfg, t * 1000, &[], Some(0));
        }
        assert!(out.stalled);
    }

    #[test]
    fn config_validation() {
        assert!(FanConfig::default().validate().is_ok());
        assert!(FanConfig { full_c: 41.0, ..FanConfig::default() }.validate().is_err());
        assert!(FanConfig { min_duty: 0, ..FanConfig::default() }.validate().is_err());
        let json = r#"{"mode":"manual","manual_duty":30}"#;
        let cfg: FanConfig = serde_json::from_str(json).unwrap();
        assert_eq!((cfg.mode, cfg.manual_duty, cfg.start_c), (FanMode::Manual, 30, 40.0));
    }

    #[test]
    fn rpm() {
        assert_eq!(rpm_from_pulses(50, 1000, 2), 1500);
        assert_eq!(rpm_from_pulses(0, 1000, 2), 0);
    }
}
