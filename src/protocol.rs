//! JSON-line protocol spoken over the fanbar Unix domain socket.

use crate::engine::Mode;
use crate::status::StatusSnapshot;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};

pub const DEFAULT_PRIVILEGED_SOCKET: &str = "/var/run/fanbar.sock";
pub const DEFAULT_USER_SOCKET: &str = "/tmp/fanbar.sock";
/// Real M1 Pro status dumps with ~200 HID + SMC sensors are tens of KB.
/// Keep the JSON-line cap well above that so payloads are never truncated.
pub const MAX_JSON_LINE_BYTES: usize = 512 * 1024;
pub const JSON_LINE_BUF_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    #[serde(alias = "cmd")]
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpm: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<String>,
    /// For `status`: `"summary"` omits the sensor list, `"full"` forces a fresh
    /// read of every sensor. Older helpers ignore it and always send the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Request {
    pub fn status() -> Self {
        Self {
            op: "status".into(),
            value: None,
            rpm: None,
            mode: None,
            curve: None,
            detail: None,
        }
    }

    pub fn status_summary() -> Self {
        Self {
            detail: Some("summary".into()),
            ..Self::status()
        }
    }

    pub fn status_full() -> Self {
        Self {
            detail: Some("full".into()),
            ..Self::status()
        }
    }

    pub fn mode(mode: Mode) -> Self {
        Self {
            op: "mode".into(),
            value: Some(mode.as_str().into()),
            rpm: None,
            mode: Some(mode.as_str().into()),
            curve: None,
            detail: None,
        }
    }

    pub fn rpm(rpm: u32) -> Self {
        Self {
            op: "rpm".into(),
            value: Some(rpm.to_string()),
            rpm: Some(rpm),
            mode: None,
            curve: None,
            detail: None,
        }
    }

    pub fn curve(spec: impl Into<String>) -> Self {
        let spec = spec.into();
        Self {
            op: "curve".into(),
            value: Some(spec.clone()),
            rpm: None,
            mode: None,
            curve: Some(spec),
            detail: None,
        }
    }

    pub fn exhaust_curve(spec: impl Into<String>) -> Self {
        let spec = spec.into();
        Self {
            op: "exhaust_curve".into(),
            value: Some(spec.clone()),
            rpm: None,
            mode: None,
            curve: Some(spec),
            detail: None,
        }
    }

    pub fn encode_line(&self) -> Result<String, String> {
        let mut line = serde_json::to_string(self).map_err(|e| e.to_string())?;
        line.push('\n');
        Ok(line)
    }

    pub fn decode_line(line: &str) -> Result<Self, String> {
        serde_json::from_str(line.trim()).map_err(|e| e.to_string())
    }

    pub fn resolved_mode(&self) -> Option<String> {
        self.mode.clone().or_else(|| self.value.clone())
    }

    pub fn resolved_rpm(&self) -> Option<u32> {
        if let Some(rpm) = self.rpm {
            return Some(rpm);
        }
        self.value.as_ref().and_then(|v| v.parse().ok())
    }

    pub fn resolved_curve(&self) -> Option<String> {
        self.curve.clone().or_else(|| self.value.clone())
    }
}

pub fn encode_status(status: &StatusSnapshot) -> Result<String, String> {
    let mut line = serde_json::to_string(status).map_err(|e| e.to_string())?;
    line.push('\n');
    Ok(line)
}

pub fn decode_status(line: &str) -> Result<StatusSnapshot, String> {
    serde_json::from_str(line.trim()).map_err(|e| e.to_string())
}

/// Read one JSON line, allowing payloads up to [`MAX_JSON_LINE_BYTES`].
pub fn read_json_line<R: BufRead>(reader: &mut R) -> Result<String, String> {
    let mut buf = Vec::new();
    loop {
        let chunk = reader.fill_buf().map_err(|e| e.to_string())?;
        if chunk.is_empty() {
            break;
        }
        if let Some(idx) = chunk.iter().position(|&b| b == b'\n') {
            let take = idx + 1;
            if buf.len() + take > MAX_JSON_LINE_BYTES {
                return Err(format!(
                    "JSON line exceeds {MAX_JSON_LINE_BYTES} byte limit"
                ));
            }
            buf.extend_from_slice(&chunk[..take]);
            reader.consume(take);
            break;
        }
        if buf.len() + chunk.len() > MAX_JSON_LINE_BYTES {
            return Err(format!(
                "JSON line exceeds {MAX_JSON_LINE_BYTES} byte limit"
            ));
        }
        let n = chunk.len();
        buf.extend_from_slice(chunk);
        reader.consume(n);
    }
    if buf.is_empty() {
        return Err("empty JSON line".into());
    }
    String::from_utf8(buf).map_err(|e| e.to_string())
}

pub fn write_json_line<W: Write>(writer: &mut W, line: &str) -> Result<(), String> {
    writer
        .write_all(line.as_bytes())
        .map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}

/// Discovery order: explicit override, then privileged helper, then user socket.
pub fn socket_candidates(explicit: Option<&str>) -> Vec<String> {
    if let Some(path) = explicit {
        return vec![path.to_string()];
    }
    if let Ok(path) = std::env::var("FANBAR_SOCKET") {
        if !path.is_empty() {
            return vec![path];
        }
    }
    vec![
        DEFAULT_PRIVILEGED_SOCKET.to_string(),
        DEFAULT_USER_SOCKET.to_string(),
    ]
}

pub fn default_bind_socket() -> String {
    if let Ok(path) = std::env::var("FANBAR_SOCKET") {
        if !path.is_empty() {
            return path;
        }
    }
    if unsafe { libc::geteuid() } == 0 {
        DEFAULT_PRIVILEGED_SOCKET.to_string()
    } else {
        DEFAULT_USER_SOCKET.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::Curve;
    use crate::sensors::MockSensors;
    use crate::status::StatusSnapshot;

    #[test]
    fn request_roundtrip_accepts_cmd_alias() {
        let req = Request::mode(Mode::Cool);
        let line = req.encode_line().unwrap();
        let decoded = Request::decode_line(&line).unwrap();
        assert_eq!(decoded.op, "mode");
        assert_eq!(decoded.resolved_mode().as_deref(), Some("cool"));

        let aliased = Request::decode_line(r#"{"cmd":"rpm","value":"3000"}"#).unwrap();
        assert_eq!(aliased.resolved_rpm(), Some(3000));
        let exhaust = Request::decode_line(
            r#"{"op":"exhaust_curve","curve":"38:1600,42:2200,46:3000,50:4000"}"#,
        )
        .unwrap();
        assert_eq!(
            exhaust.resolved_curve().as_deref(),
            Some("38:1600,42:2200,46:3000,50:4000")
        );
        assert_eq!(Mode::parse("screen").unwrap(), Mode::Screen);
    }

    #[test]
    fn status_detail_is_optional_on_the_wire() {
        assert_eq!(
            Request::status().encode_line().unwrap(),
            "{\"op\":\"status\"}\n"
        );
        assert_eq!(
            Request::decode_line(r#"{"op":"status"}"#).unwrap().detail,
            None
        );
        let summary = Request::status_summary().encode_line().unwrap();
        assert_eq!(summary, "{\"op\":\"status\",\"detail\":\"summary\"}\n");
        assert_eq!(
            Request::decode_line(&summary).unwrap(),
            Request::status_summary()
        );
    }

    #[test]
    fn older_helper_payload_without_palm_fields_still_decodes() {
        let snap = StatusSnapshot::from_parts(
            MockSensors::with_screen_temps(50.0, Some(44.0), Some(56.0)).snapshot,
            Vec::new(),
            Mode::Screen,
            &Curve::exhaust(),
            true,
            true,
            true,
            true,
            "test",
        );
        let mut json = serde_json::to_value(&snap).unwrap();
        let temps = json["temps"].as_object_mut().unwrap();
        for key in ["palm_c", "Ts0P", "Ts1P"] {
            assert!(temps.remove(key).is_some(), "{key} is not serialized");
        }
        let decoded = decode_status(&json.to_string()).unwrap();
        assert_eq!(decoded.temps.palm_c, None);
        assert_eq!(decoded.temps.exhaust_c, Some(44.0));
    }

    #[test]
    fn summary_drops_only_the_sensor_list() {
        let snap = StatusSnapshot::from_parts(
            MockSensors::with_screen_temps(50.0, Some(44.0), Some(56.0)).snapshot,
            Vec::new(),
            Mode::Screen,
            &Curve::exhaust(),
            true,
            true,
            true,
            true,
            "test",
        );
        let mut summary = snap.to_summary();
        assert!(summary.temps.sensors.is_empty());
        assert_ne!(summary, snap);
        summary.temps.sensors = snap.temps.sensors.clone();
        assert_eq!(summary, snap);
    }

    #[test]
    fn status_json_roundtrip() {
        let snap = StatusSnapshot::from_parts(
            MockSensors::with_control_temp(56.0).snapshot,
            Vec::new(),
            Mode::Cool,
            &Curve::cool(),
            false,
            false,
            false,
            false,
            "test",
        );
        let line = encode_status(&snap).unwrap();
        let decoded = decode_status(&line).unwrap();
        assert_eq!(decoded.mode, "cool");
        assert_eq!(decoded.temps.cpu_max, Some(56.0));
        assert!(decoded.ok);
    }

    #[test]
    fn status_json_includes_exhaust_and_fin_keys() {
        let snap = StatusSnapshot::from_parts(
            MockSensors::with_screen_temps(50.0, Some(44.05), Some(56.62)).snapshot,
            Vec::new(),
            Mode::Screen,
            &Curve::exhaust(),
            true,
            false,
            false,
            false,
            "test",
        );
        let json = serde_json::to_string(&snap).unwrap();
        for key in ["exhaust_c", "fin_c", "TaLP", "TaRF", "TaTP", "Th01", "Th02"] {
            assert!(json.contains(key), "missing {key} in {json}");
        }
        assert_eq!(snap.temps.exhaust_c, Some(44.05));
        assert_eq!(snap.temps.fin_c, Some(56.62));
        assert_eq!(snap.temps.ta_rf, Some(44.05));
        assert_eq!(snap.temps.th02, Some(56.62));
    }

    #[test]
    fn read_json_line_accepts_payloads_over_32kib() {
        let mut body = String::from("{\"sensors\":[");
        while body.len() < 40 * 1024 {
            body.push_str("{\"name\":\"PMU tdie sensor with a long label\",\"celsius\":41.5},");
        }
        body.push_str("{\"name\":\"end\",\"celsius\":42.0}]}");
        let mut line = body;
        line.push('\n');
        assert!(line.len() > 32 * 1024);
        let mut reader = std::io::Cursor::new(line.clone().into_bytes());
        let decoded = read_json_line(&mut reader).unwrap();
        assert_eq!(decoded, line);
        assert!(decoded.len() > 32 * 1024);
        const { assert!(MAX_JSON_LINE_BYTES >= 512 * 1024) };
    }

    #[test]
    fn socket_discovery_prefers_override() {
        assert_eq!(
            socket_candidates(Some("/tmp/custom.sock")),
            vec!["/tmp/custom.sock".to_string()]
        );
        let defaults = socket_candidates(None);
        assert_eq!(defaults[0], DEFAULT_PRIVILEGED_SOCKET);
        assert_eq!(defaults[1], DEFAULT_USER_SOCKET);
    }
}
