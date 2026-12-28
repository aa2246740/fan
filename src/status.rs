//! Shared telemetry snapshot used by the CLI, socket protocol, and menu bar.

use crate::curve::{Curve, DEFAULT_EXHAUST_CURVE, DEFAULT_FIN_CURVE, DEFAULT_SCREEN_CPU_CURVE};
use crate::engine::Mode;
use crate::hardware::FanState;
use crate::sensors::ThermalSnapshot;
use serde::{Deserialize, Serialize};

const HELPER_PLIST: &str = "/Library/LaunchDaemons/com.cola.fanbar.plist";

pub fn helper_installed() -> bool {
    std::path::Path::new(HELPER_PLIST).exists()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub ok: bool,
    pub temps: ThermalSnapshot,
    pub fans: Vec<FanStatus>,
    pub mode: String,
    pub curve: String,
    #[serde(default)]
    pub exhaust_curve: String,
    #[serde(default)]
    pub fin_curve: String,
    #[serde(default)]
    pub screen_cpu_curve: String,
    pub smc_available: bool,
    pub smc_writable: bool,
    pub helper: bool,
    pub holding_manual: bool,
    pub control: String,
    pub hardware: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FanStatus {
    pub id: u8,
    pub name: String,
    pub rpm: u32,
    pub min_rpm: u32,
    pub max_rpm: u32,
    pub target_rpm: u32,
    pub mode: u8,
}

impl From<&FanState> for FanStatus {
    fn from(fan: &FanState) -> Self {
        Self {
            id: fan.id,
            name: fan.name.clone(),
            rpm: fan.rpm,
            min_rpm: fan.min_rpm,
            max_rpm: fan.max_rpm,
            target_rpm: fan.target_rpm,
            mode: fan.mode,
        }
    }
}

impl StatusSnapshot {
    pub fn control_label(writable: bool, helper: bool) -> String {
        if writable && helper {
            "SMC Control: Active (Helper)".into()
        } else if writable {
            "SMC Control: Active".into()
        } else {
            "SMC Control: Monitor Only (Install Helper to Control)".into()
        }
    }

    // Keep the public constructor compatible with existing callers.
    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        temps: ThermalSnapshot,
        fans: Vec<FanState>,
        mode: Mode,
        curve: &Curve,
        smc_available: bool,
        smc_writable: bool,
        helper: bool,
        holding_manual: bool,
        source: &str,
    ) -> Self {
        let hardware = if smc_available || temps.control_temp.is_some() {
            "available"
        } else {
            "unavailable"
        };
        Self {
            ok: true,
            temps,
            fans: fans.iter().map(FanStatus::from).collect(),
            mode: mode.as_str().to_string(),
            curve: curve.spec(),
            exhaust_curve: DEFAULT_EXHAUST_CURVE.to_string(),
            fin_curve: DEFAULT_FIN_CURVE.to_string(),
            screen_cpu_curve: DEFAULT_SCREEN_CPU_CURVE.to_string(),
            smc_available,
            smc_writable,
            helper,
            holding_manual,
            control: Self::control_label(smc_writable, helper),
            hardware: hardware.into(),
            source: source.into(),
            error: None,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            temps: ThermalSnapshot::default(),
            fans: Vec::new(),
            mode: "auto".into(),
            curve: String::new(),
            exhaust_curve: String::new(),
            fin_curve: String::new(),
            screen_cpu_curve: String::new(),
            smc_available: false,
            smc_writable: false,
            helper: false,
            holding_manual: false,
            control: Self::control_label(false, false),
            hardware: "unavailable".into(),
            source: "error".into(),
            error: Some(message.into()),
        }
    }

    /// Label a snapshot taken without the helper. If one is installed, its mode
    /// is unknown rather than Auto, and installing it again is not the fix.
    pub fn without_helper(mut self, installed: bool) -> Self {
        if installed && !self.smc_writable {
            self.mode = "unknown".into();
            self.control = "SMC Control: Helper Not Responding (Reconnecting)".into();
        }
        self
    }

    /// Everything except the per-sensor list, which is most of the payload.
    pub fn to_summary(&self) -> Self {
        let mut summary = self.clone();
        summary.temps.sensors.clear();
        summary
    }

    pub fn left_rpm(&self) -> Option<u32> {
        self.fans.iter().find(|f| f.id == 0).map(|f| f.rpm)
    }

    pub fn right_rpm(&self) -> Option<u32> {
        self.fans.iter().find(|f| f.id == 1).map(|f| f.rpm)
    }

    pub fn display_rpm(&self) -> Option<u32> {
        match (self.left_rpm(), self.right_rpm()) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => self.fans.first().map(|f| f.rpm),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreachable_helper_is_not_reported_as_auto_or_uninstalled() {
        let mut monitor = StatusSnapshot::error("x");
        monitor.mode = "auto".into();

        let missing = monitor.clone().without_helper(false);
        assert_eq!(missing.mode, "auto");
        assert!(missing.control.contains("Install Helper"));

        let down = monitor.without_helper(true);
        assert_eq!(down.mode, "unknown");
        assert!(down.control.contains("Reconnecting"));
    }
}
