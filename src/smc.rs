//! AppleSMC user-client access and SMC data-type codecs.
//!
//! Opening or reading AppleSMC never panics: a missing service (common in
//! virtualized macOS) is reported as [`SmcError::Unavailable`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::fmt;
use std::mem::size_of;

/// Four-character SMC key, stored as big-endian FourCC bytes.
pub fn fourcc(key: &str) -> Result<u32, SmcError> {
    let bytes = key.as_bytes();
    if bytes.len() != 4 {
        return Err(SmcError::BadKey);
    }
    Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

pub fn fourcc_str(value: u32) -> String {
    String::from_utf8_lossy(&value.to_be_bytes()).into_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmcError {
    Unavailable,
    OpenFailed(i32),
    CallFailed(i32),
    NotPrivileged,
    KeyNotFound,
    NotWritable,
    BadKey,
    BadData,
    SmcStatus(u8),
    UnsupportedType(String),
}

impl fmt::Display for SmcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => write!(f, "AppleSMC is not available"),
            Self::OpenFailed(kr) => write!(f, "failed to open AppleSMC ({kr:#x})"),
            Self::CallFailed(kr) => write!(f, "AppleSMC call failed ({kr:#x})"),
            Self::NotPrivileged => write!(f, "SMC write requires root or the fanbar helper"),
            Self::KeyNotFound => write!(f, "SMC key not found"),
            Self::NotWritable => write!(f, "SMC key is not writable"),
            Self::BadKey => write!(f, "SMC key must be 4 characters"),
            Self::BadData => write!(f, "unexpected SMC payload"),
            Self::SmcStatus(code) => write!(f, "SMC firmware status {code:#x}"),
            Self::UnsupportedType(t) => write!(f, "unsupported SMC type {t:?}"),
        }
    }
}

impl std::error::Error for SmcError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInfo {
    pub size: u32,
    pub data_type: u32,
}

impl KeyInfo {
    pub fn type_str(self) -> String {
        fourcc_str(self.data_type)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SmcValue {
    pub data_type: u32,
    pub size: u32,
    pub bytes: [u8; 32],
}

impl SmcValue {
    pub fn type_str(&self) -> String {
        fourcc_str(self.data_type)
    }

    pub fn decode_f32(&self) -> Result<f32, SmcError> {
        decode_numeric(&self.type_str(), self.size, &self.bytes)
    }

    pub fn decode_u32(&self) -> Result<u32, SmcError> {
        decode_u32(&self.type_str(), self.size, &self.bytes)
    }
}

/// Decode Apple SMC numeric types used on Intel and Apple Silicon.
pub fn decode_numeric(data_type: &str, size: u32, bytes: &[u8]) -> Result<f32, SmcError> {
    match data_type {
        "flt " if size >= 4 && bytes.len() >= 4 => {
            Ok(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        }
        "fpe2" if size >= 2 && bytes.len() >= 2 => {
            Ok(u16::from_be_bytes([bytes[0], bytes[1]]) as f32 / 4.0)
        }
        "sp78" if size >= 2 && bytes.len() >= 2 => {
            Ok(i16::from_be_bytes([bytes[0], bytes[1]]) as f32 / 256.0)
        }
        "ui8 " if !bytes.is_empty() => Ok(bytes[0] as f32),
        "ui16" if size >= 2 && bytes.len() >= 2 => Ok(decode_ui16(bytes) as f32),
        "ui32" if size >= 4 && bytes.len() >= 4 => Ok(decode_ui32(bytes) as f32),
        other => Err(SmcError::UnsupportedType(other.to_string())),
    }
}

pub fn decode_u32(data_type: &str, size: u32, bytes: &[u8]) -> Result<u32, SmcError> {
    match data_type {
        "ui8 " if !bytes.is_empty() => Ok(bytes[0] as u32),
        "ui16" if size >= 2 && bytes.len() >= 2 => Ok(decode_ui16(bytes) as u32),
        "ui32" if size >= 4 && bytes.len() >= 4 => Ok(decode_ui32(bytes)),
        "flt " | "fpe2" | "sp78" => {
            decode_numeric(data_type, size, bytes).map(|v| v.round() as u32)
        }
        other => Err(SmcError::UnsupportedType(other.to_string())),
    }
}

/// Encode a numeric value into the SMC type reported by key info.
pub fn encode_numeric(data_type: &str, size: u32, value: f32) -> Result<Vec<u8>, SmcError> {
    match data_type {
        "flt " if size >= 4 => Ok(value.to_le_bytes().to_vec()),
        "fpe2" if size >= 2 => {
            let raw = (value * 4.0).round().clamp(0.0, u16::MAX as f32) as u16;
            Ok(raw.to_be_bytes().to_vec())
        }
        "sp78" if size >= 2 => {
            let raw = (value * 256.0)
                .round()
                .clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            Ok(raw.to_be_bytes().to_vec())
        }
        "ui8 " if size >= 1 => Ok(vec![value.round().clamp(0.0, 255.0) as u8]),
        "ui16" if size >= 2 => Ok(encode_ui16(value.round().clamp(0.0, 65535.0) as u16)),
        "ui32" if size >= 4 => Ok(encode_ui32(value.round().clamp(0.0, u32::MAX as f32) as u32)),
        other => Err(SmcError::UnsupportedType(other.to_string())),
    }
}

/// AppleSMC integer keys are historically big-endian. Apple Silicon `flt `
/// values are little-endian; integer fan keys on AS are usually `ui8`.
fn decode_ui16(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn decode_ui32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn encode_ui16(value: u16) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}

fn encode_ui32(value: u32) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}

/// Abstract SMC access so unit tests can inject a mock firmware.
pub trait SmcIo {
    fn available(&self) -> bool;
    fn writable(&self) -> bool;
    fn key_info(&self, key: &str) -> Result<KeyInfo, SmcError>;
    fn read_value(&self, key: &str) -> Result<SmcValue, SmcError>;
    fn write_bytes(&mut self, key: &str, bytes: &[u8]) -> Result<(), SmcError>;

    fn exists(&self, key: &str) -> bool {
        self.key_info(key).is_ok()
    }

    fn read_f32(&self, key: &str) -> Result<f32, SmcError> {
        self.read_value(key)?.decode_f32()
    }

    fn read_u32(&self, key: &str) -> Result<u32, SmcError> {
        self.read_value(key)?.decode_u32()
    }

    fn write_f32(&mut self, key: &str, value: f32) -> Result<(), SmcError> {
        let info = self.key_info(key)?;
        let bytes = encode_numeric(&info.type_str(), info.size, value)?;
        self.write_bytes(key, &bytes)
    }

    fn write_u8(&mut self, key: &str, value: u8) -> Result<(), SmcError> {
        self.write_f32(key, value as f32)
    }
}

/// Probe AppleSMC without panicking. Returns `None` when the service is absent.
pub fn probe() -> Option<LiveSmc> {
    LiveSmc::open().ok()
}

pub fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

// --- Live IOKit backend ----------------------------------------------------

type KernReturn = i32;
type MachPort = u32;

const KERNEL_INDEX_SMC: u32 = 2;
const CMD_READ_BYTES: u8 = 5;
const CMD_WRITE_BYTES: u8 = 6;
const CMD_READ_INDEX: u8 = 8;
const CMD_READ_KEYINFO: u8 = 9;
const RESULT_KEY_NOT_FOUND: u8 = 0x84;
const KIO_NOT_PRIVILEGED: KernReturn = 0xE000_02C1_u32 as i32;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SmcVersion {
    major: u8,
    minor: u8,
    build: u8,
    reserved: u8,
    release: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SmcPLimitData {
    version: u16,
    length: u16,
    cpu_plimit: u32,
    gpu_plimit: u32,
    mem_plimit: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SmcKeyInfoData {
    data_size: u32,
    data_type: u32,
    data_attributes: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SmcKeyData {
    key: u32,
    vers: SmcVersion,
    p_limit: SmcPLimitData,
    key_info: SmcKeyInfoData,
    result: u8,
    status: u8,
    data8: u8,
    data32: u32,
    bytes: [u8; 32],
}

const _: () = assert!(size_of::<SmcKeyData>() == 80);

#[cfg(target_os = "macos")]
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const u8) -> *mut c_void;
    fn IOServiceGetMatchingService(master_port: MachPort, matching: *mut c_void) -> MachPort;
    fn IOServiceOpen(
        service: MachPort,
        owning_task: MachPort,
        conn_type: u32,
        connect: *mut MachPort,
    ) -> KernReturn;
    fn IOServiceClose(connect: MachPort) -> KernReturn;
    fn IOObjectRelease(object: MachPort) -> KernReturn;
    fn IOConnectCallStructMethod(
        connection: MachPort,
        selector: u32,
        input: *const c_void,
        input_cnt: usize,
        output: *mut c_void,
        output_cnt: *mut usize,
    ) -> KernReturn;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    static mach_task_self_: MachPort;
}

pub struct LiveSmc {
    conn: MachPort,
    /// Key types never change, so each is looked up once per connection.
    info_cache: RefCell<HashMap<u32, KeyInfo>>,
}

impl LiveSmc {
    pub fn open() -> Result<Self, SmcError> {
        #[cfg(not(target_os = "macos"))]
        {
            return Err(SmcError::Unavailable);
        }
        #[cfg(target_os = "macos")]
        {
            for name in [c"AppleSMC", c"AppleSMCKeysEndpoint"] {
                if let Some(smc) = Self::open_service(name.as_ptr() as *const u8) {
                    return Ok(smc);
                }
            }
            Err(SmcError::Unavailable)
        }
    }

    #[cfg(target_os = "macos")]
    fn open_service(name: *const u8) -> Option<Self> {
        let matching = unsafe { IOServiceMatching(name) };
        if matching.is_null() {
            return None;
        }
        let service = unsafe { IOServiceGetMatchingService(0, matching) };
        if service == 0 {
            return None;
        }
        let mut conn: MachPort = 0;
        let kr = unsafe { IOServiceOpen(service, mach_task_self_, 0, &mut conn) };
        unsafe { IOObjectRelease(service) };
        if kr != 0 {
            return None;
        }
        Some(Self {
            conn,
            info_cache: RefCell::new(HashMap::new()),
        })
    }

    #[cfg(target_os = "macos")]
    fn call(&self, input: &SmcKeyData) -> Result<SmcKeyData, SmcError> {
        let mut output = SmcKeyData::default();
        let mut out_len = size_of::<SmcKeyData>();
        let kr = unsafe {
            IOConnectCallStructMethod(
                self.conn,
                KERNEL_INDEX_SMC,
                input as *const SmcKeyData as *const c_void,
                size_of::<SmcKeyData>(),
                &mut output as *mut SmcKeyData as *mut c_void,
                &mut out_len,
            )
        };
        if kr == KIO_NOT_PRIVILEGED {
            return Err(SmcError::NotPrivileged);
        }
        if kr != 0 {
            return Err(SmcError::CallFailed(kr));
        }
        match output.result {
            0 => Ok(output),
            RESULT_KEY_NOT_FOUND => Err(SmcError::KeyNotFound),
            other => Err(SmcError::SmcStatus(other)),
        }
    }

    pub fn key_count(&self) -> Result<u32, SmcError> {
        let value = self.read_value("#KEY")?;
        if value.size >= 4 {
            let be = u32::from_be_bytes([
                value.bytes[0],
                value.bytes[1],
                value.bytes[2],
                value.bytes[3],
            ]);
            if be > 0 && be < 100_000 {
                return Ok(be);
            }
            let le = u32::from_le_bytes([
                value.bytes[0],
                value.bytes[1],
                value.bytes[2],
                value.bytes[3],
            ]);
            if le > 0 && le < 100_000 {
                return Ok(le);
            }
        }
        value.decode_u32()
    }

    pub fn key_at(&self, index: u32) -> Result<String, SmcError> {
        #[cfg(not(target_os = "macos"))]
        {
            let _ = index;
            return Err(SmcError::Unavailable);
        }
        #[cfg(target_os = "macos")]
        {
            let input = SmcKeyData {
                data8: CMD_READ_INDEX,
                data32: index,
                ..Default::default()
            };
            let out = self.call(&input)?;
            Ok(fourcc_str(out.key))
        }
    }

    pub fn list_keys(&self) -> Vec<String> {
        let Ok(count) = self.key_count() else {
            return Vec::new();
        };
        (0..count).filter_map(|i| self.key_at(i).ok()).collect()
    }
}

impl SmcIo for LiveSmc {
    fn available(&self) -> bool {
        true
    }

    fn writable(&self) -> bool {
        !cfg!(test) && is_root()
    }

    fn key_info(&self, key: &str) -> Result<KeyInfo, SmcError> {
        #[cfg(not(target_os = "macos"))]
        {
            let _ = key;
            return Err(SmcError::Unavailable);
        }
        #[cfg(target_os = "macos")]
        {
            let k = fourcc(key)?;
            if let Some(info) = self.info_cache.borrow().get(&k) {
                return Ok(*info);
            }
            let input = SmcKeyData {
                key: k,
                data8: CMD_READ_KEYINFO,
                ..Default::default()
            };
            let out = self.call(&input)?;
            let info = KeyInfo {
                size: out.key_info.data_size,
                data_type: out.key_info.data_type,
            };
            self.info_cache.borrow_mut().insert(k, info);
            Ok(info)
        }
    }

    fn read_value(&self, key: &str) -> Result<SmcValue, SmcError> {
        #[cfg(not(target_os = "macos"))]
        {
            let _ = key;
            return Err(SmcError::Unavailable);
        }
        #[cfg(target_os = "macos")]
        {
            let k = fourcc(key)?;
            let info = self.key_info(key)?;
            if info.size as usize > 32 {
                return Err(SmcError::BadData);
            }
            let input = SmcKeyData {
                key: k,
                key_info: SmcKeyInfoData {
                    data_size: info.size,
                    ..Default::default()
                },
                data8: CMD_READ_BYTES,
                ..Default::default()
            };
            let out = self.call(&input)?;
            Ok(SmcValue {
                data_type: info.data_type,
                size: info.size,
                bytes: out.bytes,
            })
        }
    }

    fn write_bytes(&mut self, key: &str, bytes: &[u8]) -> Result<(), SmcError> {
        if !self.writable() {
            return Err(SmcError::NotWritable);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (key, bytes);
            return Err(SmcError::Unavailable);
        }
        #[cfg(target_os = "macos")]
        {
            let k = fourcc(key)?;
            let info = self.key_info(key)?;
            if info.size as usize != bytes.len() || bytes.len() > 32 {
                return Err(SmcError::BadData);
            }
            let mut input = SmcKeyData {
                key: k,
                key_info: SmcKeyInfoData {
                    data_size: info.size,
                    ..Default::default()
                },
                data8: CMD_WRITE_BYTES,
                ..Default::default()
            };
            input.bytes[..bytes.len()].copy_from_slice(bytes);
            self.call(&input)?;
            self.info_cache.borrow_mut().insert(k, info);
            Ok(())
        }
    }
}

impl Drop for LiveSmc {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        unsafe {
            IOServiceClose(self.conn);
        }
    }
}

/// In-memory SMC used by unit tests and by the daemon when hardware is absent.
#[derive(Debug, Default, Clone)]
pub struct MockSmc {
    pub keys: HashMap<String, MockKey>,
    pub writable: bool,
    pub writes: Vec<(String, Vec<u8>)>,
    pub fail_writes: bool,
}

#[derive(Debug, Clone)]
pub struct MockKey {
    pub data_type: String,
    pub bytes: Vec<u8>,
    pub writable: bool,
}

impl MockSmc {
    pub fn new() -> Self {
        Self {
            writable: true,
            ..Self::default()
        }
    }

    pub fn apple_silicon_dual_fan() -> Self {
        let mut smc = Self::new();
        smc.insert_u8("FNum", 2, false);
        smc.insert_flt("F0Ac", 0.0, false);
        smc.insert_flt("F1Ac", 0.0, false);
        smc.insert_flt("F0Mn", 1200.0, false);
        smc.insert_flt("F1Mn", 1200.0, false);
        smc.insert_flt("F0Mx", 5500.0, false);
        smc.insert_flt("F1Mx", 5500.0, false);
        smc.insert_flt("F0Tg", 0.0, true);
        smc.insert_flt("F1Tg", 0.0, true);
        smc.insert_u8("F0Md", 0, true);
        smc.insert_u8("F1Md", 0, true);
        smc.insert_u8("Ftst", 0, true);
        smc.insert_ui16("FS! ", 0, true);
        smc
    }

    pub fn insert_flt(&mut self, key: &str, value: f32, writable: bool) {
        self.keys.insert(
            key.to_string(),
            MockKey {
                data_type: "flt ".into(),
                bytes: value.to_le_bytes().to_vec(),
                writable,
            },
        );
    }

    pub fn insert_u8(&mut self, key: &str, value: u8, writable: bool) {
        self.keys.insert(
            key.to_string(),
            MockKey {
                data_type: "ui8 ".into(),
                bytes: vec![value],
                writable,
            },
        );
    }

    pub fn insert_ui16(&mut self, key: &str, value: u16, writable: bool) {
        self.keys.insert(
            key.to_string(),
            MockKey {
                data_type: "ui16".into(),
                bytes: value.to_be_bytes().to_vec(),
                writable,
            },
        );
    }

    pub fn insert_raw(&mut self, key: &str, data_type: &str, bytes: Vec<u8>, writable: bool) {
        self.keys.insert(
            key.to_string(),
            MockKey {
                data_type: data_type.to_string(),
                bytes,
                writable,
            },
        );
    }

    pub fn get_u8(&self, key: &str) -> Option<u8> {
        self.keys.get(key).and_then(|k| k.bytes.first().copied())
    }

    pub fn get_flt(&self, key: &str) -> Option<f32> {
        self.keys.get(key).and_then(|k| {
            if k.bytes.len() >= 4 {
                Some(f32::from_le_bytes([
                    k.bytes[0], k.bytes[1], k.bytes[2], k.bytes[3],
                ]))
            } else {
                None
            }
        })
    }
}

impl SmcIo for MockSmc {
    fn available(&self) -> bool {
        true
    }

    fn writable(&self) -> bool {
        self.writable
    }

    fn key_info(&self, key: &str) -> Result<KeyInfo, SmcError> {
        let entry = self.keys.get(key).ok_or(SmcError::KeyNotFound)?;
        Ok(KeyInfo {
            size: entry.bytes.len() as u32,
            data_type: fourcc(&entry.data_type)?,
        })
    }

    fn read_value(&self, key: &str) -> Result<SmcValue, SmcError> {
        let entry = self.keys.get(key).ok_or(SmcError::KeyNotFound)?;
        let mut bytes = [0u8; 32];
        bytes[..entry.bytes.len()].copy_from_slice(&entry.bytes);
        Ok(SmcValue {
            data_type: fourcc(&entry.data_type)?,
            size: entry.bytes.len() as u32,
            bytes,
        })
    }

    fn write_bytes(&mut self, key: &str, bytes: &[u8]) -> Result<(), SmcError> {
        if self.fail_writes || !self.writable {
            return Err(SmcError::NotPrivileged);
        }
        let entry = self.keys.get_mut(key).ok_or(SmcError::KeyNotFound)?;
        if !entry.writable {
            return Err(SmcError::NotWritable);
        }
        if entry.bytes.len() != bytes.len() {
            return Err(SmcError::BadData);
        }
        entry.bytes.copy_from_slice(bytes);
        self.writes.push((key.to_string(), bytes.to_vec()));
        Ok(())
    }
}

/// Absent hardware: every call fails softly.
#[derive(Debug, Default, Clone, Copy)]
pub struct AbsentSmc;

impl SmcIo for AbsentSmc {
    fn available(&self) -> bool {
        false
    }
    fn writable(&self) -> bool {
        false
    }
    fn key_info(&self, _key: &str) -> Result<KeyInfo, SmcError> {
        Err(SmcError::Unavailable)
    }
    fn read_value(&self, _key: &str) -> Result<SmcValue, SmcError> {
        Err(SmcError::Unavailable)
    }
    fn write_bytes(&mut self, _key: &str, _bytes: &[u8]) -> Result<(), SmcError> {
        Err(SmcError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fourcc_roundtrip_and_fs_key() {
        assert_eq!(fourcc_str(fourcc("F0Ac").unwrap()), "F0Ac");
        assert_eq!(fourcc("FS! ").unwrap(), u32::from_be_bytes(*b"FS! "));
        assert!(fourcc("F0").is_err());
    }

    #[test]
    fn decode_flt_little_endian() {
        let bytes = 2317.5f32.to_le_bytes();
        assert_eq!(decode_numeric("flt ", 4, &bytes).unwrap(), 2317.5);
        let encoded = encode_numeric("flt ", 4, 4200.0).unwrap();
        assert_eq!(encoded, 4200.0f32.to_le_bytes());
    }

    #[test]
    fn decode_m1_pro_exhaust_and_fin_flt_keys() {
        let mut smc = MockSmc::apple_silicon_dual_fan();
        let observed = [
            ("TaLP", 43.75f32),
            ("TaRF", 44.05),
            ("TaTP", 46.44),
            ("Th01", 54.23),
            ("Th02", 56.62),
        ];
        for (key, value) in observed {
            smc.insert_flt(key, value, false);
            let decoded = smc.read_value(key).unwrap();
            assert_eq!(decoded.type_str(), "flt ");
            assert_eq!(decoded.decode_f32().unwrap(), value);
            assert_eq!(smc.read_f32(key).unwrap(), value);
        }
        // Confirm the on-wire layout is little-endian IEEE 754, matching M1 Pro.
        assert_eq!(
            smc.read_value("TaLP").unwrap().bytes[..4],
            43.75f32.to_le_bytes()
        );
    }

    #[test]
    fn decode_fpe2_and_sp78() {
        // 1250 RPM in fpe2 is 1250 * 4 = 5000 = 0x1388
        assert_eq!(decode_numeric("fpe2", 2, &[0x13, 0x88]).unwrap(), 1250.0);
        assert_eq!(encode_numeric("fpe2", 2, 1250.0).unwrap(), vec![0x13, 0x88]);
        // 45.5 C in sp78 is 45.5 * 256 = 11648 = 0x2D80
        assert_eq!(decode_numeric("sp78", 2, &[0x2D, 0x80]).unwrap(), 45.5);
        let encoded = encode_numeric("sp78", 2, 45.5).unwrap();
        assert_eq!(decode_numeric("sp78", 2, &encoded).unwrap(), 45.5);
    }

    #[test]
    fn decode_unsigned_integers() {
        assert_eq!(decode_numeric("ui8 ", 1, &[2]).unwrap(), 2.0);
        assert_eq!(decode_u32("ui16", 2, &[0x01, 0x02]).unwrap(), 0x0102);
        assert_eq!(
            decode_u32("ui32", 4, &[0x00, 0x00, 0x00, 0x2A]).unwrap(),
            42
        );
        assert_eq!(encode_numeric("ui8 ", 1, 3.0).unwrap(), vec![3]);
        assert_eq!(encode_numeric("ui16", 2, 7.0).unwrap(), vec![0, 7]);
        assert_eq!(encode_numeric("ui32", 4, 9.0).unwrap(), vec![0, 0, 0, 9]);
    }

    #[test]
    fn mock_smc_read_write_roundtrip() {
        let mut smc = MockSmc::apple_silicon_dual_fan();
        assert_eq!(smc.read_u32("FNum").unwrap(), 2);
        smc.write_f32("F0Tg", 3000.0).unwrap();
        assert_eq!(smc.read_f32("F0Tg").unwrap(), 3000.0);
        smc.write_u8("F0Md", 1).unwrap();
        assert_eq!(smc.get_u8("F0Md"), Some(1));
    }

    #[test]
    fn live_probe_never_panics_when_smc_absent() {
        if let Ok(smc) = LiveSmc::open() {
            assert!(!smc.writable(), "tests must keep real hardware read-only");
        }
        let _ = probe();
    }

    #[test]
    fn smc_struct_is_80_bytes() {
        assert_eq!(size_of::<SmcKeyData>(), 80);
    }
}
