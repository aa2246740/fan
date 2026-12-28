//! Persistent fanbar configuration.

use crate::curve::{
    Curve, DEFAULT_EXHAUST_CURVE, DEFAULT_FIN_CURVE, DEFAULT_HYSTERESIS_C, DEFAULT_SCREEN_CPU_CURVE,
};
use crate::engine::Mode;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub mode: Mode,
    pub cool_curve: Curve,
    pub quiet_curve: Curve,
    pub custom_curve: Option<Curve>,
    #[serde(default = "default_exhaust_curve")]
    pub exhaust_curve: Curve,
    #[serde(default = "default_fin_curve")]
    pub fin_curve: Curve,
    #[serde(default = "default_screen_cpu_curve")]
    pub screen_cpu_curve: Curve,
    pub manual_rpm: Option<u32>,
    pub hysteresis_c: f32,
}

fn default_exhaust_curve() -> Curve {
    Curve::parse(DEFAULT_EXHAUST_CURVE).expect("exhaust curve")
}
fn default_fin_curve() -> Curve {
    Curve::parse(DEFAULT_FIN_CURVE).expect("fin curve")
}
fn default_screen_cpu_curve() -> Curve {
    Curve::parse(DEFAULT_SCREEN_CPU_CURVE).expect("screen cpu curve")
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: Mode::Auto,
            cool_curve: Curve::cool(),
            quiet_curve: Curve::quiet(),
            custom_curve: None,
            exhaust_curve: Curve::exhaust(),
            fin_curve: Curve::fin(),
            screen_cpu_curve: Curve::screen_cpu(),
            manual_rpm: None,
            hysteresis_c: DEFAULT_HYSTERESIS_C,
        }
    }
}

impl Config {
    pub fn for_tests() -> Self {
        Self::default()
    }

    pub fn path() -> PathBuf {
        if let Ok(override_path) = std::env::var("FANBAR_CONFIG") {
            return PathBuf::from(override_path);
        }
        if unsafe { libc::geteuid() } == 0 {
            let system = PathBuf::from("/Library/Application Support/fanbar/config.json");
            if system.exists() {
                return system;
            }
            if let Ok(user) = std::env::var("SUDO_USER") {
                return PathBuf::from(format!(
                    "/Users/{user}/Library/Application Support/fanbar/config.json"
                ));
            }
            return system;
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home).join("Library/Application Support/fanbar/config.json")
    }

    pub fn load() -> Result<Self, String> {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::path())
    }

    /// Replace the file atomically: a crash mid-write must not leave a truncated
    /// config, which would load as defaults (Auto).
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        let mut file = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&tmp, path).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn roundtrip_config_json() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("fanbar-config-{stamp}.json"));
        std::env::set_var("FANBAR_CONFIG", &path);
        let config = Config {
            mode: Mode::Cool,
            custom_curve: Some(Curve::parse("55:2200,65:3000").unwrap()),
            exhaust_curve: Curve::parse("38:1600,42:2200,46:3000,50:4000").unwrap(),
            ..Config::default()
        };
        config.save().unwrap();
        let loaded = Config::load().unwrap();
        assert_eq!(loaded.mode, Mode::Cool);
        assert_eq!(loaded.custom_curve.unwrap().spec(), "55:2200,65:3000");
        assert_eq!(
            loaded.exhaust_curve.spec(),
            "38:1600,42:2200,46:3000,50:4000"
        );
        let _ = fs::remove_file(path);
        std::env::remove_var("FANBAR_CONFIG");
    }

    #[test]
    fn save_replaces_file_atomically_and_corrupt_file_is_an_error() {
        let dir = std::env::temp_dir().join(format!("fanbar-config-dir-{}", std::process::id()));
        let path = dir.join("config.json");
        let config = Config {
            mode: Mode::Screen,
            exhaust_curve: Curve::parse("35:1800,38:2600,42:3600,46:4300").unwrap(),
            ..Config::default()
        };
        config.save_to(&path).unwrap();
        config.save_to(&path).unwrap();
        let loaded = Config::load_from(&path).unwrap();
        assert_eq!(loaded.mode, Mode::Screen);
        assert_eq!(
            loaded.exhaust_curve.spec(),
            "35:1800,38:2600,42:3600,46:4300"
        );
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            1,
            "temp file left behind"
        );

        fs::write(&path, "{\"mode\": \"scr").unwrap();
        assert!(Config::load_from(&path).is_err());
        let _ = fs::remove_dir_all(dir);
    }
}
