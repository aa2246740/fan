//! Apple Silicon temperature sensors via IOHIDEventSystem, with SMC fallback.

use crate::smc::{LiveSmc, SmcIo};
use serde::{Deserialize, Serialize};
use std::ffi::c_void;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensorKind {
    CpuPcore,
    CpuEcore,
    Cpu,
    Gpu,
    Soc,
    Battery,
    Ambient,
    Exhaust,
    Fin,
    PalmRest,
    Other,
}

pub const EXHAUST_KEYS: [&str; 3] = ["TaLP", "TaRF", "TaTP"];
pub const FIN_KEYS: [&str; 2] = ["Th01", "Th02"];
pub const PALM_KEYS: [&str; 2] = ["Ts0P", "Ts1P"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SensorReading {
    pub name: String,
    pub celsius: f32,
    pub kind: SensorKind,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ThermalSnapshot {
    pub sensors: Vec<SensorReading>,
    pub cpu_max: Option<f32>,
    pub cpu_avg: Option<f32>,
    pub gpu: Option<f32>,
    pub soc: Option<f32>,
    pub battery: Option<f32>,
    pub ambient: Option<f32>,
    pub control_temp: Option<f32>,
    pub exhaust_c: Option<f32>,
    pub fin_c: Option<f32>,
    #[serde(rename = "TaLP")]
    pub ta_lp: Option<f32>,
    #[serde(rename = "TaRF")]
    pub ta_rf: Option<f32>,
    #[serde(rename = "TaTP")]
    pub ta_tp: Option<f32>,
    #[serde(rename = "Th01")]
    pub th01: Option<f32>,
    #[serde(rename = "Th02")]
    pub th02: Option<f32>,
    /// Surface temperature where the palms rest.
    #[serde(default)]
    pub palm_c: Option<f32>,
    #[serde(default, rename = "Ts0P")]
    pub ts0p: Option<f32>,
    #[serde(default, rename = "Ts1P")]
    pub ts1p: Option<f32>,
}

impl ThermalSnapshot {
    pub fn from_readings(sensors: Vec<SensorReading>) -> Self {
        let cpu: Vec<f32> = sensors
            .iter()
            .filter(|s| {
                matches!(
                    s.kind,
                    SensorKind::Cpu | SensorKind::CpuPcore | SensorKind::CpuEcore
                )
            })
            .map(|s| s.celsius)
            .collect();
        let cpu_max = max_opt(&cpu);
        let cpu_avg = avg_opt(&cpu);
        let gpu = first_or_max(&sensors, SensorKind::Gpu);
        let soc = first_or_max(&sensors, SensorKind::Soc).or(cpu_max);
        let battery = first_or_max(&sensors, SensorKind::Battery);
        let ambient = first_or_max(&sensors, SensorKind::Ambient);
        let ta_lp = key_value(&sensors, "TaLP");
        let ta_rf = key_value(&sensors, "TaRF");
        let ta_tp = key_value(&sensors, "TaTP");
        let th01 = key_value(&sensors, "Th01");
        let th02 = key_value(&sensors, "Th02");
        let exhaust_c = max_opt(
            &[ta_lp, ta_rf, ta_tp]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>(),
        )
        .or_else(|| first_or_max(&sensors, SensorKind::Exhaust));
        let fin_c = max_opt(&[th01, th02].into_iter().flatten().collect::<Vec<_>>())
            .or_else(|| first_or_max(&sensors, SensorKind::Fin));
        let ts0p = key_value(&sensors, "Ts0P");
        let ts1p = key_value(&sensors, "Ts1P");
        // No fallback to `SensorKind::PalmRest`: on M1 Pro that kind also covers
        // Ts00..Ts06, which are ~50 C board sensors rather than the surface.
        let palm_c = max_opt(&[ts0p, ts1p].into_iter().flatten().collect::<Vec<_>>());
        let control_temp = [cpu_max, gpu, soc]
            .into_iter()
            .flatten()
            .fold(None, |acc: Option<f32>, v| {
                Some(acc.map_or(v, |a| a.max(v)))
            });
        Self {
            sensors,
            cpu_max,
            cpu_avg,
            gpu,
            soc,
            battery,
            ambient,
            control_temp,
            exhaust_c,
            fin_c,
            ta_lp,
            ta_rf,
            ta_tp,
            th01,
            th02,
            palm_c,
            ts0p,
            ts1p,
        }
    }

    pub fn key_celsius(&self, key: &str) -> Option<f32> {
        key_value(&self.sensors, key)
    }
}

fn max_opt(values: &[f32]) -> Option<f32> {
    values.iter().copied().reduce(f32::max)
}

fn avg_opt(values: &[f32]) -> Option<f32> {
    if values.is_empty() {
        None
    } else {
        Some(values.iter().sum::<f32>() / values.len() as f32)
    }
}

fn first_or_max(sensors: &[SensorReading], kind: SensorKind) -> Option<f32> {
    max_opt(
        &sensors
            .iter()
            .filter(|s| s.kind == kind)
            .map(|s| s.celsius)
            .collect::<Vec<_>>(),
    )
}

fn key_value(sensors: &[SensorReading], key: &str) -> Option<f32> {
    sensors
        .iter()
        .find(|s| s.name == key)
        .map(|s| s.celsius)
        .filter(|v| plausible_celsius(*v))
}

pub fn classify_sensor(name: &str) -> SensorKind {
    let n = name.to_ascii_lowercase();
    if n.contains("pacc") || n.contains("p-core") || n.contains("p core") {
        SensorKind::CpuPcore
    } else if n.contains("eacc") || n.contains("e-core") || n.contains("e core") {
        SensorKind::CpuEcore
    } else if n.contains("gpu") {
        SensorKind::Gpu
    } else if n.contains("battery") || n.contains("gas gauge") || n.contains("batt") {
        SensorKind::Battery
    } else if n.contains("ambient") || n.contains("airport") {
        SensorKind::Ambient
    } else if n.contains("soc") || n.contains("pmu tdie") || n.contains("tdie") {
        SensorKind::Soc
    } else if n.contains("cpu") || n.contains("pmu tdev") {
        SensorKind::Cpu
    } else {
        SensorKind::Other
    }
}

pub fn plausible_celsius(value: f32) -> bool {
    value.is_finite() && value > 0.0 && value < 125.0
}

pub trait SensorSource {
    fn read_thermals(&self) -> ThermalSnapshot;
}

/// Thermal readings for the control loop, which owns the SMC connection.
pub trait ControlSensors<S> {
    /// Everything fan control and the menu bar need.
    fn read_fast(&mut self, smc: &S) -> ThermalSnapshot;
    /// Every sensor the machine exposes.
    fn read_full(&mut self, smc: &S) -> ThermalSnapshot;
    /// The SMC connection was replaced.
    fn reset(&mut self) {}
}

/// Sources that do not need the engine's SMC connection (mocks, `LiveSensors`).
impl<S, T: SensorSource> ControlSensors<S> for T {
    fn read_fast(&mut self, _smc: &S) -> ThermalSnapshot {
        self.read_thermals()
    }

    fn read_full(&mut self, _smc: &S) -> ThermalSnapshot {
        self.read_thermals()
    }
}

/// Reads through the control loop's SMC connection and reuses everything that
/// is expensive to set up: the key list and the HID client.
#[derive(Default)]
pub struct LiveSensorReader {
    keys: Option<TempKeys>,
    hid: PersistentHid,
    /// Whether SMC alone covers what HID reports. `None` until first checked.
    smc_only: Option<bool>,
}

struct TempKeys {
    all: Vec<String>,
    fast: Vec<String>,
}

impl TempKeys {
    /// Keys are kept even if they read 0 right now: a powered-down core or GPU
    /// must not be ignored for the rest of the session.
    fn enumerate(smc: &LiveSmc) -> Option<Self> {
        let listed = smc.list_keys();
        if listed.is_empty() {
            return None;
        }
        let mut all: Vec<String> = Vec::new();
        for key in listed
            .into_iter()
            .filter(|key| key.starts_with('T'))
            .chain(forced_keys().map(String::from))
        {
            if !all.contains(&key) && smc.read_f32(&key).is_ok() {
                all.push(key);
            }
        }
        let fast = fast_keys(&all);
        Some(Self { all, fast })
    }
}

/// The subset of `all` that feeds an aggregate used for control or display.
fn fast_keys(all: &[String]) -> Vec<String> {
    let named_fin = all.iter().any(|key| FIN_KEYS.contains(&key.as_str()));
    all.iter()
        .filter(|key| match classify_smc_key(key) {
            SensorKind::Cpu | SensorKind::Gpu | SensorKind::Battery | SensorKind::Exhaust => true,
            SensorKind::Fin => !named_fin || FIN_KEYS.contains(&key.as_str()),
            _ => PALM_KEYS.contains(&key.as_str()),
        })
        .cloned()
        .collect()
}

impl LiveSensorReader {
    /// `None` when the key list could not be read; it is retried next time.
    fn keys(&mut self, smc: &LiveSmc) -> Option<&TempKeys> {
        if self.keys.is_none() {
            self.keys = TempKeys::enumerate(smc);
        }
        self.keys.as_ref()
    }
}

impl ControlSensors<LiveSmc> for LiveSensorReader {
    fn read_fast(&mut self, smc: &LiveSmc) -> ThermalSnapshot {
        if self.smc_only.is_none() {
            return self.read_full(smc);
        }
        let readings = match self.keys(smc) {
            Some(keys) => read_smc_keys(smc, keys.fast.iter().map(String::as_str)),
            None => read_smc_keys(smc, fallback_keys()),
        };
        let snapshot = ThermalSnapshot::from_readings(readings);
        if self.smc_only == Some(true) && snapshot.cpu_max.is_some() {
            return snapshot;
        }
        ThermalSnapshot::from_readings(merge_readings(self.hid.read(), snapshot.sensors))
    }

    fn read_full(&mut self, smc: &LiveSmc) -> ThermalSnapshot {
        let (all, fast) = match self.keys(smc) {
            Some(keys) => {
                let all = read_smc_keys(smc, keys.all.iter().map(String::as_str));
                let fast = all
                    .iter()
                    .filter(|r| keys.fast.contains(&r.name))
                    .cloned()
                    .collect();
                (all, fast)
            }
            None => {
                let all = read_smc_keys(smc, fallback_keys());
                (all.clone(), all)
            }
        };
        let hid = self.hid.read();
        let fast = ThermalSnapshot::from_readings(fast);
        // Later full reads can only withdraw the shortcut, never grant it.
        if self.keys.is_some() {
            let covers = smc_covers_hid(&fast, &hid);
            self.smc_only = Some(self.smc_only.unwrap_or(true) && covers);
        }
        let mut snapshot = ThermalSnapshot::from_readings(merge_readings(hid, all));
        if self.smc_only == Some(true) {
            // Same meaning as in `read_fast`: cooler HID die sensors would
            // otherwise make the average jump between the two.
            snapshot.cpu_avg = fast.cpu_avg;
        }
        snapshot
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// True when dropping `hid` loses nothing: SMC reports CPU, GPU, and exhaust,
/// and no HID sensor is hotter than its SMC counterpart beyond read noise.
fn smc_covers_hid(smc: &ThermalSnapshot, hid: &[SensorReading]) -> bool {
    const NOISE_C: f32 = 1.0;
    let (Some(cpu), Some(gpu), Some(control)) = (smc.cpu_max, smc.gpu, smc.control_temp) else {
        return false;
    };
    smc.exhaust_c.is_some()
        && hid.iter().all(|r| {
            let limit = match r.kind {
                SensorKind::CpuPcore | SensorKind::CpuEcore => cpu,
                SensorKind::Gpu => gpu,
                SensorKind::Cpu | SensorKind::Soc => control,
                _ => return true,
            };
            r.celsius <= limit + NOISE_C
        })
}

/// HID readings win when both sources use the same name.
fn merge_readings(mut hid: Vec<SensorReading>, smc: Vec<SensorReading>) -> Vec<SensorReading> {
    for reading in smc {
        if !hid.iter().any(|existing| existing.name == reading.name) {
            hid.push(reading);
        }
    }
    hid
}

#[derive(Debug, Default, Clone)]
pub struct LiveSensors;

impl SensorSource for LiveSensors {
    fn read_thermals(&self) -> ThermalSnapshot {
        // Exhaust / fin / palm-rest keys live on AppleSMC even when HID CPU
        // sensors are present, so always merge SMC temperatures by key name.
        ThermalSnapshot::from_readings(merge_readings(
            read_hid_temperatures(),
            read_smc_temperatures(),
        ))
    }
}

#[derive(Debug, Clone)]
pub struct MockSensors {
    pub snapshot: ThermalSnapshot,
}

impl MockSensors {
    pub fn with_control_temp(temp: f32) -> Self {
        Self::with_screen_temps(temp, None, None)
    }

    pub fn with_screen_temps(cpu: f32, exhaust: Option<f32>, fin: Option<f32>) -> Self {
        let mut sensors = vec![
            SensorReading {
                name: "pACC MTR Temp Sensor0".into(),
                celsius: cpu,
                kind: SensorKind::CpuPcore,
            },
            SensorReading {
                name: "eACC MTR Temp Sensor0".into(),
                celsius: cpu - 2.0,
                kind: SensorKind::CpuEcore,
            },
            SensorReading {
                name: "GPU MTR Temp Sensor0".into(),
                celsius: cpu - 4.0,
                kind: SensorKind::Gpu,
            },
            SensorReading {
                name: "gas gauge battery".into(),
                celsius: 31.0,
                kind: SensorKind::Battery,
            },
        ];
        if let Some(exhaust) = exhaust {
            sensors.push(SensorReading {
                name: "TaLP".into(),
                celsius: exhaust - 0.3,
                kind: SensorKind::Exhaust,
            });
            sensors.push(SensorReading {
                name: "TaRF".into(),
                celsius: exhaust,
                kind: SensorKind::Exhaust,
            });
            sensors.push(SensorReading {
                name: "TaTP".into(),
                celsius: exhaust - 0.1,
                kind: SensorKind::Exhaust,
            });
        }
        if let Some(fin) = fin {
            sensors.push(SensorReading {
                name: "Th01".into(),
                celsius: fin - 1.0,
                kind: SensorKind::Fin,
            });
            sensors.push(SensorReading {
                name: "Th02".into(),
                celsius: fin,
                kind: SensorKind::Fin,
            });
        }
        Self {
            snapshot: ThermalSnapshot::from_readings(sensors),
        }
    }
}

impl SensorSource for MockSensors {
    fn read_thermals(&self) -> ThermalSnapshot {
        self.snapshot.clone()
    }
}

pub fn read_hid_temperatures() -> Vec<SensorReading> {
    PersistentHid::default().read()
}

pub fn read_smc_temperatures() -> Vec<SensorReading> {
    let Ok(smc) = LiveSmc::open() else {
        return Vec::new();
    };
    match TempKeys::enumerate(&smc) {
        Some(keys) => read_smc_keys(&smc, keys.all.iter().map(String::as_str)),
        None => read_smc_keys(&smc, fallback_keys()),
    }
}

/// Always probed, even if enumeration missed them.
fn forced_keys() -> impl Iterator<Item = &'static str> {
    EXHAUST_KEYS
        .into_iter()
        .chain(FIN_KEYS)
        .chain(PALM_KEYS)
        .chain(["TB0T", "TB1T", "TB2T", "TG0P", "TG0D"])
}

/// Known keys for when enumeration fails.
fn fallback_keys() -> impl Iterator<Item = &'static str> {
    forced_keys().chain([
        "TC0P", "TC0E", "TC0F", "TCXC", "TA0P", "TW0P", "Tp00", "Te00",
    ])
}

fn read_smc_keys<'a>(smc: &LiveSmc, keys: impl Iterator<Item = &'a str>) -> Vec<SensorReading> {
    keys.filter_map(|key| {
        let celsius = smc.read_f32(key).ok().filter(|v| plausible_celsius(*v))?;
        Some(SensorReading {
            name: key.into(),
            celsius,
            kind: classify_smc_key(key),
        })
    })
    .collect()
}

pub fn classify_smc_key(key: &str) -> SensorKind {
    match key {
        "TaLP" | "TaRF" | "TaTP" => SensorKind::Exhaust,
        "Th01" | "Th02" => SensorKind::Fin,
        "Ts0P" | "Ts1P" => SensorKind::PalmRest,
        _ => match key.as_bytes().get(1).copied() {
            Some(b'C') | Some(b'c') => SensorKind::Cpu,
            Some(b'G') | Some(b'g') => SensorKind::Gpu,
            Some(b'B') | Some(b'b') => SensorKind::Battery,
            Some(b'A') | Some(b'a') => SensorKind::Ambient,
            Some(b'p') | Some(b'e') => SensorKind::Cpu,
            Some(b'h') => SensorKind::Fin,
            Some(b's') => SensorKind::PalmRest,
            _ => SensorKind::Other,
        },
    }
}

/// Decode verified M1 Pro `flt ` exhaust/fin keys from any SMC backend.
pub fn read_flt_key(smc: &dyn SmcIo, key: &str) -> Option<f32> {
    let value = smc.read_value(key).ok()?;
    if value.type_str() != "flt " {
        return value.decode_f32().ok().filter(|v| plausible_celsius(*v));
    }
    value.decode_f32().ok().filter(|v| plausible_celsius(*v))
}

/// Keeps one HID client and its service list open across reads.
#[derive(Default)]
struct PersistentHid {
    #[cfg(target_os = "macos")]
    client: Option<hid::Client>,
}

impl PersistentHid {
    #[cfg(target_os = "macos")]
    fn read(&mut self) -> Vec<SensorReading> {
        if let Some(client) = &self.client {
            let readings = client.read();
            if !readings.is_empty() {
                return readings;
            }
            // The services went stale, e.g. across sleep. Reopen once.
        }
        self.client = hid::Client::open();
        let readings = self
            .client
            .as_ref()
            .map(hid::Client::read)
            .unwrap_or_default();
        if readings.is_empty() {
            self.client = None;
        }
        readings
    }

    #[cfg(not(target_os = "macos"))]
    fn read(&mut self) -> Vec<SensorReading> {
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod hid {
    use super::*;

    type CFTypeRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFNumberRef = *const c_void;
    type CFIndex = isize;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT32: i32 = 3;
    const HID_PAGE_APPLE_VENDOR: i32 = 0xff00;
    const HID_USAGE_TEMPERATURE: i32 = 5;
    const HID_EVENT_TEMPERATURE: i64 = 15;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFAllocatorDefault: CFAllocatorRef;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFStringCreateWithCString(
            alloc: CFAllocatorRef,
            c_str: *const u8,
            encoding: u32,
        ) -> CFStringRef;
        fn CFNumberCreate(
            alloc: CFAllocatorRef,
            the_type: i32,
            value_ptr: *const c_void,
        ) -> CFNumberRef;
        fn CFDictionaryCreate(
            allocator: CFAllocatorRef,
            keys: *const CFTypeRef,
            values: *const CFTypeRef,
            num_values: CFIndex,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;
        fn CFArrayGetCount(array: CFArrayRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(array: CFArrayRef, idx: CFIndex) -> CFTypeRef;
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut u8,
            buffer_size: CFIndex,
            encoding: u32,
        ) -> bool;
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOHIDEventSystemClientCreate(allocator: CFAllocatorRef) -> *const c_void;
        fn IOHIDEventSystemClientSetMatching(
            client: *const c_void,
            matches: CFDictionaryRef,
        ) -> i32;
        fn IOHIDEventSystemClientCopyServices(client: *const c_void) -> CFArrayRef;
        fn IOHIDServiceClientCopyProperty(service: *const c_void, key: CFStringRef) -> CFTypeRef;
        fn IOHIDServiceClientCopyEvent(
            service: *const c_void,
            event_type: i64,
            options: i32,
            timestamp: i64,
        ) -> *const c_void;
        fn IOHIDEventGetFloatValue(event: *const c_void, field: i32) -> f64;
    }

    unsafe fn cfstring(text: &str) -> CFStringRef {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        CFStringCreateWithCString(
            kCFAllocatorDefault,
            bytes.as_ptr(),
            K_CF_STRING_ENCODING_UTF8,
        )
    }

    unsafe fn cfnumber(value: i32) -> CFNumberRef {
        CFNumberCreate(
            kCFAllocatorDefault,
            K_CF_NUMBER_SINT32,
            &value as *const i32 as *const c_void,
        )
    }

    unsafe fn cfstring_to_rust(value: CFStringRef) -> Option<String> {
        if value.is_null() {
            return None;
        }
        let mut buf = [0u8; 256];
        if CFStringGetCString(
            value,
            buf.as_mut_ptr(),
            buf.len() as CFIndex,
            K_CF_STRING_ENCODING_UTF8,
        ) {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            Some(String::from_utf8_lossy(&buf[..end]).into_owned())
        } else {
            None
        }
    }

    /// An open HID event-system client and its temperature services.
    pub struct Client {
        client: *const c_void,
        /// Owns the service pointers in `services`.
        array: CFArrayRef,
        services: Vec<Service>,
    }

    struct Service {
        service: *const c_void,
        name: String,
        kind: SensorKind,
    }

    // SAFETY: the client is not scheduled on any run loop or queue, so nothing
    // ties it to the creating thread. It is not `Sync`; one thread uses it at a time.
    unsafe impl Send for Client {}

    impl Client {
        pub fn open() -> Option<Self> {
            unsafe {
                let client = IOHIDEventSystemClientCreate(kCFAllocatorDefault);
                if client.is_null() {
                    return None;
                }
                let keys = [cfstring("PrimaryUsagePage"), cfstring("PrimaryUsage")];
                let values = [
                    cfnumber(HID_PAGE_APPLE_VENDOR),
                    cfnumber(HID_USAGE_TEMPERATURE),
                ];
                let matching = CFDictionaryCreate(
                    kCFAllocatorDefault,
                    keys.as_ptr(),
                    values.as_ptr(),
                    2,
                    &kCFTypeDictionaryKeyCallBacks,
                    &kCFTypeDictionaryValueCallBacks,
                );
                IOHIDEventSystemClientSetMatching(client, matching);
                let array = IOHIDEventSystemClientCopyServices(client);
                let services = if array.is_null() {
                    Vec::new()
                } else {
                    named_services(array)
                };
                for owned in [matching, keys[0], keys[1], values[0], values[1]] {
                    if !owned.is_null() {
                        CFRelease(owned);
                    }
                }
                Some(Self {
                    client,
                    array,
                    services,
                })
            }
        }

        pub fn read(&self) -> Vec<SensorReading> {
            self.services
                .iter()
                .filter_map(|s| {
                    let celsius = unsafe { read_event(s.service) }?;
                    plausible_celsius(celsius).then(|| SensorReading {
                        name: s.name.clone(),
                        celsius,
                        kind: s.kind,
                    })
                })
                .collect()
        }
    }

    impl Drop for Client {
        fn drop(&mut self) {
            unsafe {
                if !self.array.is_null() {
                    CFRelease(self.array);
                }
                CFRelease(self.client);
            }
        }
    }

    unsafe fn named_services(array: CFArrayRef) -> Vec<Service> {
        let product = cfstring("Product");
        let mut services = Vec::new();
        for i in 0..CFArrayGetCount(array) {
            let service = CFArrayGetValueAtIndex(array, i);
            if service.is_null() {
                continue;
            }
            let name_ref = IOHIDServiceClientCopyProperty(service, product);
            let name = cfstring_to_rust(name_ref).unwrap_or_else(|| format!("hid-{i}"));
            if !name_ref.is_null() {
                CFRelease(name_ref);
            }
            services.push(Service {
                service,
                kind: classify_sensor(&name),
                name,
            });
        }
        CFRelease(product);
        services
    }

    unsafe fn read_event(service: *const c_void) -> Option<f32> {
        let event = IOHIDServiceClientCopyEvent(service, HID_EVENT_TEMPERATURE, 0, 0);
        if event.is_null() {
            return None;
        }
        let celsius = IOHIDEventGetFloatValue(event, (HID_EVENT_TEMPERATURE as i32) << 16) as f32;
        CFRelease(event);
        Some(celsius)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_m1_pro_sensor_names() {
        assert_eq!(
            classify_sensor("pACC MTR Temp Sensor0"),
            SensorKind::CpuPcore
        );
        assert_eq!(
            classify_sensor("eACC MTR Temp Sensor2"),
            SensorKind::CpuEcore
        );
        assert_eq!(classify_sensor("GPU MTR Temp Sensor1"), SensorKind::Gpu);
        assert_eq!(classify_sensor("gas gauge battery"), SensorKind::Battery);
        assert_eq!(classify_sensor("PMU tdie3"), SensorKind::Soc);
    }

    #[test]
    fn snapshot_aggregates_cpu_gpu_and_control_temp() {
        let snap = MockSensors::with_control_temp(72.0).snapshot;
        assert_eq!(snap.cpu_max, Some(72.0));
        assert_eq!(snap.cpu_avg, Some(71.0));
        assert_eq!(snap.gpu, Some(68.0));
        assert_eq!(snap.battery, Some(31.0));
        assert_eq!(snap.control_temp, Some(72.0));
    }

    #[test]
    fn classify_m1_pro_exhaust_and_fin_keys() {
        assert_eq!(classify_smc_key("TaLP"), SensorKind::Exhaust);
        assert_eq!(classify_smc_key("TaRF"), SensorKind::Exhaust);
        assert_eq!(classify_smc_key("TaTP"), SensorKind::Exhaust);
        assert_eq!(classify_smc_key("Th01"), SensorKind::Fin);
        assert_eq!(classify_smc_key("Th02"), SensorKind::Fin);
        assert_eq!(classify_smc_key("Tp00"), SensorKind::Cpu);
        assert_eq!(classify_smc_key("Te02"), SensorKind::Cpu);
        assert_eq!(classify_smc_key("TB0T"), SensorKind::Battery);
    }

    #[test]
    fn snapshot_exposes_exhaust_and_fin_maxima() {
        let snap = MockSensors::with_screen_temps(50.0, Some(44.05), Some(56.62)).snapshot;
        assert_eq!(snap.exhaust_c, Some(44.05));
        assert_eq!(snap.fin_c, Some(56.62));
        assert_eq!(snap.ta_rf, Some(44.05));
        assert_eq!(snap.th02, Some(56.62));
        assert!(snap.ta_lp.unwrap() < 44.05);
    }

    fn reading(name: &str, celsius: f32, kind: SensorKind) -> SensorReading {
        SensorReading {
            name: name.into(),
            celsius,
            kind,
        }
    }

    #[test]
    fn palm_temperature_ignores_internal_board_sensors() {
        let smc = |key: &str, celsius| reading(key, celsius, classify_smc_key(key));
        let board = smc("Ts06", 50.6);
        assert_eq!(board.kind, SensorKind::PalmRest);
        let snap = ThermalSnapshot::from_readings(vec![board.clone()]);
        assert_eq!(snap.palm_c, None);
        let snap =
            ThermalSnapshot::from_readings(vec![board, smc("Ts0P", 30.0), smc("Ts1P", 27.0)]);
        assert_eq!(snap.palm_c, Some(30.0));
        assert_eq!((snap.ts0p, snap.ts1p), (Some(30.0), Some(27.0)));
    }

    #[test]
    fn fast_keys_drop_sensors_no_aggregate_uses() {
        let keys = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let all = keys(&[
            "Tp01", "Te05", "Tg04", "TB0T", "TaLP", "TaLT", "Th00", "Th01", "Ts00", "Ts0P", "Tz11",
        ]);
        assert_eq!(
            fast_keys(&all),
            keys(&["Tp01", "Te05", "Tg04", "TB0T", "TaLP", "Th01", "Ts0P"])
        );
        // Without Th01/Th02 the fin temperature falls back to any fin sensor.
        assert_eq!(fast_keys(&keys(&["Th00"])), keys(&["Th00"]));
    }

    #[test]
    fn hid_is_skipped_only_when_smc_covers_it() {
        let smc = ThermalSnapshot::from_readings(vec![
            reading("Tp01", 70.0, SensorKind::Cpu),
            reading("Tg04", 55.0, SensorKind::Gpu),
            reading("TaLP", 41.0, SensorKind::Exhaust),
        ]);
        assert!(smc_covers_hid(&smc, &[]));
        let cooler_die = reading("PMU tdie1", 48.0, SensorKind::Soc);
        assert!(smc_covers_hid(&smc, &[cooler_die]));
        for hotter in [
            reading("pACC MTR Temp Sensor0", 75.0, SensorKind::CpuPcore),
            reading("GPU MTR Temp Sensor0", 60.0, SensorKind::Gpu),
            reading("PMU tdie1", 75.0, SensorKind::Soc),
        ] {
            assert!(!smc_covers_hid(&smc, &[hotter]));
        }
        let no_gpu = ThermalSnapshot::from_readings(vec![
            reading("Tp01", 70.0, SensorKind::Cpu),
            reading("TaLP", 41.0, SensorKind::Exhaust),
        ]);
        assert!(!smc_covers_hid(&no_gpu, &[]));
    }

    #[test]
    fn fast_and_full_live_reads_agree() {
        let Ok(smc) = LiveSmc::open() else { return };
        let mut reader = LiveSensorReader::default();
        let full = reader.read_full(&smc);
        let fast = reader.read_fast(&smc);
        assert_eq!(full.cpu_max.is_some(), fast.cpu_max.is_some());
        assert_eq!(full.exhaust_c.is_some(), fast.exhaust_c.is_some());
        assert_eq!(full.palm_c.is_some(), fast.palm_c.is_some());
        assert!(fast.sensors.len() <= full.sensors.len());
    }

    #[test]
    fn live_sensor_probe_never_panics() {
        let snap = LiveSensors.read_thermals();
        for reading in snap.sensors {
            assert!(plausible_celsius(reading.celsius));
        }
    }
}
