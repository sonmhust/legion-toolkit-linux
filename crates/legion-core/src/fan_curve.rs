use serde::{Deserialize, Serialize};

use crate::ipc::PolicyError;

pub const MAX_FAN_CURVE_POINTS: usize = 10;
pub const MAX_FAN_RPM: u16 = 10_000;
pub const FAN_CURVE_TEMP_SENTINEL: u8 = 127;
pub const MIN_RAMP_RATE: u8 = 2;
pub const MAX_RAMP_RATE: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct FanCurvePoint {
    pub fan1_rpm: u16,
    pub fan2_rpm: u16,
    pub cpu_max_c: u8,
    pub cpu_min_c: u8,
    pub gpu_max_c: u8,
    pub gpu_min_c: u8,
    pub ic_max_c: u8,
    pub ic_min_c: u8,
    pub accel: u8,
    pub decel: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct FanCurve {
    pub points: Vec<FanCurvePoint>,
}

impl FanCurve {
    /// Validates fan curve against `LenovoLegionLinux` (`legion-laptop.c`) hardware rules.
    ///
    /// # Errors
    /// Returns [`PolicyError::InvalidFanCurve`] if point count, ramp rates, RPMs,
    /// temperature thresholds, monotonicity, or the final sentinel point (`127`) are invalid.
    pub fn validate(&self) -> Result<(), PolicyError> {
        if self.points.is_empty() || self.points.len() > MAX_FAN_CURVE_POINTS {
            return Err(PolicyError::InvalidFanCurve(format!(
                "fan curve must have 1..={MAX_FAN_CURVE_POINTS} points, got {}",
                self.points.len()
            )));
        }

        for (idx, point) in self.points.iter().enumerate() {
            if !(MIN_RAMP_RATE..=MAX_RAMP_RATE).contains(&point.accel) {
                return Err(PolicyError::InvalidFanCurve(format!(
                    "point {idx} accel {} must be in {MIN_RAMP_RATE}..={MAX_RAMP_RATE}",
                    point.accel
                )));
            }
            if !(MIN_RAMP_RATE..=MAX_RAMP_RATE).contains(&point.decel) {
                return Err(PolicyError::InvalidFanCurve(format!(
                    "point {idx} decel {} must be in {MIN_RAMP_RATE}..={MAX_RAMP_RATE}",
                    point.decel
                )));
            }

            if point.fan1_rpm > MAX_FAN_RPM || point.fan2_rpm > MAX_FAN_RPM {
                return Err(PolicyError::InvalidFanCurve(format!(
                    "point {idx} fan RPM ({}, {}) exceeds max {MAX_FAN_RPM}",
                    point.fan1_rpm, point.fan2_rpm
                )));
            }

            let temps = [
                ("cpu_min_c", point.cpu_min_c),
                ("cpu_max_c", point.cpu_max_c),
                ("gpu_min_c", point.gpu_min_c),
                ("gpu_max_c", point.gpu_max_c),
                ("ic_min_c", point.ic_min_c),
                ("ic_max_c", point.ic_max_c),
            ];
            for (name, val) in temps {
                if val > FAN_CURVE_TEMP_SENTINEL {
                    return Err(PolicyError::InvalidFanCurve(format!(
                        "point {idx} {name} ({val}) exceeds max {FAN_CURVE_TEMP_SENTINEL}"
                    )));
                }
            }

            if point.cpu_min_c > point.cpu_max_c {
                return Err(PolicyError::InvalidFanCurve(format!(
                    "point {idx} cpu_min_c ({}) > cpu_max_c ({})",
                    point.cpu_min_c, point.cpu_max_c
                )));
            }
            if point.gpu_min_c > point.gpu_max_c {
                return Err(PolicyError::InvalidFanCurve(format!(
                    "point {idx} gpu_min_c ({}) > gpu_max_c ({})",
                    point.gpu_min_c, point.gpu_max_c
                )));
            }
            if point.ic_min_c > point.ic_max_c {
                return Err(PolicyError::InvalidFanCurve(format!(
                    "point {idx} ic_min_c ({}) > ic_max_c ({})",
                    point.ic_min_c, point.ic_max_c
                )));
            }

            if idx > 0 {
                let prev = &self.points[idx - 1];
                if point.fan1_rpm < prev.fan1_rpm || point.fan2_rpm < prev.fan2_rpm {
                    return Err(PolicyError::InvalidFanCurve(format!(
                        "point {idx} fan RPMs must be non-decreasing"
                    )));
                }
                if point.cpu_max_c < prev.cpu_max_c
                    || point.cpu_min_c < prev.cpu_min_c
                    || point.gpu_max_c < prev.gpu_max_c
                    || point.gpu_min_c < prev.gpu_min_c
                    || point.ic_max_c < prev.ic_max_c
                    || point.ic_min_c < prev.ic_min_c
                {
                    return Err(PolicyError::InvalidFanCurve(format!(
                        "point {idx} temperature thresholds must be non-decreasing"
                    )));
                }
            }
        }

        if let Some(last) = self.points.last() {
            if last.cpu_max_c != FAN_CURVE_TEMP_SENTINEL
                || last.gpu_max_c != FAN_CURVE_TEMP_SENTINEL
                || last.ic_max_c != FAN_CURVE_TEMP_SENTINEL
            {
                return Err(PolicyError::InvalidFanCurve(format!(
                    "last point must have cpu_max_c == gpu_max_c == ic_max_c == {FAN_CURVE_TEMP_SENTINEL}"
                )));
            }
        }

        Ok(())
    }
}

impl Default for FanCurve {
    fn default() -> Self {
        Self {
            points: vec![
                FanCurvePoint {
                    fan1_rpm: 0,
                    fan2_rpm: 0,
                    cpu_max_c: 50,
                    cpu_min_c: 0,
                    gpu_max_c: 50,
                    gpu_min_c: 0,
                    ic_max_c: 45,
                    ic_min_c: 0,
                    accel: 3,
                    decel: 3,
                },
                FanCurvePoint {
                    fan1_rpm: 1800,
                    fan2_rpm: 2000,
                    cpu_max_c: 56,
                    cpu_min_c: 45,
                    gpu_max_c: 55,
                    gpu_min_c: 45,
                    ic_max_c: 49,
                    ic_min_c: 40,
                    accel: 3,
                    decel: 3,
                },
                FanCurvePoint {
                    fan1_rpm: 2600,
                    fan2_rpm: 3000,
                    cpu_max_c: 62,
                    cpu_min_c: 51,
                    gpu_max_c: 60,
                    gpu_min_c: 50,
                    ic_max_c: 53,
                    ic_min_c: 44,
                    accel: 3,
                    decel: 3,
                },
                FanCurvePoint {
                    fan1_rpm: 3400,
                    fan2_rpm: 3900,
                    cpu_max_c: 68,
                    cpu_min_c: 57,
                    gpu_max_c: 65,
                    gpu_min_c: 55,
                    ic_max_c: 57,
                    ic_min_c: 48,
                    accel: 4,
                    decel: 4,
                },
                FanCurvePoint {
                    fan1_rpm: 4200,
                    fan2_rpm: 4600,
                    cpu_max_c: 74,
                    cpu_min_c: 63,
                    gpu_max_c: 70,
                    gpu_min_c: 60,
                    ic_max_c: 61,
                    ic_min_c: 52,
                    accel: 4,
                    decel: 4,
                },
                FanCurvePoint {
                    fan1_rpm: 5000,
                    fan2_rpm: 5000,
                    cpu_max_c: 80,
                    cpu_min_c: 69,
                    gpu_max_c: 75,
                    gpu_min_c: 65,
                    ic_max_c: 65,
                    ic_min_c: 56,
                    accel: 5,
                    decel: 5,
                },
                FanCurvePoint {
                    fan1_rpm: 5000,
                    fan2_rpm: 5000,
                    cpu_max_c: 110,
                    cpu_min_c: 75,
                    gpu_max_c: 100,
                    gpu_min_c: 70,
                    ic_max_c: 75,
                    ic_min_c: 60,
                    accel: 5,
                    decel: 5,
                },
                FanCurvePoint {
                    fan1_rpm: 5000,
                    fan2_rpm: 5000,
                    cpu_max_c: 127,
                    cpu_min_c: 75,
                    gpu_max_c: 127,
                    gpu_min_c: 70,
                    ic_max_c: 127,
                    ic_min_c: 60,
                    accel: 5,
                    decel: 5,
                },
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_fan_curve_is_valid() {
        let curve = FanCurve::default();
        assert_eq!(curve.points.len(), 8);
        assert_eq!(curve.points[0].fan1_rpm, 0);
        assert_eq!(curve.points[0].fan2_rpm, 0);
        assert_eq!(curve.points[0].cpu_max_c, 50);
        assert_eq!(curve.points[0].gpu_max_c, 50);
        assert_eq!(curve.points[0].ic_max_c, 45);
        assert_eq!(curve.points[5].fan1_rpm, 5000);
        assert_eq!(curve.points[5].fan2_rpm, 5000);
        assert_eq!(curve.points[5].cpu_max_c, 80);
        assert_eq!(curve.points[5].gpu_max_c, 75);
        assert_eq!(curve.points[6].cpu_max_c, 110);
        assert_eq!(curve.points[6].gpu_max_c, 100);
        assert_eq!(curve.points[6].ic_max_c, 75);
        assert_eq!(curve.points[7].cpu_max_c, 127);
        assert_eq!(curve.points[7].gpu_max_c, 127);
        assert_eq!(curve.points[7].ic_max_c, 127);
        assert!(curve.validate().is_ok());
    }

    #[test]
    fn rejects_empty_and_over_ten_points() {
        let empty = FanCurve { points: vec![] };
        assert!(matches!(empty.validate(), Err(PolicyError::InvalidFanCurve(_))));

        let mut base = FanCurve::default();
        let last = *base.points.last().unwrap();
        base.points.push(last);
        base.points.push(last);
        base.points.push(last);
        assert_eq!(base.points.len(), 11);
        assert!(matches!(base.validate(), Err(PolicyError::InvalidFanCurve(_))));
    }

    #[test]
    fn rejects_invalid_accel_decel() {
        let mut curve = FanCurve::default();
        curve.points[0].accel = 1;
        assert!(matches!(curve.validate(), Err(PolicyError::InvalidFanCurve(_))));

        let mut curve = FanCurve::default();
        curve.points[0].decel = 6;
        assert!(matches!(curve.validate(), Err(PolicyError::InvalidFanCurve(_))));
    }

    #[test]
    fn rejects_temp_above_127_and_min_gt_max() {
        let mut curve = FanCurve::default();
        curve.points[0].cpu_max_c = 128;
        assert!(matches!(curve.validate(), Err(PolicyError::InvalidFanCurve(_))));

        let mut curve = FanCurve::default();
        curve.points[1].gpu_min_c = 60;
        curve.points[1].gpu_max_c = 55;
        assert!(matches!(curve.validate(), Err(PolicyError::InvalidFanCurve(_))));
    }

    #[test]
    fn rejects_non_monotonic_temps_and_fan_rpms() {
        let mut curve = FanCurve::default();
        curve.points[2].fan1_rpm = 1000; // < 1200 at point 1
        assert!(matches!(curve.validate(), Err(PolicyError::InvalidFanCurve(_))));

        let mut curve = FanCurve::default();
        curve.points[2].cpu_max_c = 52; // < 55 at point 1
        assert!(matches!(curve.validate(), Err(PolicyError::InvalidFanCurve(_))));

        let mut curve = FanCurve::default();
        curve.points[2].ic_min_c = 25; // < 30 at point 1
        assert!(matches!(curve.validate(), Err(PolicyError::InvalidFanCurve(_))));
    }

    #[test]
    fn rejects_last_point_without_127_sentinel() {
        let mut curve = FanCurve::default();
        curve.points.last_mut().unwrap().gpu_max_c = 100;
        assert!(matches!(curve.validate(), Err(PolicyError::InvalidFanCurve(_))));
    }

    #[test]
    fn rejects_rpm_above_10000() {
        let mut curve = FanCurve::default();
        curve.points.last_mut().unwrap().fan2_rpm = 10_001;
        assert!(matches!(curve.validate(), Err(PolicyError::InvalidFanCurve(_))));
    }
}
