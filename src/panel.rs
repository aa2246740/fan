//! The v5 controls edit only the exhaust input of Screen Guard. The installed
//! helper still owns the SMC, CPU/fin curves, hysteresis, clamps and failsafes.
//! Never switch to Max or Manual, even for a short burst: those modes persist.
use crate::curve::{Curve, CurvePoint};
use crate::engine::Mode;
use crate::protocol::Request;
use crate::status::StatusSnapshot;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

// On Darwin CLOCK_MONOTONIC_RAW includes time asleep, unlike uptime. A wake
// after an overnight sleep must not resume yesterday's boost timer.
fn elapsed() -> Duration {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: t is writable and CLOCK_MONOTONIC_RAW is supported on macOS 13+.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &mut t) } != 0 {
        return Duration::MAX;
    }
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

const BOOST_LIMIT: Duration = Duration::from_secs(30);
const CENTER: f32 = 46.;
const COOL_ADVANCE: f32 = 1.5;
const COOL_THRESHOLD: f32 = 42.;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Automatic,
    Cooling,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Adjustment {
    threshold: f32,
    // An old two-button profile may have been switched back to Auto after
    // dragging. Keep that calibration so a step right always delays cooling.
    #[serde(rename = "cool")]
    advance: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Profile {
    original: String,
    // Preserve the old JSON shape. The slider belongs to Custom even while
    // a preset is active, so each journal entry has its own saved setting.
    #[serde(flatten)]
    custom: Adjustment,
    #[serde(default)]
    preset: Option<Preset>,
    peak: Option<u32>,
}

fn valid_curve(spec: &str) -> Result<Curve, String> {
    let c = Curve::parse(spec).map_err(|e| e.to_string())?;
    if !c.points.iter().all(|p| p.temp_c.is_finite()) || c.spec() != spec {
        return Err("unrepresentable screen curve".into());
    }
    Ok(c)
}

impl Profile {
    fn baseline(original: String) -> Self {
        Self {
            original,
            custom: Adjustment {
                threshold: CENTER,
                advance: true,
            },
            preset: Some(Preset::Automatic),
            peak: None,
        }
    }

    fn selection(&self) -> Preset {
        match self.preset {
            Some(preset) => preset,
            None if self.custom.advance || self.custom.threshold != CENTER => Preset::Custom,
            None => Preset::Automatic,
        }
    }

    fn effective(&self) -> Adjustment {
        match self.selection() {
            Preset::Automatic => Adjustment {
                threshold: CENTER,
                advance: false,
            },
            Preset::Cooling => Adjustment {
                threshold: COOL_THRESHOLD,
                advance: true,
            },
            Preset::Custom => self.custom,
        }
    }

    fn cruise(&self) -> Result<Curve, String> {
        if !(42.0..=50.0).contains(&self.custom.threshold) {
            return Err("threshold outside the 42–50 scale".into());
        }
        let adjustment = self.effective();
        let shift =
            adjustment.threshold - CENTER - if adjustment.advance { COOL_ADVANCE } else { 0. };
        let mut c = valid_curve(&self.original)?;
        for p in &mut c.points {
            p.temp_c += shift;
        }
        valid_curve(&c.spec())
    }

    fn spec(&self) -> Result<String, String> {
        let mut c = self.cruise()?;
        if let Some(peak) = self.peak {
            // A temperature-limited upper segment, not a fixed RPM command.
            // Even without the app, the curve requests ordinary cooling below
            // the threshold. Keep the original lower segment intact.
            let threshold = self.effective().threshold;
            let rpm = c.interpolate(threshold);
            c.points.retain(|p| p.temp_c < threshold);
            if c.points.is_empty() {
                c.points.push(CurvePoint {
                    temp_c: threshold - 1.,
                    rpm,
                });
            }
            c.points.push(CurvePoint {
                temp_c: threshold,
                rpm,
            });
            c.points.push(CurvePoint {
                temp_c: threshold + 0.1,
                rpm: peak.max(rpm),
            });
        }
        Ok(valid_curve(&c.spec())?.spec())
    }

    fn matches(&self, status: &StatusSnapshot) -> bool {
        self.spec().is_ok_and(|s| s == status.exhaust_curve)
    }
}

/// Keep a previous entry until readback. A lost response or an interrupted
/// change must not turn an already shifted curve into the new baseline.
#[derive(Default, PartialEq, Serialize, Deserialize)]
struct Profiles {
    selected: Option<Profile>,
    previous: Option<Profile>,
}

impl Profiles {
    fn matching(&self, status: &StatusSnapshot) -> Option<&Profile> {
        let candidate = self.selected.as_ref().filter(|p| p.matches(status));
        // The helper saves the curve before entering Screen Guard. While a
        // new custom curve is only staged, keep showing the previous value.
        // Never hide a boost that still needs to be retired.
        if let Some(previous) = &self.previous {
            if status.mode != "screen"
                && previous.peak.is_none()
                && candidate.is_some_and(|p| p.selection() == Preset::Custom && p.peak.is_none())
            {
                return Some(previous);
            }
        }
        candidate.or_else(|| self.previous.as_ref().filter(|p| p.matches(status)))
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        let dir = path.parent().ok_or("no panel directory")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let json = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        f.write_all(&json)
            .and_then(|_| f.sync_all())
            .and_then(|_| fs::rename(tmp, path))
            .map_err(|e| e.to_string())
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Change {
    Select(Preset),
    Edit(f32),
    System,
}

#[derive(Debug)]
pub struct Reading {
    pub status: StatusSnapshot,
    pub preset: Preset,
    pub threshold: f32,
    pub boosting: bool,
    pub failed: bool,
}

pub fn connected(s: &StatusSnapshot) -> bool {
    s.ok && s.helper && s.smc_available && s.smc_writable && !s.fans.is_empty()
}

pub fn adjustable(s: &StatusSnapshot) -> bool {
    connected(s) && s.temps.exhaust_c.is_some_and(f32::is_finite) && !s.exhaust_curve.is_empty()
}

pub struct Control {
    path: PathBuf,
    profiles: Profiles,
    boost_until: Option<Duration>,
}

impl Control {
    pub fn load(path: PathBuf) -> Self {
        let mut profiles: Profiles = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // Upgrade both sides of an interrupted v5 write in memory. A legacy
        // 46° Auto profile has no manual override to preserve.
        for p in profiles.selected.iter_mut().chain(&mut profiles.previous) {
            if p.preset.is_none() {
                p.preset = Some(p.selection());
                if p.preset == Some(Preset::Automatic) {
                    p.custom.advance = true;
                }
            }
        }
        Self {
            path,
            profiles,
            boost_until: None,
        }
    }

    pub fn needs_boost_cleanup(&self) -> bool {
        // The timer can be gone after a lost acknowledgement. Recheck either
        // side of the journal against the helper before exiting.
        self.profiles
            .selected
            .iter()
            .chain(&self.profiles.previous)
            .any(|p| p.peak.is_some())
    }

    pub fn for_user() -> Self {
        let path = crate::config::Config::path().with_file_name("panel-v5.json");
        Self::load(path)
    }

    fn saved_adjustment(&self, current: Option<&Profile>) -> Adjustment {
        // An external curve is a new baseline, not an edit to the slider.
        current
            .or(self.profiles.selected.as_ref())
            .map(|p| p.custom)
            .filter(|c| (42.0..=50.0).contains(&c.threshold))
            .unwrap_or(Adjustment {
                threshold: CENTER,
                advance: true,
            })
    }

    fn reading(&self, status: StatusSnapshot, failed: bool) -> Reading {
        let p = self.profiles.matching(&status);
        let preset = p.map_or(Preset::Automatic, Profile::selection);
        let threshold = self.saved_adjustment(p).threshold;
        let boosting = status.mode == "screen"
            && preset == Preset::Cooling
            && p.is_some_and(|p| p.peak.is_some())
            && self.boost_until.is_some_and(|t| elapsed() < t)
            && status.temps.exhaust_c.is_some_and(|t| t > COOL_THRESHOLD)
            && status.holding_manual
            && connected(&status);
        Reading {
            status,
            preset,
            threshold,
            boosting,
            failed,
        }
    }

    /// Called serially on the I/O worker. Re-read before any write and after a
    /// failed write. A lost acknowledgement is not proof of a rollback.
    pub fn refresh(
        &mut self,
        request: impl Fn(&Request) -> StatusSnapshot,
        change: Option<Change>,
        quitting: bool,
    ) -> Reading {
        let mut s = request(&Request::status_summary());
        if !connected(&s) {
            return self.reading(s, change.is_some());
        }
        let current = self.profiles.matching(&s).cloned();
        // Resolve a transaction left over after an interrupted write. Once
        // acknowledged, an old boost curve must never trigger a later restore.
        // Leave a staged but inactive curve in the journal until the
        // corresponding mode/curve pair can be confirmed.
        if self.profiles.previous.is_some() && current.as_ref().is_some_and(|p| p.matches(&s)) {
            self.confirm(current.clone());
        }
        let prior = current.unwrap_or_else(|| {
            let mut p = Profile::baseline(s.exhaust_curve.clone());
            p.custom = self.saved_adjustment(None);
            p
        });
        let mut profile = prior.clone();
        let screen = s.mode == "screen";
        let mut begin_boost = false;
        match change {
            Some(Change::System) => {
                let ack = request(&Request::mode(Mode::Auto));
                if !connected(&ack) || ack.mode != "auto" {
                    return self.reading(request(&Request::status_summary()), true);
                }
                s = ack;
                if profile.peak.is_none() || !profile.matches(&s) {
                    return self.reading(s, false);
                }
                profile.peak = None;
            }
            Some(action @ (Change::Select(_) | Change::Edit(_))) => {
                if !adjustable(&s) {
                    return self.reading(s, true);
                }
                let next = match action {
                    Change::Select(preset) => preset,
                    Change::Edit(value) if value.is_finite() => {
                        profile.custom.threshold = (value.clamp(42., 50.) * 2.).round() / 2.;
                        Preset::Custom
                    }
                    _ => return self.reading(s, true),
                };
                let entering =
                    next == Preset::Cooling && !(screen && profile.selection() == Preset::Cooling);
                profile.preset = Some(next);
                profile.peak = None;
                if entering && s.temps.exhaust_c.is_some_and(|v| v > COOL_THRESHOLD) {
                    profile.peak = s.fans.iter().map(|f| f.max_rpm).max();
                    begin_boost = profile.peak.is_some();
                }
            }
            None => {
                if profile.peak.is_none() {
                    self.boost_until = None;
                    return self.reading(s, false);
                }
                if !quitting
                    && screen
                    && self.boost_until.is_some_and(|t| elapsed() < t)
                    && s.temps.exhaust_c.is_some_and(|v| v > COOL_THRESHOLD)
                {
                    return self.reading(s, false);
                }
                // Also settle an interrupted boost after reconnect/relaunch.
                // An externally edited curve never matches, so is left alone.
                profile.peak = None;
            }
        }
        let apply_screen = matches!(change, Some(Change::Select(_) | Change::Edit(_)));
        let Ok(curve) = profile.spec() else {
            return self.reading(s, true);
        };
        let pending = Profiles {
            selected: Some(profile.clone()),
            // Include a fallback for the first write, too.
            previous: Some(prior),
        };
        if self.profiles != pending {
            if let Err(e) = pending.save(&self.path) {
                eprintln!("fanbar panel: {e}");
                return self.reading(s, true);
            }
            self.profiles = pending;
        }
        self.boost_until = begin_boost.then(|| elapsed().saturating_add(BOOST_LIMIT));
        if curve != s.exhaust_curve {
            let ack = request(&Request::exhaust_curve(&curve));
            if !connected(&ack) || ack.exhaust_curve != curve || ack.mode != s.mode {
                self.boost_until = None;
                return self.reading(request(&Request::status_summary()), true);
            }
            s = ack;
        }
        if apply_screen && !screen {
            s = request(&Request::mode(Mode::Screen));
        }
        if !connected(&s)
            || s.exhaust_curve != curve
            || (apply_screen && (s.mode != "screen" || !s.holding_manual))
        {
            self.boost_until = None;
            return self.reading(request(&Request::status_summary()), true);
        }
        if self.profiles.previous.is_some() {
            self.confirm(Some(profile));
        }
        self.reading(s, false)
    }

    fn confirm(&mut self, selected: Option<Profile>) {
        self.profiles = Profiles {
            selected,
            previous: None,
        };
        if let Err(e) = self.profiles.save(&self.path) {
            // The on-disk journal still has both candidates for restart.
            eprintln!("fanbar panel: {e}");
        }
    }
}

#[cfg(test)]
mod tests;
