//! Human-readable formatting for the menu bar and CLI.

use crate::engine::Mode;
use crate::status::StatusSnapshot;

pub fn format_temp(temp: Option<f32>) -> String {
    match temp {
        Some(v) => format!("{:.0}°C", v),
        None => "--°C".into(),
    }
}

pub fn format_rpm(rpm: Option<u32>) -> String {
    match rpm {
        None => "--".into(),
        Some(0) => "0".into(),
        Some(v) if v >= 1000 => {
            let k = v as f32 / 1000.0;
            if (k * 10.0).round() % 10.0 == 0.0 {
                format!("{:.0}k", k.round())
            } else {
                format!("{k:.1}k")
            }
        }
        Some(v) => v.to_string(),
    }
}

pub fn menubar_title(status: &StatusSnapshot) -> String {
    format!(
        "{} · {}",
        format_temp(status.temps.control_temp.or(status.temps.cpu_max)),
        format_rpm(status.display_rpm())
    )
}

pub fn human_status(status: &StatusSnapshot) -> String {
    let mut out = String::new();
    out.push_str("fan\n");
    match (status.temps.cpu_max, status.temps.cpu_avg) {
        (Some(max), Some(avg)) => {
            out.push_str(&format!("CPU     max {max:.1}°C   avg {avg:.1}°C\n"))
        }
        _ => out.push_str("CPU     unavailable\n"),
    }
    out.push_str(&format!(
        "GPU     {}\n",
        status
            .temps
            .gpu
            .map(|v| format!("{v:.1}°C"))
            .unwrap_or_else(|| "unavailable".into())
    ));
    out.push_str(&format!(
        "Battery {}\n",
        status
            .temps
            .battery
            .map(|v| format!("{v:.1}°C"))
            .unwrap_or_else(|| "unavailable".into())
    ));
    out.push_str(&format!(
        "Exhaust {}\n",
        status
            .temps
            .exhaust_c
            .map(|v| format!("{v:.1}°C"))
            .unwrap_or_else(|| "unavailable".into())
    ));
    out.push_str(&format!(
        "Fin     {}\n",
        status
            .temps
            .fin_c
            .map(|v| format!("{v:.1}°C"))
            .unwrap_or_else(|| "unavailable".into())
    ));
    // Older helpers omit palm_c / Ts0P / Ts1P and only list the raw sensors.
    let palm = status.temps.palm_c.or_else(|| {
        status
            .temps
            .key_celsius("Ts0P")
            .into_iter()
            .chain(status.temps.key_celsius("Ts1P"))
            .reduce(f32::max)
    });
    out.push_str(&format!(
        "Palm    {}\n",
        palm.map(|v| format!("{v:.1}°C"))
            .unwrap_or_else(|| "unavailable".into())
    ));
    let ts0p = status
        .temps
        .ts0p
        .or_else(|| status.temps.key_celsius("Ts0P"));
    let ts1p = status
        .temps
        .ts1p
        .or_else(|| status.temps.key_celsius("Ts1P"));
    for (label, value) in [
        ("TaLP", status.temps.ta_lp),
        ("TaRF", status.temps.ta_rf),
        ("TaTP", status.temps.ta_tp),
        ("Th01", status.temps.th01),
        ("Th02", status.temps.th02),
        ("Ts0P", ts0p),
        ("Ts1P", ts1p),
    ] {
        if let Some(value) = value {
            out.push_str(&format!("{label:<7} {value:.2}°C\n"));
        }
    }
    if status.fans.is_empty() {
        out.push_str("Fans    unavailable\n");
    } else {
        for fan in &status.fans {
            out.push_str(&format!(
                "{:<7} {} RPM  (min {} / max {})\n",
                fan.name, fan.rpm, fan.min_rpm, fan.max_rpm
            ));
        }
    }
    let mode = Mode::parse(&status.mode)
        .map(|m| m.label())
        .unwrap_or(status.mode.as_str());
    out.push_str(&format!("Mode    {mode}\n"));
    if !status.curve.is_empty() {
        out.push_str(&format!("Curve   {}\n", status.curve));
    }
    out.push_str(&format!("{}\n", status.control));
    if status.hardware == "unavailable" {
        out.push_str("Hardware sensors are unavailable in this environment.\n");
    }
    if let Some(err) = &status.error {
        out.push_str(&format!("Error   {err}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::Curve;
    use crate::engine::Mode;
    use crate::hardware::FanState;
    use crate::sensors::MockSensors;
    use crate::status::StatusSnapshot;

    #[test]
    fn menubar_formats_idle_and_spinning() {
        assert_eq!(format_rpm(Some(0)), "0");
        assert_eq!(format_rpm(Some(1800)), "1.8k");
        assert_eq!(format_rpm(Some(2000)), "2k");
        let mut status = StatusSnapshot::from_parts(
            MockSensors::with_control_temp(56.0).snapshot,
            vec![FanState {
                id: 0,
                name: "Left".into(),
                rpm: 1800,
                min_rpm: 1200,
                max_rpm: 5500,
                target_rpm: 1800,
                mode: 1,
            }],
            Mode::Cool,
            &Curve::cool(),
            true,
            true,
            true,
            true,
            "test",
        );
        assert_eq!(menubar_title(&status), "56°C · 1.8k");
        status.fans[0].rpm = 0;
        status.temps.control_temp = Some(48.0);
        status.temps.cpu_max = Some(48.0);
        assert_eq!(menubar_title(&status), "48°C · 0");
    }

    fn screen_status(temps: crate::sensors::ThermalSnapshot) -> StatusSnapshot {
        StatusSnapshot::from_parts(
            temps,
            Vec::new(),
            Mode::Screen,
            &Curve::cool(),
            true,
            false,
            false,
            false,
            "test",
        )
    }

    #[test]
    fn human_status_prints_palm_fields_ahead_of_sensor_fallback() {
        use crate::sensors::{SensorKind, SensorReading, ThermalSnapshot};

        let temps = ThermalSnapshot {
            cpu_max: Some(50.0),
            cpu_avg: Some(48.0),
            gpu: Some(40.0),
            battery: Some(31.0),
            exhaust_c: Some(36.0),
            fin_c: Some(44.0),
            th02: Some(43.2),
            palm_c: Some(29.4),
            ts0p: Some(29.4),
            ts1p: Some(27.1),
            // A stale sensor list must not override the dedicated fields.
            sensors: vec![
                SensorReading {
                    name: "Ts0P".into(),
                    celsius: 10.0,
                    kind: SensorKind::PalmRest,
                },
                SensorReading {
                    name: "Ts1P".into(),
                    celsius: 11.0,
                    kind: SensorKind::PalmRest,
                },
            ],
            ..ThermalSnapshot::default()
        };

        let text = human_status(&screen_status(temps));
        assert!(text.starts_with("fan\n"));
        assert!(text.contains("CPU     max 50.0°C   avg 48.0°C\n"));
        assert!(text.contains("GPU     40.0°C\n"));
        assert!(text.contains("Battery 31.0°C\n"));
        assert!(text.contains("Exhaust 36.0°C\n"));
        assert!(text.contains("Fin     44.0°C\n"));
        assert!(text.contains("Palm    29.4°C\n"));
        assert!(text.contains("Th02    43.20°C\n"));
        assert!(text.contains("Ts0P    29.40°C\n"));
        assert!(text.contains("Ts1P    27.10°C\n"));
        assert!(text.contains("Fans    unavailable\n"));
        assert!(text.contains("Mode    Screen Guard (Exhaust)\n"));
        assert!(text.contains("Curve   "));
        assert!(text.contains("SMC Control: Monitor Only (Install Helper to Control)\n"));
        let fin = text.find("Fin     ").unwrap();
        let palm = text.find("Palm    ").unwrap();
        let th02 = text.find("Th02    ").unwrap();
        let ts0p = text.find("Ts0P    ").unwrap();
        let ts1p = text.find("Ts1P    ").unwrap();
        assert!(fin < palm && palm < th02 && th02 < ts0p && ts0p < ts1p);
    }

    #[test]
    fn human_status_falls_back_to_palm_sensors_from_an_older_helper() {
        use crate::sensors::{SensorKind, SensorReading, ThermalSnapshot};

        let temps = ThermalSnapshot {
            cpu_max: Some(50.0),
            cpu_avg: Some(48.0),
            exhaust_c: Some(36.0),
            fin_c: Some(44.0),
            sensors: vec![
                SensorReading {
                    name: "Ts0P".into(),
                    celsius: 31.0,
                    kind: SensorKind::PalmRest,
                },
                SensorReading {
                    name: "Ts1P".into(),
                    celsius: 28.5,
                    kind: SensorKind::PalmRest,
                },
            ],
            ..ThermalSnapshot::default()
        };

        let text = human_status(&screen_status(temps));
        assert!(text.contains("Fin     44.0°C\n"));
        assert!(text.contains("Palm    31.0°C\n"));
        assert!(text.contains("Ts0P    31.00°C\n"));
        assert!(text.contains("Ts1P    28.50°C\n"));
        let fin = text.find("Fin     ").unwrap();
        let palm = text.find("Palm    ").unwrap();
        let ts0p = text.find("Ts0P    ").unwrap();
        assert!(fin < palm && palm < ts0p);
    }
}
