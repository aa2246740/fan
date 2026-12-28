//! Cooling-mode state machine: curves, manual RPM, max blast, and failsafes.

use crate::config::Config;
use crate::curve::{
    clamp_rpm, screen_drive_temp, screen_target_rpm, Curve, Hysteresis, HIGH_EXHAUST_C, HIGH_TEMP_C,
};
use crate::hardware::{self, FanMetaCache, FanState};
use crate::safety;
use crate::sensors::{ControlSensors, SensorSource, ThermalSnapshot};
use crate::smc::{SmcError, SmcIo};
use crate::status::StatusSnapshot;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::{Duration, Instant};

/// Status requests reuse the control loop's last sensor and fan reading while
/// it is at most this old.
const STATUS_MAX_AGE: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Auto,
    Cool,
    Quiet,
    Max,
    Manual,
    Curve,
    Screen,
}

impl Mode {
    pub fn parse(value: &str) -> Result<Self, EngineError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "system" => Ok(Self::Auto),
            "cool" => Ok(Self::Cool),
            "quiet" => Ok(Self::Quiet),
            "max" | "blast" | "maxblast" => Ok(Self::Max),
            "manual" => Ok(Self::Manual),
            "curve" => Ok(Self::Curve),
            "screen" | "screen-guard" | "screenguard" => Ok(Self::Screen),
            other => Err(EngineError::UnknownMode(other.to_string())),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cool => "cool",
            Self::Quiet => "quiet",
            Self::Max => "max",
            Self::Manual => "manual",
            Self::Curve => "curve",
            Self::Screen => "screen",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (System)",
            Self::Cool => "Cool (Early Curve)",
            Self::Quiet => "Quiet",
            Self::Max => "Max Blast",
            Self::Manual => "Manual RPM",
            Self::Curve => "Custom Curve",
            Self::Screen => "Screen Guard (Exhaust)",
        }
    }

    pub fn uses_curve(self) -> bool {
        matches!(self, Self::Cool | Self::Quiet | Self::Curve | Self::Screen)
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug)]
pub enum EngineError {
    UnknownMode(String),
    Curve(crate::curve::CurveError),
    Hardware(String),
    MonitorOnly,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownMode(m) => write!(f, "unknown mode {m}"),
            Self::Curve(e) => write!(f, "{e}"),
            Self::Hardware(e) => write!(f, "{e}"),
            Self::MonitorOnly => write!(f, "SMC Control: Monitor Only (Install Helper to Control)"),
        }
    }
}

impl std::error::Error for EngineError {}

pub struct Engine<S: SmcIo, T: ControlSensors<S>> {
    pub smc: S,
    pub sensors: T,
    pub mode: Mode,
    pub cool_curve: Curve,
    pub quiet_curve: Curve,
    pub custom_curve: Option<Curve>,
    pub exhaust_curve: Curve,
    pub fin_curve: Curve,
    pub screen_cpu_curve: Curve,
    pub manual_rpm: Option<u32>,
    pub hysteresis: Hysteresis,
    pub hysteresis_c: f32,
    pub helper: bool,
    pub persist: bool,
    last_temps: Option<(Instant, ThermalSnapshot)>,
    last_fans: Option<(Instant, Vec<FanState>)>,
    fan_meta: FanMetaCache,
    /// This machine has fans / sensors, so a tick without any means the SMC
    /// connection died.
    seen_fans: bool,
    seen_sensors: bool,
}

impl<S: SmcIo, T: ControlSensors<S>> Engine<S, T> {
    pub fn new(smc: S, sensors: T, helper: bool) -> Self {
        let config = Config::load().unwrap_or_else(|err| {
            eprintln!("fanbar config load: {err}; using defaults");
            Config::default()
        });
        Self::from_config(smc, sensors, helper, config)
    }

    pub fn from_config(smc: S, sensors: T, helper: bool, config: Config) -> Self {
        Self {
            smc,
            sensors,
            mode: config.mode,
            cool_curve: config.cool_curve,
            quiet_curve: config.quiet_curve,
            custom_curve: config.custom_curve,
            exhaust_curve: config.exhaust_curve,
            fin_curve: config.fin_curve,
            screen_cpu_curve: config.screen_cpu_curve,
            manual_rpm: config.manual_rpm,
            hysteresis: Hysteresis::new(),
            hysteresis_c: config.hysteresis_c,
            helper,
            persist: true,
            last_temps: None,
            last_fans: None,
            fan_meta: FanMetaCache::default(),
            seen_fans: false,
            seen_sensors: false,
        }
    }

    pub fn active_curve(&self) -> Curve {
        match self.mode {
            Mode::Quiet => self.quiet_curve.clone(),
            Mode::Curve => self
                .custom_curve
                .clone()
                .unwrap_or_else(|| self.cool_curve.clone()),
            Mode::Screen => self.exhaust_curve.clone(),
            _ => self
                .custom_curve
                .clone()
                .filter(|_| matches!(self.mode, Mode::Cool))
                .unwrap_or_else(|| self.cool_curve.clone()),
        }
    }

    /// Nothing to control until a command arrives, so the loop may sleep.
    pub fn is_auto_idle(&self) -> bool {
        self.mode == Mode::Auto && !safety::holding_manual()
    }

    /// Swap in a fresh SMC connection, dropping everything cached from the old one.
    pub fn replace_smc(&mut self, smc: S) {
        self.smc = smc;
        self.fan_meta = FanMetaCache::default();
        self.sensors.reset();
    }

    /// The last tick read nothing from hardware that used to answer.
    pub fn lost_hardware(&self) -> bool {
        let no_fans = self.last_fans.as_ref().is_some_and(|(_, f)| f.is_empty());
        let no_sensors = self
            .last_temps
            .as_ref()
            .is_some_and(|(_, t)| t.sensors.is_empty());
        (self.seen_fans && no_fans) || (self.seen_sensors && no_sensors)
    }

    pub fn snapshot(&mut self, source: &str) -> StatusSnapshot {
        let temps = match &self.last_temps {
            Some((at, temps)) if at.elapsed() <= STATUS_MAX_AGE => temps.clone(),
            _ => self.sensors.read_fast(&self.smc),
        };
        self.snapshot_with(temps, source)
    }

    /// Like [`Self::snapshot`], but with every sensor the machine exposes.
    pub fn snapshot_full(&mut self, source: &str) -> StatusSnapshot {
        let temps = self.sensors.read_full(&self.smc);
        self.snapshot_with(temps, source)
    }

    fn snapshot_with(&mut self, temps: ThermalSnapshot, source: &str) -> StatusSnapshot {
        let fans = match &self.last_fans {
            Some((at, fans)) if at.elapsed() <= STATUS_MAX_AGE => fans.clone(),
            _ => hardware::read_fans_cached(&mut self.fan_meta, &self.smc),
        };
        let mut status = StatusSnapshot::from_parts(
            temps,
            fans,
            self.mode,
            &self.active_curve(),
            self.smc.available(),
            self.smc.writable(),
            self.helper,
            safety::holding_manual(),
            source,
        );
        status.exhaust_curve = self.exhaust_curve.spec();
        status.fin_curve = self.fin_curve.spec();
        status.screen_cpu_curve = self.screen_cpu_curve.spec();
        status
    }

    pub fn set_mode(&mut self, mode: Mode) -> Result<StatusSnapshot, EngineError> {
        if mode != Mode::Auto && !self.smc.writable() {
            return Err(EngineError::MonitorOnly);
        }
        self.mode = mode;
        self.save_config();
        if mode == Mode::Auto {
            self.release_control();
        } else {
            self.hysteresis.reset();
            self.tick()?;
        }
        Ok(self.snapshot("engine"))
    }

    pub fn set_rpm(&mut self, rpm: u32) -> Result<StatusSnapshot, EngineError> {
        if !self.smc.writable() {
            return Err(EngineError::MonitorOnly);
        }
        self.mode = Mode::Manual;
        self.manual_rpm = Some(rpm);
        self.save_config();
        self.hysteresis.reset();
        self.tick()?;
        Ok(self.snapshot("engine"))
    }

    pub fn set_curve(&mut self, spec: &str) -> Result<StatusSnapshot, EngineError> {
        let curve = Curve::parse(spec).map_err(EngineError::Curve)?;
        self.custom_curve = Some(curve);
        let activate = matches!(self.mode, Mode::Auto | Mode::Cool | Mode::Curve);
        if activate {
            self.mode = Mode::Curve;
        }
        self.save_config();
        if activate && self.smc.writable() {
            self.hysteresis.reset();
            self.tick()?;
        }
        Ok(self.snapshot("engine"))
    }

    pub fn set_exhaust_curve(&mut self, spec: &str) -> Result<StatusSnapshot, EngineError> {
        let curve = Curve::parse(spec).map_err(EngineError::Curve)?;
        self.exhaust_curve = curve;
        self.save_config();
        if self.mode == Mode::Screen && self.smc.writable() {
            self.hysteresis.reset();
            self.tick()?;
        }
        Ok(self.snapshot("engine"))
    }

    pub fn tick(&mut self) -> Result<(), EngineError> {
        if safety::restore_requested() {
            self.release_control();
            return Ok(());
        }

        let temps = self.sensors.read_fast(&self.smc);
        let fans = hardware::read_fans_cached(&mut self.fan_meta, &self.smc);
        self.tick_with_readings(temps, fans)
    }

    /// One control step on readings taken just now. `fans` is the only fan read
    /// of the tick: a mode that firmware reset on wake shows up here.
    fn tick_with_readings(
        &mut self,
        temps: ThermalSnapshot,
        fans: Vec<FanState>,
    ) -> Result<(), EngineError> {
        self.seen_fans |= !fans.is_empty();
        self.seen_sensors |= !temps.sensors.is_empty();
        self.last_temps = Some((Instant::now(), temps.clone()));
        self.last_fans = Some((Instant::now(), fans));
        if self.mode != Mode::Auto
            && (temps.control_temp.is_some_and(|t| t >= HIGH_TEMP_C)
                || temps.cpu_max.is_some_and(|t| t >= HIGH_TEMP_C)
                || temps.exhaust_c.is_some_and(|t| t >= HIGH_EXHAUST_C))
        {
            return self.force_failsafe_max();
        }

        match self.mode {
            Mode::Auto => {
                if safety::holding_manual() {
                    self.release_control();
                }
                Ok(())
            }
            Mode::Max => self.apply_max(),
            Mode::Manual => {
                let rpm = self.manual_rpm.unwrap_or(0);
                self.apply_rpm(rpm)
            }
            Mode::Cool | Mode::Quiet | Mode::Curve => self.apply_curve(&temps),
            Mode::Screen => self.apply_screen(&temps),
        }
    }

    fn apply_screen(&mut self, temps: &ThermalSnapshot) -> Result<(), EngineError> {
        let Some(desired) = screen_target_rpm(
            temps.cpu_max,
            temps.exhaust_c,
            temps.fin_c,
            &self.screen_cpu_curve,
            &self.exhaust_curve,
            &self.fin_curve,
        ) else {
            return self.force_failsafe_max();
        };
        let drive = screen_drive_temp(temps.cpu_max, temps.exhaust_c, temps.fin_c).unwrap_or(0.0);
        let held = self.hysteresis.apply(drive, desired, self.hysteresis_c);
        self.apply_rpm(held)
    }

    fn apply_curve(&mut self, temps: &ThermalSnapshot) -> Result<(), EngineError> {
        let Some(temp) = temps.control_temp else {
            // No trustworthy temperature: do not guess a low RPM.
            return self.force_failsafe_max();
        };
        let curve = self.active_curve();
        let desired = curve.interpolate(temp);
        let held = self.hysteresis.apply(temp, desired, self.hysteresis_c);
        self.apply_rpm(held)
    }

    fn apply_rpm(&mut self, requested: u32) -> Result<(), EngineError> {
        if !self.smc.available() {
            return Ok(());
        }
        if !self.smc.writable() {
            return Err(EngineError::MonitorOnly);
        }
        let Some((_, fans)) = self.last_fans.as_mut().filter(|(_, f)| !f.is_empty()) else {
            return Ok(());
        };
        // Set first: a failure halfway may leave one fan in manual mode.
        safety::set_holding_manual(true);
        hardware::apply_rpm_with_fans(&mut self.smc, fans, requested)
            .map_err(|e| EngineError::Hardware(e.to_string()))?;
        Ok(())
    }

    fn apply_max(&mut self) -> Result<(), EngineError> {
        if !self.smc.available() || !self.smc.writable() {
            if !self.smc.writable() && self.smc.available() {
                return Err(EngineError::MonitorOnly);
            }
            return Ok(());
        }
        safety::set_holding_manual(true);
        self.drive_max()
            .map_err(|e| EngineError::Hardware(e.to_string()))
    }

    fn force_failsafe_max(&mut self) -> Result<(), EngineError> {
        if self.smc.writable() && self.smc.available() {
            safety::set_holding_manual(true);
            let _ = self.drive_max();
            Ok(())
        } else {
            self.release_control();
            Ok(())
        }
    }

    fn drive_max(&mut self) -> Result<(), SmcError> {
        let fans = self.last_fans.as_mut().map(|(_, fans)| fans.as_mut_slice());
        hardware::apply_max_with_fans(&mut self.smc, fans.unwrap_or_default()).map(drop)
    }

    pub fn release_control(&mut self) {
        if self.smc.available() && (self.smc.writable() || safety::holding_manual()) {
            hardware::restore_auto(&mut self.smc);
        }
        safety::set_holding_manual(false);
        self.last_fans = None;
        self.hysteresis.reset();
    }

    fn save_config(&self) {
        if !self.persist {
            return;
        }
        let config = Config {
            mode: self.mode,
            cool_curve: self.cool_curve.clone(),
            quiet_curve: self.quiet_curve.clone(),
            custom_curve: self.custom_curve.clone(),
            exhaust_curve: self.exhaust_curve.clone(),
            fin_curve: self.fin_curve.clone(),
            screen_cpu_curve: self.screen_cpu_curve.clone(),
            manual_rpm: self.manual_rpm,
            hysteresis_c: self.hysteresis_c,
        };
        if let Err(err) = config.save() {
            eprintln!("fanbar config save: {err}");
        }
    }

    pub fn clamped_manual_preview(&self, requested: u32) -> u32 {
        let fans = hardware::read_fans(&self.smc);
        if let Some(fan) = fans.first() {
            clamp_rpm(requested, fan.min_rpm, fan.max_rpm)
        } else {
            clamp_rpm(requested, 1200, 6000)
        }
    }
}

impl<S: SmcIo, T: ControlSensors<S>> Drop for Engine<S, T> {
    fn drop(&mut self) {
        if safety::holding_manual() {
            self.release_control();
        }
    }
}

/// Direct local snapshot used when no daemon is running.
pub fn local_snapshot() -> StatusSnapshot {
    use crate::sensors::LiveSensors;
    use crate::smc::{probe, AbsentSmc};

    let sensors = LiveSensors;
    let temps = sensors.read_thermals();
    if let Some(smc) = probe() {
        let fans = hardware::read_fans(&smc);
        let writable = smc.writable();
        StatusSnapshot::from_parts(
            temps,
            fans,
            Mode::Auto,
            &Curve::cool(),
            true,
            writable,
            false,
            false,
            "local",
        )
    } else {
        let smc = AbsentSmc;
        StatusSnapshot::from_parts(
            temps,
            hardware::read_fans(&smc),
            Mode::Auto,
            &Curve::cool(),
            false,
            false,
            false,
            false,
            "local",
        )
    }
}

pub fn fans_or_empty(smc: &dyn SmcIo) -> Vec<FanState> {
    hardware::read_fans(smc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensors::MockSensors;
    use crate::smc::MockSmc;

    fn test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn engine_at(temp: f32) -> Engine<MockSmc, MockSensors> {
        let mut engine = Engine::from_config(
            MockSmc::apple_silicon_dual_fan(),
            MockSensors::with_control_temp(temp),
            false,
            Config::for_tests(),
        );
        engine.persist = false;
        engine
    }

    #[test]
    fn cool_curve_sets_interpolated_rpm() {
        let _guard = test_lock();
        let mut engine = engine_at(60.0);
        engine.set_mode(Mode::Cool).unwrap();
        assert_eq!(engine.smc.get_flt("F0Tg"), Some(2600.0));
        assert_eq!(engine.smc.get_u8("F0Md"), Some(1));
        assert!(safety::holding_manual());
        engine.release_control();
    }

    #[test]
    fn auto_restores_system_mode() {
        let _guard = test_lock();
        let mut engine = engine_at(70.0);
        engine.set_mode(Mode::Cool).unwrap();
        engine.set_mode(Mode::Auto).unwrap();
        assert_eq!(engine.smc.get_u8("F0Md"), Some(0));
        assert_eq!(engine.smc.get_u8("Ftst"), Some(0));
        assert!(!safety::holding_manual());
    }

    #[test]
    fn high_temperature_forces_max_rpm() {
        let _guard = test_lock();
        let mut engine = engine_at(93.0);
        engine.set_mode(Mode::Quiet).unwrap();
        engine.tick().unwrap();
        assert_eq!(engine.smc.get_flt("F0Tg"), Some(5500.0));
        engine.release_control();
    }

    #[test]
    fn monitor_only_rejects_mode_changes() {
        let _guard = test_lock();
        let mut smc = MockSmc::apple_silicon_dual_fan();
        smc.writable = false;
        let mut engine = Engine::from_config(
            smc,
            MockSensors::with_control_temp(60.0),
            false,
            Config::for_tests(),
        );
        engine.persist = false;
        let err = engine.set_mode(Mode::Cool).unwrap_err();
        assert!(matches!(err, EngineError::MonitorOnly));
    }

    #[test]
    fn custom_curve_is_validated_and_applied() {
        let _guard = test_lock();
        let mut engine = engine_at(65.0);
        engine.set_curve("55:2200,65:3000,75:4200,85:5800").unwrap();
        assert_eq!(engine.mode, Mode::Curve);
        assert_eq!(engine.smc.get_flt("F0Tg"), Some(3000.0));
        assert!(engine.set_curve("80:2000,70:3000").is_err());
        engine.release_control();
    }

    #[test]
    fn hysteresis_prevents_immediate_ramp_down() {
        let _guard = test_lock();
        let mut engine = engine_at(70.0);
        engine.set_mode(Mode::Cool).unwrap();
        let high = engine.smc.get_flt("F0Tg").unwrap();
        engine.sensors = MockSensors::with_control_temp(69.0);
        engine.tick().unwrap();
        assert_eq!(engine.smc.get_flt("F0Tg").unwrap(), high);
        engine.release_control();
    }

    #[test]
    fn screen_mode_uses_max_of_cpu_exhaust_and_fin_curves() {
        let _guard = test_lock();
        let mut engine = Engine::from_config(
            MockSmc::apple_silicon_dual_fan(),
            MockSensors::with_screen_temps(50.0, Some(46.0), Some(50.0)),
            false,
            Config::for_tests(),
        );
        engine.persist = false;
        engine.set_mode(Mode::Screen).unwrap();
        // Exhaust 46 C -> 3000 RPM, which beats the CPU and fin curves here.
        assert_eq!(engine.smc.get_flt("F0Tg"), Some(3000.0));
        engine.sensors = MockSensors::with_screen_temps(80.0, Some(40.0), Some(50.0));
        engine.hysteresis.reset();
        engine.tick().unwrap();
        let cpu_rpm = engine.screen_cpu_curve.interpolate(80.0) as f32;
        assert_eq!(engine.smc.get_flt("F0Tg"), Some(cpu_rpm));
        engine.release_control();
    }

    #[test]
    fn exhaust_curve_is_validated_and_applied_in_screen_mode() {
        let _guard = test_lock();
        let mut engine = Engine::from_config(
            MockSmc::apple_silicon_dual_fan(),
            MockSensors::with_screen_temps(50.0, Some(42.0), Some(49.0)),
            false,
            Config::for_tests(),
        );
        engine.persist = false;
        engine.set_mode(Mode::Screen).unwrap();
        engine
            .set_exhaust_curve("38:1600,42:2200,46:3000,50:4000")
            .unwrap();
        assert_eq!(
            engine.exhaust_curve.spec(),
            "38:1600,42:2200,46:3000,50:4000"
        );
        assert!(engine.set_exhaust_curve("42:2200,38:1600").is_err());
        engine.release_control();
    }

    #[test]
    fn exhaust_failsafe_forces_max_at_sixty() {
        let _guard = test_lock();
        let mut engine = Engine::from_config(
            MockSmc::apple_silicon_dual_fan(),
            MockSensors::with_screen_temps(50.0, Some(60.5), Some(55.0)),
            false,
            Config::for_tests(),
        );
        engine.persist = false;
        engine.set_mode(Mode::Screen).unwrap();
        engine.tick().unwrap();
        assert_eq!(engine.smc.get_flt("F0Tg"), Some(5500.0));
        engine.release_control();
    }

    #[test]
    fn tick_retakes_fans_after_firmware_reset_on_wake() {
        let _guard = test_lock();
        let mut engine = engine_at(60.0);
        engine.set_mode(Mode::Cool).unwrap();
        // Sleep/wake hands the fans back to macOS behind our back.
        hardware::restore_auto(&mut engine.smc);
        assert_eq!(engine.smc.get_u8("F0Md"), Some(0));
        engine.tick().unwrap();
        assert_eq!(engine.mode, Mode::Cool);
        assert_eq!(engine.smc.get_u8("F0Md"), Some(1));
        assert_eq!(engine.smc.get_flt("F0Tg"), Some(2600.0));
        engine.release_control();
    }

    #[test]
    fn steady_ticks_do_not_rewrite_the_fans() {
        let _guard = test_lock();
        let mut engine = engine_at(60.0);
        engine.set_mode(Mode::Cool).unwrap();
        engine.smc.writes.clear();
        engine.tick().unwrap();
        assert!(engine.smc.writes.is_empty(), "{:?}", engine.smc.writes);
        // A wake that clears only the mode key is still corrected on the next tick.
        engine.smc.insert_u8("F0Md", 0, true);
        engine.tick().unwrap();
        assert_eq!(engine.smc.get_u8("F0Md"), Some(1));
        engine.release_control();
    }

    #[test]
    fn snapshot_reports_the_fan_state_just_written() {
        let _guard = test_lock();
        let mut engine = engine_at(60.0);
        let status = engine.set_mode(Mode::Cool).unwrap();
        assert_eq!((status.fans[0].mode, status.fans[0].target_rpm), (1, 2600));
        let status = engine.set_mode(Mode::Auto).unwrap();
        assert_eq!((status.fans[0].mode, status.fans[0].target_rpm), (0, 0));
        assert!(engine.is_auto_idle());
    }

    #[test]
    fn hardware_that_stops_answering_is_reported_as_lost() {
        let _guard = test_lock();
        let mut engine = engine_at(60.0);
        engine.tick().unwrap();
        assert!(!engine.lost_hardware());
        engine.smc.keys.clear();
        engine.tick().unwrap();
        assert!(engine.lost_hardware());
        engine.replace_smc(MockSmc::apple_silicon_dual_fan());
        engine.tick().unwrap();
        assert!(!engine.lost_hardware());
    }

    #[test]
    fn snapshot_reuses_the_last_tick_reading_until_it_is_stale() {
        let _guard = test_lock();
        let mut engine = engine_at(60.0);
        engine.tick().unwrap();
        engine.sensors = MockSensors::with_control_temp(75.0);
        assert_eq!(engine.snapshot("test").temps.control_temp, Some(60.0));
        let (at, _) = engine.last_temps.as_mut().unwrap();
        *at -= STATUS_MAX_AGE + Duration::from_secs(1);
        assert_eq!(engine.snapshot("test").temps.control_temp, Some(75.0));
    }
}
