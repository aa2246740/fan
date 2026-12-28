//! Fan-curve parsing, interpolation, hysteresis, and RPM clamping.

use serde::{Deserialize, Serialize};
use std::fmt;

pub const DEFAULT_COOL_CURVE: &str = "55:2200,65:3000,75:4200,85:5800";
pub const DEFAULT_QUIET_CURVE: &str = "68:1800,74:2600,80:3400,86:4600,92:5800";
pub const DEFAULT_EXHAUST_CURVE: &str = "38:1600,42:2200,46:3000,50:4000";
pub const DEFAULT_FIN_CURVE: &str = "48:1600,55:2400,62:3400,70:4400";
pub const DEFAULT_SCREEN_CPU_CURVE: &str = "55:1800,65:2600,75:3800,85:4500";
pub const DEFAULT_HYSTERESIS_C: f32 = 3.0;
pub const HIGH_TEMP_C: f32 = 92.0;
pub const HIGH_EXHAUST_C: f32 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub temp_c: f32,
    pub rpm: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    pub points: Vec<CurvePoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CurveError {
    Empty,
    TooFewPoints,
    Parse(String),
    NotAscending,
    RpmNotMonotonic,
}

impl fmt::Display for CurveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "curve is empty"),
            Self::TooFewPoints => write!(f, "curve needs at least two points"),
            Self::Parse(s) => write!(f, "invalid curve: {s}"),
            Self::NotAscending => write!(f, "curve temperatures must be strictly ascending"),
            Self::RpmNotMonotonic => write!(f, "curve RPM values must be non-decreasing"),
        }
    }
}

impl std::error::Error for CurveError {}

impl Curve {
    pub fn parse(spec: &str) -> Result<Self, CurveError> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return Err(CurveError::Empty);
        }
        let mut points = Vec::new();
        for raw in trimmed.split(',') {
            let part = raw.trim();
            if part.is_empty() {
                continue;
            }
            let (temp, rpm) = part
                .split_once(':')
                .ok_or_else(|| CurveError::Parse(format!("expected temp:rpm, got {part}")))?;
            let temp_c: f32 = temp
                .trim()
                .trim_end_matches(['c', 'C', '°'])
                .parse()
                .map_err(|_| CurveError::Parse(format!("bad temperature {temp}")))?;
            let rpm: u32 = rpm
                .trim()
                .trim_end_matches(['r', 'R', 'p', 'P', 'm', 'M'])
                .parse()
                .map_err(|_| CurveError::Parse(format!("bad rpm {rpm}")))?;
            points.push(CurvePoint { temp_c, rpm });
        }
        Self::from_points(points)
    }

    pub fn from_points(points: Vec<CurvePoint>) -> Result<Self, CurveError> {
        if points.len() < 2 {
            return Err(CurveError::TooFewPoints);
        }
        for window in points.windows(2) {
            if window[1].temp_c <= window[0].temp_c {
                return Err(CurveError::NotAscending);
            }
            if window[1].rpm < window[0].rpm {
                return Err(CurveError::RpmNotMonotonic);
            }
        }
        Ok(Self { points })
    }

    pub fn cool() -> Self {
        Self::parse(DEFAULT_COOL_CURVE).expect("built-in cool curve")
    }

    pub fn quiet() -> Self {
        Self::parse(DEFAULT_QUIET_CURVE).expect("built-in quiet curve")
    }

    pub fn exhaust() -> Self {
        Self::parse(DEFAULT_EXHAUST_CURVE).expect("built-in exhaust curve")
    }

    pub fn fin() -> Self {
        Self::parse(DEFAULT_FIN_CURVE).expect("built-in fin curve")
    }

    pub fn screen_cpu() -> Self {
        Self::parse(DEFAULT_SCREEN_CPU_CURVE).expect("built-in screen CPU curve")
    }

    pub fn spec(&self) -> String {
        self.points
            .iter()
            .map(|p| format!("{}:{}", trim_temp(p.temp_c), p.rpm))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Piecewise-linear interpolation. Below the first point the first RPM is
    /// returned; above the last point the last RPM is returned.
    pub fn interpolate(&self, temp_c: f32) -> u32 {
        let pts = &self.points;
        if temp_c <= pts[0].temp_c {
            return pts[0].rpm;
        }
        if temp_c >= pts[pts.len() - 1].temp_c {
            return pts[pts.len() - 1].rpm;
        }
        for window in pts.windows(2) {
            let a = window[0];
            let b = window[1];
            if temp_c >= a.temp_c && temp_c <= b.temp_c {
                let span = b.temp_c - a.temp_c;
                if span <= f32::EPSILON {
                    return b.rpm;
                }
                let t = (temp_c - a.temp_c) / span;
                let rpm = a.rpm as f32 + t * (b.rpm as f32 - a.rpm as f32);
                return rpm.round() as u32;
            }
        }
        pts[pts.len() - 1].rpm
    }
}

fn trim_temp(temp: f32) -> String {
    if (temp - temp.round()).abs() < 0.05 {
        format!("{}", temp.round() as i32)
    } else {
        format!("{temp:.1}")
    }
}

/// Screen-guard target: the highest RPM demanded by CPU, exhaust, or fin curves.
pub fn screen_target_rpm(
    cpu_max: Option<f32>,
    exhaust_c: Option<f32>,
    fin_c: Option<f32>,
    cpu_curve: &Curve,
    exhaust_curve: &Curve,
    fin_curve: &Curve,
) -> Option<u32> {
    let mut rpm: Option<u32> = None;
    if let Some(temp) = cpu_max {
        rpm = Some(rpm.map_or(cpu_curve.interpolate(temp), |v| {
            v.max(cpu_curve.interpolate(temp))
        }));
    }
    if let Some(temp) = exhaust_c {
        rpm = Some(rpm.map_or(exhaust_curve.interpolate(temp), |v| {
            v.max(exhaust_curve.interpolate(temp))
        }));
    }
    if let Some(temp) = fin_c {
        rpm = Some(rpm.map_or(fin_curve.interpolate(temp), |v| {
            v.max(fin_curve.interpolate(temp))
        }));
    }
    rpm
}

pub fn screen_drive_temp(
    cpu_max: Option<f32>,
    exhaust_c: Option<f32>,
    fin_c: Option<f32>,
) -> Option<f32> {
    [cpu_max, exhaust_c, fin_c]
        .into_iter()
        .flatten()
        .reduce(f32::max)
}

/// Clamp a requested RPM into the hardware window. Manual control never
/// targets 0 RPM: a reported minimum of 0 is raised to a conservative floor.
pub fn clamp_rpm(requested: u32, min_rpm: u32, max_rpm: u32) -> u32 {
    let floor = safe_floor(min_rpm);
    let ceiling = max_rpm.max(floor);
    requested.clamp(floor, ceiling)
}

pub fn safe_floor(min_rpm: u32) -> u32 {
    if min_rpm == 0 {
        1200
    } else {
        min_rpm
    }
}

/// Apply a new curve RPM with downward hysteresis so fans do not hunt.
/// Ramp-up is immediate; ramp-down waits until temperature falls by `hysteresis_c`.
#[derive(Debug, Clone, Default)]
pub struct Hysteresis {
    last_rpm: Option<u32>,
    anchor_temp: f32,
}

impl Hysteresis {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.last_rpm = None;
        self.anchor_temp = 0.0;
    }

    pub fn apply(&mut self, temp_c: f32, desired_rpm: u32, hysteresis_c: f32) -> u32 {
        match self.last_rpm {
            None => {
                self.last_rpm = Some(desired_rpm);
                self.anchor_temp = temp_c;
                desired_rpm
            }
            Some(prev) if desired_rpm >= prev => {
                self.last_rpm = Some(desired_rpm);
                self.anchor_temp = temp_c;
                desired_rpm
            }
            Some(prev) => {
                if temp_c <= self.anchor_temp - hysteresis_c {
                    self.last_rpm = Some(desired_rpm);
                    self.anchor_temp = temp_c;
                    desired_rpm
                } else {
                    prev
                }
            }
        }
    }

    pub fn last_rpm(&self) -> Option<u32> {
        self.last_rpm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_default_cool_curve() {
        let curve = Curve::parse(DEFAULT_COOL_CURVE).unwrap();
        assert_eq!(curve.points.len(), 4);
        assert_eq!(curve.spec(), DEFAULT_COOL_CURVE);
    }

    #[test]
    fn parse_and_validate_exhaust_curve() {
        let curve = Curve::parse(DEFAULT_EXHAUST_CURVE).unwrap();
        assert_eq!(curve.spec(), DEFAULT_EXHAUST_CURVE);
        assert_eq!(curve.interpolate(38.0), 1600);
        assert_eq!(curve.interpolate(46.0), 3000);
        assert_eq!(curve.interpolate(50.0), 4000);
        assert_eq!(
            Curve::parse("42:2200,38:1600").unwrap_err(),
            CurveError::NotAscending
        );
        assert!(Curve::parse("38:3000,42:1600").is_err());
        assert!(Curve::parse("38:1600").is_err());
    }

    #[test]
    fn screen_target_takes_max_of_cpu_exhaust_and_fin() {
        let cpu = Curve::screen_cpu();
        let exhaust = Curve::exhaust();
        let fin = Curve::fin();
        // Exhaust at 46 C demands 3000, above the CPU/fin curves at these temps.
        assert_eq!(
            screen_target_rpm(Some(50.0), Some(46.0), Some(50.0), &cpu, &exhaust, &fin),
            Some(3000)
        );
        // Hot CPU dominates a cool exhaust path.
        let cpu_rpm = cpu.interpolate(80.0);
        assert_eq!(
            screen_target_rpm(Some(80.0), Some(40.0), Some(50.0), &cpu, &exhaust, &fin),
            Some(cpu_rpm)
        );
        // Missing sensors are ignored; remaining curves still apply.
        assert_eq!(
            screen_target_rpm(None, Some(42.0), None, &cpu, &exhaust, &fin),
            Some(2200)
        );
        assert_eq!(
            screen_target_rpm(None, None, None, &cpu, &exhaust, &fin),
            None
        );
    }

    #[test]
    fn reject_non_ascending_and_short_curves() {
        assert_eq!(
            Curve::parse("70:3000,60:4000").unwrap_err(),
            CurveError::NotAscending
        );
        assert_eq!(
            Curve::parse("55:2200").unwrap_err(),
            CurveError::TooFewPoints
        );
        assert!(Curve::parse("55:3000,65:2000").is_err());
        assert!(Curve::parse("").is_err());
        assert!(Curve::parse("nope").is_err());
    }

    #[test]
    fn interpolate_endpoints_and_midpoint() {
        let curve = Curve::cool();
        assert_eq!(curve.interpolate(40.0), 2200);
        assert_eq!(curve.interpolate(55.0), 2200);
        assert_eq!(curve.interpolate(60.0), 2600);
        assert_eq!(curve.interpolate(65.0), 3000);
        assert_eq!(curve.interpolate(90.0), 5800);
    }

    #[test]
    fn clamp_never_allows_zero_manual_rpm() {
        assert_eq!(clamp_rpm(0, 0, 5500), 1200);
        assert_eq!(clamp_rpm(800, 1200, 5500), 1200);
        assert_eq!(clamp_rpm(9000, 1200, 5500), 5500);
        assert_eq!(clamp_rpm(3000, 1200, 5500), 3000);
    }

    #[test]
    fn hysteresis_ramps_up_immediately_and_holds_on_small_drops() {
        let mut h = Hysteresis::new();
        assert_eq!(h.apply(60.0, 2600, 3.0), 2600);
        assert_eq!(h.apply(70.0, 3600, 3.0), 3600);
        // Temperature falls 1 C: keep the higher RPM.
        assert_eq!(h.apply(69.0, 3400, 3.0), 3600);
        // Falls a full 3 C from the anchor: allow the lower RPM.
        assert_eq!(h.apply(67.0, 3200, 3.0), 3200);
    }
}
