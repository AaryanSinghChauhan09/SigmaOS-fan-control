#![forbid(unsafe_code)]
//! SigmaOS-fan-control: real fan control via hwmon sysfs.
//!
//! Linux exposes fans and PWM controls under
//! `/sys/class/hwmon/hwmon*/` (pwmN, pwm_enable, fanN_input,
//! tempN_input). This module enumerates them, reads RPM and
//! temperature, and sets duty cycle / enable mode — the same
//! interface lm-sensors/fancontrol use.
//!
//! Env override (tests): `SIGMAOS_SYSFS_ROOT` — prefix for sysfs
//! (e.g. a fixture dir containing `class/hwmon/hwmon0/...`).

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// PWM enable modes (Linux hwmon convention).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PwmMode {
    /// Full speed (ignore pwm value).
    FullSpeed = 0,
    /// Manual duty cycle from pwmN value.
    Manual = 1,
    /// Automatic — kernel/hardware controls.
    Auto = 2,
    /// Automatic with additional conditions.
    AutoTemp = 3,
    /// Fan off.
    Off = 4,
    /// Maximum.
    Max = 5,
}

impl PwmMode {
    pub fn from_raw(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::FullSpeed,
            1 => Self::Manual,
            2 => Self::Auto,
            3 => Self::AutoTemp,
            4 => Self::Off,
            5 => Self::Max,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::FullSpeed => "full-speed",
            Self::Manual => "manual",
            Self::Auto => "auto",
            Self::AutoTemp => "auto-temp",
            Self::Off => "off",
            Self::Max => "max",
        }
    }
}

/// A discovered fan device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fan {
    /// hwmon device name (e.g. "coretemp").
    pub chip: String,
    /// Sysfs path of the hwmon dir.
    pub path: PathBuf,
    /// Fan index (fan1_input → 1).
    pub index: u32,
    /// Label if present (fan1_label).
    pub label: Option<String>,
}

impl Fan {
    /// RPM reading; None if unreadable.
    pub fn rpm(&self) -> Option<u64> {
        let v = read_u64(&self.path.join(format!("fan{}_input", self.index))).ok()?;
        Some(v)
    }

    /// PWM channel index paired with this fan (same index usually).
    pub fn pwm_path(&self) -> PathBuf {
        self.path.join(format!("pwm{}", self.index))
    }

    pub fn pwm_enable_path(&self) -> PathBuf {
        self.path.join(format!("pwm{}_enable", self.index))
    }

    /// PWM max value (pwmN_max, default 255).
    pub fn pwm_max(&self) -> u32 {
        read_u64(&self.path.join(format!("pwm{}_max", self.index)))
            .map(|v| v as u32)
            .unwrap_or(255)
    }

    /// Current PWM duty (0..pwm_max).
    pub fn pwm_value(&self) -> Option<u32> {
        read_u64(&self.pwm_path()).ok().map(|v| v as u32)
    }

    /// Current PWM mode.
    pub fn pwm_mode(&self) -> Option<PwmMode> {
        let v = read_u64(&self.pwm_enable_path()).ok()? as u8;
        PwmMode::from_raw(v)
    }

    /// Set duty cycle percent (0-100). Switches to manual mode.
    pub fn set_percent(&self, pct: u32) -> Result<(), FanError> {
        if pct > 100 {
            return Err(FanError::Invalid(format!("percent {pct} > 100")));
        }
        let max = self.pwm_max();
        let value = max * pct / 100;
        // Manual mode first, then value.
        fs::write(self.pwm_enable_path(), "1")?;
        fs::write(self.pwm_path(), value.to_string())?;
        Ok(())
    }

    /// Set PWM mode.
    pub fn set_mode(&self, mode: PwmMode) -> Result<(), FanError> {
        fs::write(self.pwm_enable_path(), (mode as u8).to_string())?;
        Ok(())
    }
}

/// A temperature sensor on a chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempSensor {
    pub chip: String,
    pub path: PathBuf,
    pub index: u32,
    pub label: Option<String>,
}

impl TempSensor {
    /// Temperature in millidegrees Celsius.
    pub fn temp_mc(&self) -> Option<i64> {
        read_i64(&self.path.join(format!("temp{}_input", self.index))).ok()
    }

    pub fn temp_c(&self) -> Option<f64> {
        self.temp_mc().map(|v| v as f64 / 1000.0)
    }
}

#[derive(Debug)]
pub enum FanError {
    Io(std::io::Error),
    Invalid(String),
    NotFound(String),
}

impl fmt::Display for FanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Invalid(m) => write!(f, "invalid: {m}"),
            Self::NotFound(m) => write!(f, "not found: {m}"),
        }
    }
}

impl std::error::Error for FanError {}

impl From<std::io::Error> for FanError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

fn sysfs_root() -> PathBuf {
    std::env::var_os("SIGMAOS_SYSFS_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/sys"))
}

fn hwmon_dir() -> PathBuf {
    sysfs_root().join("class/hwmon")
}

fn read_u64(p: &Path) -> std::io::Result<u64> {
    fs::read_to_string(p)?
        .trim()
        .parse()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

fn read_i64(p: &Path) -> std::io::Result<i64> {
    fs::read_to_string(p)?
        .trim()
        .parse()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

fn chip_name(dir: &Path) -> String {
    fs::read_to_string(dir.join("name"))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".into())
}

/// Enumerate all hwmon chips.
pub fn chips() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(hwmon_dir()) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.push((chip_name(&p), p));
        }
    }
    out.sort();
    out
}

/// Enumerate fans across all chips.
pub fn fans() -> Vec<Fan> {
    let mut out = Vec::new();
    for (chip, dir) in chips() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut idxs: Vec<u32> = rd
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.strip_prefix("fan")
                    .and_then(|r| r.strip_suffix("_input"))
                    .and_then(|r| r.parse().ok())
            })
            .collect();
        idxs.sort_unstable();
        idxs.dedup();
        for i in idxs {
            let label = fs::read_to_string(dir.join(format!("fan{i}_label")))
                .ok()
                .map(|s| s.trim().to_string());
            out.push(Fan {
                chip: chip.clone(),
                path: dir.clone(),
                index: i,
                label,
            });
        }
    }
    out
}

/// Enumerate temperature sensors.
pub fn temps() -> Vec<TempSensor> {
    let mut out = Vec::new();
    for (chip, dir) in chips() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut idxs: Vec<u32> = rd
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.strip_prefix("temp")
                    .and_then(|r| r.strip_suffix("_input"))
                    .and_then(|r| r.parse().ok())
            })
            .collect();
        idxs.sort_unstable();
        idxs.dedup();
        for i in idxs {
            let label = fs::read_to_string(dir.join(format!("temp{i}_label")))
                .ok()
                .map(|s| s.trim().to_string());
            out.push(TempSensor {
                chip: chip.clone(),
                path: dir.clone(),
                index: i,
                label,
            });
        }
    }
    out
}

/// Find a fan by "chip:label" or index within a chip, e.g. "coretemp:1"
/// or "nct6775:fan2". Falls back to matching label name.
pub fn find_fan(spec: &str) -> Result<Fan, FanError> {
    let all = fans();
    if all.is_empty() {
        return Err(FanError::NotFound("no fans found".into()));
    }
    // spec forms: "chip:index", "chip:label", "label", "index"
    if let Some((chip, rest)) = spec.split_once(':') {
        for f in &all {
            if f.chip == chip
                && (rest.parse::<u32>().ok() == Some(f.index) || f.label.as_deref() == Some(rest))
            {
                return Ok(f.clone());
            }
        }
        return Err(FanError::NotFound(format!("fan '{spec}'")));
    }
    if let Ok(i) = spec.parse::<u32>() {
        // Ambiguous across chips — pick first with that index.
        if let Some(f) = all.iter().find(|f| f.index == i) {
            return Ok(f.clone());
        }
        return Err(FanError::NotFound(format!("fan index {i}")));
    }
    if let Some(f) = all.iter().find(|f| f.label.as_deref() == Some(spec)) {
        return Ok(f.clone());
    }
    Err(FanError::NotFound(format!("fan '{spec}'")))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Mutex;

    // Tests mutate process env vars; serialize them.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn fixture() -> PathBuf {
        let root = std::env::temp_dir().join(format!("sigmaos-fan-{}", std::process::id()));
        let hw = root.join("class/hwmon/hwmon0");
        fs::create_dir_all(&hw).unwrap();
        fs::write(hw.join("name"), "testchip\n").unwrap();
        fs::write(hw.join("fan1_input"), "1234\n").unwrap();
        fs::write(hw.join("fan1_label"), "CPU\n").unwrap();
        fs::write(hw.join("pwm1"), "128\n").unwrap();
        fs::write(hw.join("pwm1_enable"), "2\n").unwrap();
        fs::write(hw.join("pwm1_max"), "255\n").unwrap();
        fs::write(hw.join("temp1_input"), "42000\n").unwrap();
        fs::write(hw.join("temp1_label"), "Core 0\n").unwrap();
        root
    }

    #[test]
    fn test_enumerate_fixture() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = fixture();
        std::env::set_var("SIGMAOS_SYSFS_ROOT", &root);
        let fans = fans();
        assert_eq!(fans.len(), 1);
        assert_eq!(fans[0].chip, "testchip");
        assert_eq!(fans[0].rpm(), Some(1234));
        assert_eq!(fans[0].pwm_mode(), Some(PwmMode::Auto));
        assert_eq!(fans[0].pwm_value(), Some(128));
        let temps = temps();
        assert_eq!(temps[0].temp_c(), Some(42.0));
        let f = find_fan("testchip:CPU").unwrap();
        assert_eq!(f.index, 1);
        // set percent → manual mode + value
        f.set_percent(50).unwrap();
        assert_eq!(f.pwm_mode(), Some(PwmMode::Manual));
        assert_eq!(f.pwm_value(), Some(127)); // 255*50/100
        std::env::remove_var("SIGMAOS_SYSFS_ROOT");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_find_fan_missing() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("sigmaos-fan-empty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("class/hwmon")).unwrap();
        std::env::set_var("SIGMAOS_SYSFS_ROOT", &d);
        assert!(matches!(find_fan("x"), Err(FanError::NotFound(_))));
        std::env::remove_var("SIGMAOS_SYSFS_ROOT");
        let _ = fs::remove_dir_all(&d);
    }
}
