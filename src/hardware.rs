//! Fan discovery, mode switching, Ftst unlock, and restore-to-auto.

use crate::curve::clamp_rpm;
use crate::smc::{SmcError, SmcIo};

#[derive(Debug, Clone, PartialEq)]
pub struct FanState {
    pub id: u8,
    pub name: String,
    pub rpm: u32,
    pub min_rpm: u32,
    pub max_rpm: u32,
    pub target_rpm: u32,
    pub mode: u8,
}

pub fn fan_count(smc: &dyn SmcIo) -> u8 {
    smc.read_u32("FNum").unwrap_or(0).min(8) as u8
}

pub fn read_fans(smc: &dyn SmcIo) -> Vec<FanState> {
    read_fans_cached(&mut FanMetaCache::default(), smc)
}

/// Fan facts that never change while one SMC connection is open. Only values
/// the SMC actually returned are kept; a failed read is retried next time.
#[derive(Debug, Default)]
pub struct FanMetaCache {
    count: Option<u8>,
    fans: Vec<FanMeta>,
}

#[derive(Debug, Default, Clone)]
struct FanMeta {
    min_rpm: Option<u32>,
    max_rpm: Option<u32>,
    mode_key: Option<String>,
}

/// Read every fan, taking the static values from `cache` once it is filled.
/// `F{id}Md` is always read live: firmware resets it on wake.
pub fn read_fans_cached(cache: &mut FanMetaCache, smc: &dyn SmcIo) -> Vec<FanState> {
    let count = cache.count.unwrap_or_else(|| fan_count(smc));
    if count > 0 {
        cache.count = Some(count);
    }
    cache.fans.resize_with(count as usize, FanMeta::default);
    (0..count)
        .zip(&mut cache.fans)
        .filter_map(|(id, meta)| read_fan_cached(meta, smc, id))
        .collect()
}

pub fn read_fan(smc: &dyn SmcIo, id: u8) -> Option<FanState> {
    read_fan_cached(&mut FanMeta::default(), smc, id)
}

fn read_fan_cached(meta: &mut FanMeta, smc: &dyn SmcIo, id: u8) -> Option<FanState> {
    let rpm = read_rpm(smc, id, "Ac")?;
    if meta.min_rpm.is_none() {
        meta.min_rpm = read_rpm(smc, id, "Mn");
    }
    if meta.max_rpm.is_none() {
        meta.max_rpm = read_rpm(smc, id, "Mx");
    }
    if meta.mode_key.is_none() {
        meta.mode_key = mode_key(smc, id);
    }
    let mode = meta
        .mode_key
        .as_deref()
        .and_then(|key| smc.read_u32(key).ok())
        .unwrap_or(0) as u8;
    Some(FanState {
        id,
        name: fan_name(id),
        rpm,
        min_rpm: meta.min_rpm.unwrap_or(1200),
        max_rpm: meta.max_rpm.unwrap_or(6000),
        target_rpm: read_rpm(smc, id, "Tg").unwrap_or(rpm),
        mode,
    })
}

fn read_rpm(smc: &dyn SmcIo, id: u8, suffix: &str) -> Option<u32> {
    let value = smc.read_f32(&format!("F{id}{suffix}")).ok()?;
    Some(value.round().max(0.0) as u32)
}

fn fan_name(id: u8) -> String {
    match id {
        0 => "Left".into(),
        1 => "Right".into(),
        n => format!("Fan {n}"),
    }
}

pub fn mode_key(smc: &dyn SmcIo, id: u8) -> Option<String> {
    let upper = format!("F{id}Md");
    if smc.exists(&upper) {
        return Some(upper);
    }
    let lower = format!("F{id}md");
    if smc.exists(&lower) {
        return Some(lower);
    }
    None
}

pub fn read_mode(smc: &dyn SmcIo, id: u8) -> Result<u8, SmcError> {
    let key = mode_key(smc, id).ok_or(SmcError::KeyNotFound)?;
    Ok(smc.read_u32(&key)? as u8)
}

/// Try to enter manual mode. Returns `Ok(true)` when the fan is in mode 1.
/// On M3/M4 a failed write triggers `Ftst=1`; later ticks retry.
pub fn ensure_manual(smc: &mut dyn SmcIo, id: u8) -> Result<bool, SmcError> {
    if !smc.writable() {
        return Err(SmcError::NotPrivileged);
    }
    if let Some(key) = mode_key(smc, id) {
        if smc.read_u32(&key).ok() == Some(1) {
            return Ok(true);
        }
        match smc.write_u8(&key, 1) {
            Ok(()) => return Ok(true),
            Err(SmcError::SmcStatus(0x82)) | Err(SmcError::NotWritable) | Err(_) => {
                let _ = unlock_thermal_manager(smc);
                if smc.write_u8(&key, 1).is_ok() {
                    return Ok(true);
                }
                return Ok(false);
            }
        }
    }
    // Intel fallback: FS! bitmask.
    if smc.exists("FS! ") {
        let current = smc.read_u32("FS! ").unwrap_or(0);
        let bit = 1u32 << id;
        smc.write_f32("FS! ", (current | bit) as f32)?;
        return Ok(true);
    }
    Ok(false)
}

pub fn unlock_thermal_manager(smc: &mut dyn SmcIo) -> Result<(), SmcError> {
    if smc.exists("Ftst") {
        smc.write_u8("Ftst", 1)?;
    }
    Ok(())
}

pub fn set_target_rpm(
    smc: &mut dyn SmcIo,
    fan: &FanState,
    requested: u32,
) -> Result<u32, SmcError> {
    let rpm = clamp_rpm(requested, fan.min_rpm, fan.max_rpm);
    smc.write_f32(&format!("F{}Tg", fan.id), rpm as f32)?;
    Ok(rpm)
}

pub fn apply_manual_rpm(smc: &mut dyn SmcIo, requested: u32) -> Result<Vec<u32>, SmcError> {
    let mut fans = read_fans(smc);
    apply_rpm_with_fans(smc, &mut fans, requested)
}

pub fn apply_max(smc: &mut dyn SmcIo) -> Result<Vec<u32>, SmcError> {
    let mut fans = read_fans(smc);
    apply_max_with_fans(smc, &mut fans)
}

/// Drive every fan to `requested`, using a reading taken this tick.
pub fn apply_rpm_with_fans(
    smc: &mut dyn SmcIo,
    fans: &mut [FanState],
    requested: u32,
) -> Result<Vec<u32>, SmcError> {
    apply_with_fans(smc, fans, |_| requested)
}

pub fn apply_max_with_fans(
    smc: &mut dyn SmcIo,
    fans: &mut [FanState],
) -> Result<Vec<u32>, SmcError> {
    apply_with_fans(smc, fans, |fan| fan.max_rpm)
}

/// A fan already in manual mode at its target is left alone. `fans` must be a
/// live reading, so a fan that firmware took back (mode 0) is always rewritten.
/// On success `fans` is updated to what was written.
fn apply_with_fans(
    smc: &mut dyn SmcIo,
    fans: &mut [FanState],
    requested: impl Fn(&FanState) -> u32,
) -> Result<Vec<u32>, SmcError> {
    if fans.is_empty() {
        return Err(SmcError::Unavailable);
    }
    let mut applied = Vec::new();
    for fan in fans {
        let rpm = clamp_rpm(requested(fan), fan.min_rpm, fan.max_rpm);
        if fan.mode != 1 || fan.target_rpm != rpm {
            if ensure_manual(smc, fan.id)? {
                fan.mode = 1;
            }
            fan.target_rpm = set_target_rpm(smc, fan, rpm)?;
        }
        applied.push(rpm);
    }
    Ok(applied)
}

/// Restore macOS automatic fan control. Safe to call when SMC is absent.
pub fn restore_auto(smc: &mut dyn SmcIo) {
    if !smc.available() {
        return;
    }
    let count = fan_count(smc).max(2);
    for id in 0..count {
        if let Some(key) = mode_key(smc, id) {
            let _ = smc.write_u8(&key, 0);
        }
        let _ = smc.write_f32(&format!("F{id}Tg"), 0.0);
    }
    if smc.exists("FS! ") {
        let _ = smc.write_f32("FS! ", 0.0);
    }
    if smc.exists("Ftst") {
        let _ = smc.write_u8("Ftst", 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smc::MockSmc;

    #[test]
    fn reads_dual_fan_mock() {
        let smc = MockSmc::apple_silicon_dual_fan();
        let fans = read_fans(&smc);
        assert_eq!(fans.len(), 2);
        assert_eq!(fans[0].name, "Left");
        assert_eq!(fans[1].min_rpm, 1200);
        assert_eq!(fans[0].max_rpm, 5500);
    }

    #[test]
    fn manual_rpm_is_clamped_and_never_zero() {
        let mut smc = MockSmc::apple_silicon_dual_fan();
        let applied = apply_manual_rpm(&mut smc, 0).unwrap();
        assert_eq!(applied, vec![1200, 1200]);
        assert_eq!(smc.get_flt("F0Tg"), Some(1200.0));
        assert_eq!(smc.get_u8("F0Md"), Some(1));
    }

    #[test]
    fn steady_state_skips_writes_but_a_mode_reset_is_retaken() {
        let mut smc = MockSmc::apple_silicon_dual_fan();
        let mut cache = FanMetaCache::default();
        let mut fans = read_fans_cached(&mut cache, &smc);
        apply_rpm_with_fans(&mut smc, &mut fans, 3000).unwrap();
        assert_eq!((fans[0].mode, fans[0].target_rpm), (1, 3000));

        smc.writes.clear();
        let mut fans = read_fans_cached(&mut cache, &smc);
        apply_rpm_with_fans(&mut smc, &mut fans, 3000).unwrap();
        assert!(smc.writes.is_empty(), "{:?}", smc.writes);

        // Wake: firmware clears only the mode; the target register survives.
        smc.write_u8("F1Md", 0).unwrap();
        smc.writes.clear();
        let mut fans = read_fans_cached(&mut cache, &smc);
        apply_rpm_with_fans(&mut smc, &mut fans, 3000).unwrap();
        assert_eq!(smc.get_u8("F1Md"), Some(1));
        let written: Vec<_> = smc.writes.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(written, ["F1Md", "F1Tg"]);
    }

    #[test]
    fn failed_limit_reads_are_not_cached() {
        let mut smc = MockSmc::apple_silicon_dual_fan();
        let limit = smc.keys.remove("F0Mx").unwrap();
        let mut cache = FanMetaCache::default();
        assert_eq!(read_fans_cached(&mut cache, &smc)[0].max_rpm, 6000);
        smc.keys.insert("F0Mx".into(), limit);
        assert_eq!(read_fans_cached(&mut cache, &smc)[0].max_rpm, 5500);
    }

    #[test]
    fn restore_auto_clears_mode_force_and_ftst() {
        let mut smc = MockSmc::apple_silicon_dual_fan();
        apply_manual_rpm(&mut smc, 3000).unwrap();
        smc.write_u8("Ftst", 1).unwrap();
        restore_auto(&mut smc);
        assert_eq!(smc.get_u8("F0Md"), Some(0));
        assert_eq!(smc.get_u8("F1Md"), Some(0));
        assert_eq!(smc.get_u8("Ftst"), Some(0));
        assert_eq!(smc.read_u32("FS! ").unwrap(), 0);
    }

    #[test]
    fn lowercase_mode_key_is_detected() {
        let mut smc = MockSmc::apple_silicon_dual_fan();
        smc.keys.remove("F0Md");
        smc.keys.remove("F1Md");
        smc.insert_u8("F0md", 3, true);
        smc.insert_u8("F1md", 3, true);
        assert_eq!(mode_key(&smc, 0).as_deref(), Some("F0md"));
        apply_manual_rpm(&mut smc, 2500).unwrap();
        assert_eq!(smc.get_u8("F0md"), Some(1));
    }
}
