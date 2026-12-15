// SPDX-License-Identifier: GPL-2.0-only
//! UX3326S BOSA Optical Transceiver Driver (Pure Rust, Zero External Crates, Zero `libm`).
//!
//! Live-verified hardware invariants for ZX279201 + UX3326S Mini-OLT:
//! - Active-low reset pin `RST_N` wired to ZX279201 GPIO6 (`0x000038 BIT6`, dir `BIT22 = 0`).
//! - 7-bit I2C slave address `0x60` (`0x00..=0x37` register window).
//! - Complete 40-byte initialization block (`0x00..=0x27`, including `0x08` laser/APC control)
//!   with byte-by-byte readback verification.
//! - Brown-out / POR sentinel monitoring on registers `0x02` and `0x08`.
//! - Live DDM ADC decoding (`0x2e..=0x35`, big-endian `u16`) using IEEE-754 LE calibration
//!   doubles at `bob_ux3326.bin` `+0x4d8..=0x517` (CRC32_LE verified at `+0x53c..=0x53f`) and
//!   libm-free pure-Rust `log10` conversion to dBm.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::bus::{Ux3326I2cBus, Zx279201Bus, UX3326_I2C_ADDR};
use crate::hal::{OltError, Result};
use crate::regs::top;

/// User-facing transceiver model string.
pub const UX3326_MODEL_NAME: &str = "UX3326S";
/// Length of the UX3326S static initialization register block (`0x00..=0x27`).
pub const UX3326_INIT_BLOCK_LEN: usize = 40;
/// Total valid register span on UX3326S I2C slave `0x60` (`0x00..=0x37`).
pub const UX3326_REG_SPACE_LEN: usize = 0x38;
/// Exact calibration file size (`bob_ux3326.bin`, 1344 = `0x540` bytes).
pub const UX3326_CAL_SIZE: usize = 1344;
/// Offset of IEEE-754 LE DDM calibration doubles (`+0x4d8..=0x517`, 8 x 8 = 64 bytes).
pub const UX3326_CAL_DDM_OFFSET: usize = 0x4d8;
/// Offset of LUT enable flag in `bob_ux3326.bin`.
pub const UX3326_CAL_LUT_EN_OFFSET: usize = 0x539;
/// Offset of reflected IEEE 802.3 CRC32_LE over `0x000..0x53c`.
pub const UX3326_CAL_CRC_OFFSET: usize = 0x53c;

/// UX3326S I2C register offsets (`addr = 0x60`).
pub const REG_STATUS_00: u8 = 0x00;
pub const REG_SENTINEL_02: u8 = 0x02;
pub const REG_LASER_APC_08: u8 = 0x08;
pub const REG_DDM_TEMP_HI: u8 = 0x2e;
pub const REG_DDM_VCC_HI: u8 = 0x30;
pub const REG_DDM_BIAS_HI: u8 = 0x32;
pub const REG_DDM_TXP_HI: u8 = 0x34;

/// Default filesystem search order for UX3326S calibration blobs.
pub const DEFAULT_CAL_PATHS: &[&str] = &[
    "/lib/firmware/bob_ux3326.bin",
    "/lib/firmware/zte/bob_ux3326.bin",
    "/etc/bob_ux3326.bin",
    "/etc/zte/bob_ux3326.bin",
    "/tmp/bob_ux3326.bin",
    "/tmp/bob_ux3326s.bin",
    "/tagparam/bob_ux3326.bin",
    "/tagparam/BOB_UX3326.bin",
    "/tagparam/bob/bob_ux3326.bin",
];

// UX3326S transceiver diagnostic alarm thresholds (GPON B+/C+ Mini-OLT).
pub const UX3326_TEMP_WARN_HIGH_C: f64 = 68.0;
pub const UX3326_TEMP_ALARM_HIGH_C: f64 = 78.0;
pub const UX3326_TEMP_WARN_LOW_C: f64 = -5.0;
pub const UX3326_TEMP_ALARM_LOW_C: f64 = -15.0;
pub const UX3326_VCC_WARN_LOW_V: f64 = 3.05;
pub const UX3326_VCC_ALARM_LOW_V: f64 = 2.95;
pub const UX3326_VCC_WARN_HIGH_V: f64 = 3.55;
pub const UX3326_VCC_ALARM_HIGH_V: f64 = 3.65;
pub const UX3326_BIAS_WARN_MA: f64 = 70.0;
pub const UX3326_BIAS_ALARM_MA: f64 = 85.0;
pub const UX3326_TX_WARN_LOW_DBM: f64 = -5.0;
pub const UX3326_TX_ALARM_LOW_DBM: f64 = -8.0;
pub const UX3326_TX_WARN_HIGH_DBM: f64 = 6.0;
pub const UX3326_TX_ALARM_HIGH_DBM: f64 = 8.0;

const LOG10_2: f64 = 0.3010299956639812;
const LOG10_E: f64 = 0.4342944819032518;
const SQRT_2: f64 = 1.4142135623730951;

/// Reflected IEEE 802.3 CRC32_LE matching `bob_ux3326.bin` checksum at `+0x53c`.
pub const fn crc32_le(buf: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    let mut i = 0;
    while i < buf.len() {
        crc ^= buf[i] as u32;
        let mut b = 0;
        while b < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
            b += 1;
        }
        i += 1;
    }
    !crc
}

/// Zero-`libm` pure-Rust `log10(x)` using IEEE-754 exponent extraction + artanh series.
///
/// Uses only IEEE-754 bit operations and basic `+ - * /` arithmetic (zero `-lm` symbols).
/// Achieves `< 1e-10` absolute error across the full positive `f64` range.
pub fn pure_log10(mut x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x.is_infinite() {
        return f64::INFINITY;
    }

    let mut bits = x.to_bits();
    let mut exp = ((bits >> 52) & 0x7ff) as i32 - 1023;
    if exp == -1023 {
        // Normalize subnormal numbers by scaling by 2^54.
        x *= 18_014_398_509_481_984.0;
        bits = x.to_bits();
        exp = ((bits >> 52) & 0x7ff) as i32 - 1023 - 54;
    }

    let mant_bits = (bits & 0x000f_ffff_ffff_ffff) | (1023u64 << 52);
    let mut m = f64::from_bits(mant_bits); // m in [1.0, 2.0)

    // Fold m into [sqrt(0.5), sqrt(2.0)] so |t| <= (sqrt(2)-1)/(sqrt(2)+1) ~= 0.1716.
    if m > SQRT_2 {
        m *= 0.5;
        exp += 1;
    }

    let t = (m - 1.0) / (m + 1.0);
    let t2 = t * t;
    let ln_m = 2.0
        * t
        * (1.0
            + t2 * ((1.0 / 3.0)
                + t2 * ((1.0 / 5.0)
                    + t2 * ((1.0 / 7.0)
                        + t2 * ((1.0 / 9.0) + t2 * (1.0 / 11.0))))));

    (exp as f64) * LOG10_2 + ln_m * LOG10_E
}

/// Zero-`libm` SFF-8472 optical power conversion (`0.1 uW/LSB` -> `dBm`).
///
/// Formula: `dBm = 10 * log10(raw * 1e-4) = 10 * log10(raw) - 40.0`, returning `-40.0` at `raw == 0`.
pub fn raw01uw_to_dbm(raw: u16) -> f64 {
    if raw == 0 {
        return -40.0;
    }
    10.0 * pure_log10(raw as f64) - 40.0
}

/// IEEE-754 LE DDM calibration coefficients stored at `bob_ux3326.bin` `+0x4d8..=0x517`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ux3326DdmCoeffs {
    pub bias_slope: f64,
    pub bias_offset: f64,
    pub temp_slope: f64,
    pub temp_offset: f64,
    pub volt_slope: f64,
    pub volt_offset: f64,
    pub txp_slope: f64,
    pub txp_offset: f64,
}

impl Default for Ux3326DdmCoeffs {
    /// Live-verified UX3326S fallback coefficients when no calibration blob is present.
    fn default() -> Self {
        Self {
            bias_slope: 1.278,
            bias_offset: 0.0,
            temp_slope: 1.906392536,
            temp_offset: -28981.266,
            volt_slope: 0.917,
            volt_offset: 168.0,
            txp_slope: 5.591,
            txp_offset: 0.0,
        }
    }
}

impl Ux3326DdmCoeffs {
    /// Decodes the 8 IEEE-754 LE doubles from `+0x4d8..0x518` and validates physical sanity.
    pub fn from_cal_blob(cal: &[u8]) -> Result<Self> {
        if cal.len() < UX3326_CAL_DDM_OFFSET + 64 {
            return Err(OltError::InvalidArg(format!(
                "UX3326S 标定数据长度不足: {} 字节",
                cal.len()
            )));
        }
        let read_f64 = |off: usize| -> f64 {
            let mut b = [0u8; 8];
            b.copy_from_slice(&cal[off..off + 8]);
            f64::from_le_bytes(b)
        };
        let c = Self {
            bias_slope: read_f64(0x4d8),
            bias_offset: read_f64(0x4e0),
            temp_slope: read_f64(0x4e8),
            temp_offset: read_f64(0x4f0),
            volt_slope: read_f64(0x4f8),
            volt_offset: read_f64(0x500),
            txp_slope: read_f64(0x508),
            txp_offset: read_f64(0x510),
        };
        c.validate()?;
        Ok(c)
    }

    /// Validates that all coefficients are finite and slopes are strictly positive within sane bounds.
    pub fn validate(&self) -> Result<()> {
        let slopes = [
            ("bias_slope", self.bias_slope),
            ("temp_slope", self.temp_slope),
            ("volt_slope", self.volt_slope),
            ("txp_slope", self.txp_slope),
        ];
        for (name, v) in slopes {
            if !v.is_finite() || v <= 0.0 || v > 1.0e6 {
                return Err(OltError::Protocol(format!(
                    "UX3326S 标定斜率 {name} 异常: {v}"
                )));
            }
        }
        let offsets = [
            ("bias_offset", self.bias_offset),
            ("temp_offset", self.temp_offset),
            ("volt_offset", self.volt_offset),
            ("txp_offset", self.txp_offset),
        ];
        for (name, v) in offsets {
            if !v.is_finite() || v.abs() > 1.0e7 {
                return Err(OltError::Protocol(format!(
                    "UX3326S 标定偏置 {name} 异常: {v}"
                )));
            }
        }
        Ok(())
    }
}

/// Validated UX3326S calibration blob parsed from `bob_ux3326.bin`.
#[derive(Debug, Clone, PartialEq)]
pub struct Ux3326Calibration {
    pub init_block: [u8; UX3326_INIT_BLOCK_LEN],
    pub ddm: Ux3326DdmCoeffs,
    pub lut_enabled: bool,
    pub crc32: u32,
    pub source_path: Option<PathBuf>,
}

impl Ux3326Calibration {
    /// Parses and CRC32-validates a raw 1344-byte `bob_ux3326.bin` calibration image.
    pub fn parse_bytes(raw: &[u8]) -> Result<Self> {
        if raw.len() != UX3326_CAL_SIZE {
            return Err(OltError::InvalidArg(format!(
                "UX3326S 标定文件大小非法: 期望 {} 字节，实际 {} 字节",
                UX3326_CAL_SIZE,
                raw.len()
            )));
        }
        let calc = crc32_le(&raw[..UX3326_CAL_CRC_OFFSET]);
        let stored = u32::from_le_bytes([
            raw[UX3326_CAL_CRC_OFFSET],
            raw[UX3326_CAL_CRC_OFFSET + 1],
            raw[UX3326_CAL_CRC_OFFSET + 2],
            raw[UX3326_CAL_CRC_OFFSET + 3],
        ]);
        if calc != stored {
            return Err(OltError::Protocol(format!(
                "UX3326S 标定文件 CRC32 校验失败: 计算值 0x{calc:08x} != 存储值 0x{stored:08x}"
            )));
        }
        let ddm = Ux3326DdmCoeffs::from_cal_blob(raw)?;
        let mut init_block = [0u8; UX3326_INIT_BLOCK_LEN];
        init_block.copy_from_slice(&raw[..UX3326_INIT_BLOCK_LEN]);
        Ok(Self {
            init_block,
            ddm,
            lut_enabled: raw[UX3326_CAL_LUT_EN_OFFSET] != 0,
            crc32: stored,
            source_path: None,
        })
    }

    /// Loads and verifies a calibration blob from a single path.
    pub fn load_file(path: &Path) -> Result<Self> {
        let raw = fs::read(path).map_err(|e| {
            OltError::Io(format!("读取 UX3326S 标定文件 {} 失败: {e}", path.display()))
        })?;
        let mut cal = Self::parse_bytes(&raw)?;
        cal.source_path = Some(path.to_path_buf());
        Ok(cal)
    }

    /// Searches candidate paths in priority order and returns the first valid calibration blob.
    pub fn load_from_paths(paths: &[&Path]) -> Option<Self> {
        for path in paths {
            if let Ok(cal) = Self::load_file(path) {
                return Some(cal);
            }
        }
        None
    }

    /// Searches [`DEFAULT_CAL_PATHS`] for a valid `bob_ux3326.bin` calibration file.
    pub fn load_default() -> Option<Self> {
        let refs: Vec<&Path> = DEFAULT_CAL_PATHS.iter().map(Path::new).collect();
        Self::load_from_paths(&refs)
    }

    /// Encodes a valid CRC32-signed 1344-byte `bob_ux3326.bin` image (useful for fixtures/tests).
    pub fn build_blob(
        init_block: &[u8; UX3326_INIT_BLOCK_LEN],
        ddm: &Ux3326DdmCoeffs,
        lut_enabled: bool,
    ) -> Vec<u8> {
        let mut raw = vec![0u8; UX3326_CAL_SIZE];
        raw[..UX3326_INIT_BLOCK_LEN].copy_from_slice(init_block);
        raw[0x4d8..0x4e0].copy_from_slice(&ddm.bias_slope.to_le_bytes());
        raw[0x4e0..0x4e8].copy_from_slice(&ddm.bias_offset.to_le_bytes());
        raw[0x4e8..0x4f0].copy_from_slice(&ddm.temp_slope.to_le_bytes());
        raw[0x4f0..0x4f8].copy_from_slice(&ddm.temp_offset.to_le_bytes());
        raw[0x4f8..0x500].copy_from_slice(&ddm.volt_slope.to_le_bytes());
        raw[0x500..0x508].copy_from_slice(&ddm.volt_offset.to_le_bytes());
        raw[0x508..0x510].copy_from_slice(&ddm.txp_slope.to_le_bytes());
        raw[0x510..0x518].copy_from_slice(&ddm.txp_offset.to_le_bytes());
        raw[UX3326_CAL_LUT_EN_OFFSET] = u8::from(lut_enabled);
        let crc = crc32_le(&raw[..UX3326_CAL_CRC_OFFSET]);
        raw[UX3326_CAL_CRC_OFFSET..UX3326_CAL_CRC_OFFSET + 4].copy_from_slice(&crc.to_le_bytes());
        raw
    }
}

/// Decoded live DDM readings from UX3326S ADC registers `0x2e..=0x35`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ux3326DdmSample {
    pub raw_temp: u16,
    pub raw_vcc: u16,
    pub raw_bias: u16,
    pub raw_txp: u16,
    pub temp_c: f64,
    pub vcc_v: f64,
    pub bias_ma: f64,
    pub tx_power_dbm: f64,
}

impl Ux3326DdmSample {
    /// Decodes big-endian ADC registers `(0x2e, 0x30, 0x32, 0x34)` with calibrated coefficients.
    pub fn decode(
        raw_temp: u16,
        raw_vcc: u16,
        raw_bias: u16,
        raw_txp: u16,
        coeffs: &Ux3326DdmCoeffs,
    ) -> Self {
        let temp_c = ((raw_temp as f64) * coeffs.temp_slope + coeffs.temp_offset) / 256.0;
        let vcc_raw = ((raw_vcc as f64) * coeffs.volt_slope + coeffs.volt_offset) / 10_000.0;
        let vcc_v = if vcc_raw > 0.0 { vcc_raw } else { 0.0 };
        let bias_raw = ((raw_bias as f64) * coeffs.bias_slope + coeffs.bias_offset) / 500.0;
        let bias_ma = if bias_raw > 0.0 { bias_raw } else { 0.0 };

        let p01uw = (raw_txp as f64) * coeffs.txp_slope + coeffs.txp_offset;
        let tx_power_dbm = if p01uw <= 0.5 {
            -40.0
        } else if p01uw >= 65_535.0 {
            raw01uw_to_dbm(65_535)
        } else {
            raw01uw_to_dbm((p01uw + 0.5) as u16)
        };

        Self {
            raw_temp,
            raw_vcc,
            raw_bias,
            raw_txp,
            temp_c,
            vcc_v,
            bias_ma,
            tx_power_dbm,
        }
    }
}

/// Optical attenuation & transceiver health alarm level (`正常` / `预警` / `告警` / `未知`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ux3326AlarmLevel {
    Normal,
    Warning,
    Alarm,
    Unknown,
}

impl Ux3326AlarmLevel {
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Normal => "正常",
            Self::Warning => "预警",
            Self::Alarm => "告警",
            Self::Unknown => "未知",
        }
    }
}

/// Evaluates UX3326S transceiver alarm level from hardware readiness, brown-out state, and DDM.
pub fn evaluate_alarm_level(
    hw_ready: bool,
    brownout_alarm: bool,
    laser_on: bool,
    ddm: Option<&Ux3326DdmSample>,
) -> Ux3326AlarmLevel {
    if brownout_alarm {
        return Ux3326AlarmLevel::Alarm;
    }
    if !hw_ready {
        return Ux3326AlarmLevel::Unknown;
    }
    let Some(s) = ddm else {
        return Ux3326AlarmLevel::Unknown;
    };

    if !s.temp_c.is_finite()
        || !s.vcc_v.is_finite()
        || !s.bias_ma.is_finite()
        || !s.tx_power_dbm.is_finite()
    {
        return Ux3326AlarmLevel::Unknown;
    }

    let critical_env = s.temp_c >= UX3326_TEMP_ALARM_HIGH_C
        || s.temp_c <= UX3326_TEMP_ALARM_LOW_C
        || s.vcc_v < UX3326_VCC_ALARM_LOW_V
        || s.vcc_v > UX3326_VCC_ALARM_HIGH_V
        || s.bias_ma >= UX3326_BIAS_ALARM_MA;
    let critical_tx = laser_on
        && (s.tx_power_dbm < UX3326_TX_ALARM_LOW_DBM || s.tx_power_dbm > UX3326_TX_ALARM_HIGH_DBM);
    if critical_env || critical_tx {
        return Ux3326AlarmLevel::Alarm;
    }

    let warn_env = s.temp_c >= UX3326_TEMP_WARN_HIGH_C
        || s.temp_c <= UX3326_TEMP_WARN_LOW_C
        || s.vcc_v < UX3326_VCC_WARN_LOW_V
        || s.vcc_v > UX3326_VCC_WARN_HIGH_V
        || s.bias_ma >= UX3326_BIAS_WARN_MA;
    let warn_tx = laser_on
        && (s.tx_power_dbm < UX3326_TX_WARN_LOW_DBM || s.tx_power_dbm > UX3326_TX_WARN_HIGH_DBM);
    if warn_env || warn_tx {
        return Ux3326AlarmLevel::Warning;
    }

    Ux3326AlarmLevel::Normal
}

/// Structured UX3326S transceiver diagnostics exported by `zwrt-olt diag` and `status["光模块"]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Ux3326DiagSnapshot {
    pub model: &'static str,
    pub hw_ready: bool,
    pub gpio6_released: bool,
    pub init_verified: bool,
    pub brownout_alarm: bool,
    pub laser_on: bool,
    pub cal_loaded: bool,
    pub tx_power_dbm: Option<f64>,
    pub bias_ma: Option<f64>,
    pub vcc_v: Option<f64>,
    pub temp_c: Option<f64>,
    pub alarm_level: Ux3326AlarmLevel,
}

impl Ux3326DiagSnapshot {
    /// Returns a safe degraded snapshot when I2C/BOSA hardware is absent or uninitialized.
    pub fn unavailable(laser_on: bool, cal_loaded: bool, gpio6_released: bool) -> Self {
        Self {
            model: UX3326_MODEL_NAME,
            hw_ready: false,
            gpio6_released,
            init_verified: false,
            brownout_alarm: false,
            laser_on,
            cal_loaded,
            tx_power_dbm: None,
            bias_ma: None,
            vcc_v: None,
            temp_c: None,
            alarm_level: Ux3326AlarmLevel::Unknown,
        }
    }
}

/// Stateful UX3326S BOSA transceiver manager (GPIO6 reset gating, 40B init, sentinel, DDM).
pub struct Ux3326Transceiver {
    i2c: Arc<dyn Ux3326I2cBus>,
    cal: Option<Ux3326Calibration>,
    hw_ready: bool,
    gpio6_released: bool,
    init_verified: bool,
    brownout_alarm: bool,
    last_ddm: Option<Ux3326DdmSample>,
    poll_seq: u32,
    sleep_enabled: bool,
}

impl Ux3326Transceiver {
    pub fn new(i2c: Arc<dyn Ux3326I2cBus>, cal: Option<Ux3326Calibration>) -> Self {
        Self {
            i2c,
            cal,
            hw_ready: false,
            gpio6_released: false,
            init_verified: false,
            brownout_alarm: false,
            last_ddm: None,
            poll_seq: 0,
            sleep_enabled: true,
        }
    }

    /// Disables real hardware settle sleeps for deterministic offline unit testing.
    pub fn with_sleep_enabled(mut self, enabled: bool) -> Self {
        self.sleep_enabled = enabled;
        self
    }

    pub fn i2c(&self) -> &Arc<dyn Ux3326I2cBus> {
        &self.i2c
    }

    pub fn calibration(&self) -> Option<&Ux3326Calibration> {
        self.cal.as_ref()
    }

    pub fn is_hw_ready(&self) -> bool {
        self.hw_ready
    }

    pub fn is_gpio6_released(&self) -> bool {
        self.gpio6_released
    }

    pub fn is_init_verified(&self) -> bool {
        self.init_verified
    }

    pub fn has_brownout_alarm(&self) -> bool {
        self.brownout_alarm
    }

    pub fn last_ddm(&self) -> Option<Ux3326DdmSample> {
        self.last_ddm
    }

    fn settle_ms(&self, ms: u64) {
        if self.sleep_enabled && ms > 0 {
            thread::sleep(Duration::from_millis(ms));
        }
    }

    /// Proactively releases ZX279201 GPIO6 (`0x000038 BIT6 = 1`) before first I2C access.
    ///
    /// Skips reset pulses when `BIT6` is already HIGH (preserving active calibration on restart).
    pub fn ensure_gpio6_released(&mut self, spi_bus: &dyn Zx279201Bus) -> Result<bool> {
        let cur = spi_bus.read32(top::REG_GPIO_DIR_OUT)?;
        if (cur & top::GPIO6_UX3326_RST_N_BIT) != 0 {
            self.gpio6_released = true;
            return Ok(false);
        }
        spi_bus.write32(top::REG_GPIO_DIR_OUT, top::GPIO6_UX3326_RST_N_BIT)?;
        self.settle_ms(5);
        self.gpio6_released = true;
        Ok(true)
    }

    /// Pulses ZX279201 GPIO6 LOW 11 ms -> HIGH 2 ms to recover an unresponsive UX3326S.
    pub fn pulse_hw_reset(&mut self, spi_bus: &dyn Zx279201Bus) -> Result<()> {
        spi_bus.write32(top::REG_GPIO_DIR_OUT, 0)?;
        self.gpio6_released = false;
        self.hw_ready = false;
        self.init_verified = false;
        self.settle_ms(11);
        spi_bus.write32(top::REG_GPIO_DIR_OUT, top::GPIO6_UX3326_RST_N_BIT)?;
        self.settle_ms(2);
        self.gpio6_released = true;
        Ok(())
    }

    /// Forces ZX279201 GPIO6 LOW (`0x000038 BIT6 = 0`) to hold UX3326S in safe hardware reset.
    pub fn assert_hw_reset_low(&mut self, spi_bus: &dyn Zx279201Bus) -> Result<()> {
        self.gpio6_released = false;
        self.hw_ready = false;
        self.init_verified = false;
        spi_bus.write32(top::REG_GPIO_DIR_OUT, 0)
    }

    /// Verifies that all 40 bytes (`0x00..=0x27`, including reg `0x08`) match the loaded calibration.
    pub fn verify_init_block(&self) -> Result<bool> {
        let Some(ref cal) = self.cal else {
            return Ok(false);
        };
        for r in 0..UX3326_INIT_BLOCK_LEN {
            let cur = self.i2c.read_reg(UX3326_I2C_ADDR, r as u8)?;
            if cur != cal.init_block[r] {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Writes the full 40-byte init block (`0x00..=0x27`) at 1 ms/byte and verifies every byte.
    pub fn program_and_verify_init_block(&mut self) -> Result<()> {
        let init_block = match self.cal {
            Some(ref cal) => cal.init_block,
            None => {
                self.init_verified = false;
                return Err(OltError::InvalidArg(
                    "未加载 UX3326S 标定文件，无法写入 40 字节初始化表".to_string(),
                ));
            }
        };

        for (r, &expected) in init_block.iter().enumerate() {
            self.i2c.write_reg(UX3326_I2C_ADDR, r as u8, expected)?;
            self.settle_ms(1);
        }

        for (r, &expected) in init_block.iter().enumerate() {
            let actual = self.i2c.read_reg(UX3326_I2C_ADDR, r as u8)?;
            if actual != expected {
                self.init_verified = false;
                return Err(OltError::Bus(format!(
                    "UX3326S 40 字节初始化回读校验失败: 寄存器 0x{r:02x} 期望 0x{expected:02x} 实测 0x{actual:02x}"
                )));
            }
        }

        self.init_verified = true;
        Ok(())
    }

    /// Full UX3326S cold/warm bring-up:
    /// 1. Release GPIO6 (`BIT6=1`) if held low;
    /// 2. Probe I2C `0x60` reg `0x00`; if unresponsive or `0xff`, pulse GPIO6 reset and retry;
    /// 3. Verify or program+verify the full 40-byte init block (`0x00..=0x27`);
    /// 4. Sample live DDM ADC registers (`0x2e..=0x35`).
    pub fn initialize(&mut self, spi_bus: &dyn Zx279201Bus, laser_on: bool) -> Result<Ux3326DiagSnapshot> {
        self.ensure_gpio6_released(spi_bus)?;

        let first_probe = self.i2c.read_reg(UX3326_I2C_ADDR, REG_STATUS_00);
        let responsive = matches!(first_probe, Ok(v) if v != 0xff);
        if !responsive {
            self.pulse_hw_reset(spi_bus)?;
            let id0 = self.i2c.read_reg(UX3326_I2C_ADDR, REG_STATUS_00)?;
            if id0 == 0xff {
                self.hw_ready = false;
                self.init_verified = false;
                return Err(OltError::Bus(format!(
                    "UX3326S 在 {} (0x{:02x}) 无有效应答 (reg0=0xff)",
                    self.i2c.bus_label(),
                    UX3326_I2C_ADDR
                )));
            }
        }

        self.hw_ready = true;
        if self.cal.is_some() {
            if self.verify_init_block()? {
                self.init_verified = true;
                self.brownout_alarm = false;
            } else {
                self.program_and_verify_init_block()?;
                self.brownout_alarm = false;
            }
        } else {
            self.init_verified = false;
        }

        let _ = self.sample_ddm()?;
        Ok(self.snapshot(laser_on))
    }

    /// Reads live DDM ADC registers `0x2e..=0x35` and decodes temperature, Vcc, bias, and TX dBm.
    pub fn sample_ddm(&mut self) -> Result<Ux3326DdmSample> {
        let raw_t = self.i2c.read_be16(UX3326_I2C_ADDR, REG_DDM_TEMP_HI)?;
        let raw_v = self.i2c.read_be16(UX3326_I2C_ADDR, REG_DDM_VCC_HI)?;
        let raw_b = self.i2c.read_be16(UX3326_I2C_ADDR, REG_DDM_BIAS_HI)?;
        let raw_p = self.i2c.read_be16(UX3326_I2C_ADDR, REG_DDM_TXP_HI)?;
        let coeffs = self.cal.as_ref().map(|c| c.ddm).unwrap_or_default();
        let sample = Ux3326DdmSample::decode(raw_t, raw_v, raw_b, raw_p, &coeffs);
        self.last_ddm = Some(sample);
        self.hw_ready = true;
        Ok(sample)
    }

    /// Inspects registers `0x02` and `0x08` for brown-out / POR corruption.
    ///
    /// Returns `Ok(true)` when a brown-out mismatch was detected (and optionally re-initializes
    /// the 40-byte block if `auto_reinit` is true), or `Ok(false)` when both sentinels match.
    pub fn check_brownout_sentinel(&mut self, auto_reinit: bool) -> Result<bool> {
        let Some(ref cal) = self.cal else {
            return Ok(false);
        };
        let exp2 = cal.init_block[REG_SENTINEL_02 as usize];
        let exp8 = cal.init_block[REG_LASER_APC_08 as usize];
        let s2 = self.i2c.read_reg(UX3326_I2C_ADDR, REG_SENTINEL_02)?;
        let s8 = self.i2c.read_reg(UX3326_I2C_ADDR, REG_LASER_APC_08)?;

        let mismatch_02 = s2 != exp2 && s2 != 0xff;
        let mismatch_08 = s8 != exp8 && s8 != 0xff;
        if mismatch_02 || mismatch_08 {
            self.brownout_alarm = true;
            self.init_verified = false;
            if auto_reinit {
                self.program_and_verify_init_block()?;
            }
            return Ok(true);
        }

        self.brownout_alarm = false;
        Ok(false)
    }

    /// Periodic poll called from the OLT service loop: samples live DDM and runs sentinel checks.
    pub fn poll_periodic(&mut self, auto_reinit: bool) -> Result<bool> {
        self.poll_seq = self.poll_seq.wrapping_add(1);
        let _ = self.sample_ddm()?;
        if self.cal.is_some() && (self.poll_seq & 0x0f) == 0 {
            return self.check_brownout_sentinel(auto_reinit);
        }
        Ok(false)
    }

    /// Non-destructive read-only diagnostic probe (safe even when hardware or calibration is absent).
    pub fn probe_readonly(
        &mut self,
        spi_bus: Option<&dyn Zx279201Bus>,
        laser_on: bool,
    ) -> Ux3326DiagSnapshot {
        if let Some(bus) = spi_bus {
            if let Ok(gpio) = bus.read32(top::REG_GPIO_DIR_OUT) {
                self.gpio6_released = (gpio & top::GPIO6_UX3326_RST_N_BIT) != 0;
            }
        }

        match self.i2c.read_reg(UX3326_I2C_ADDR, REG_STATUS_00) {
            Ok(id0) if id0 != 0xff => {
                self.hw_ready = true;
                if self.cal.is_some() {
                    self.init_verified = self.verify_init_block().unwrap_or(false);
                    let _ = self.check_brownout_sentinel(false);
                }
                let _ = self.sample_ddm();
            }
            _ => {
                self.hw_ready = false;
                self.init_verified = false;
                self.last_ddm = None;
            }
        }
        self.snapshot(laser_on)
    }

    /// Builds the structured diagnostic snapshot matching `diag` and `status["光模块"]`.
    pub fn snapshot(&self, laser_on: bool) -> Ux3326DiagSnapshot {
        let alarm_level = evaluate_alarm_level(
            self.hw_ready,
            self.brownout_alarm,
            laser_on,
            self.last_ddm.as_ref(),
        );
        Ux3326DiagSnapshot {
            model: UX3326_MODEL_NAME,
            hw_ready: self.hw_ready,
            gpio6_released: self.gpio6_released,
            init_verified: self.init_verified,
            brownout_alarm: self.brownout_alarm,
            laser_on,
            cal_loaded: self.cal.is_some(),
            tx_power_dbm: self.last_ddm.map(|d| d.tx_power_dbm),
            bias_ma: self.last_ddm.map(|d| d.bias_ma),
            vcc_v: self.last_ddm.map(|d| d.vcc_v),
            temp_c: self.last_ddm.map(|d| d.temp_c),
            alarm_level,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::{InMemoryBus, LaserSafetyGuard, MockUx3326I2c};

    fn sample_init_block() -> [u8; UX3326_INIT_BLOCK_LEN] {
        let mut blk = [0u8; UX3326_INIT_BLOCK_LEN];
        for (i, b) in blk.iter_mut().enumerate() {
            *b = ((i as u8).wrapping_mul(7)).wrapping_add(0x11);
        }
        // Distinct non-zero sentinel bytes at 0x02 and 0x08 (laser/APC control).
        blk[0x00] = 0x10;
        blk[REG_SENTINEL_02 as usize] = 0x4c;
        blk[REG_LASER_APC_08 as usize] = 0xa5;
        blk
    }

    #[test]
    fn pure_rust_log10_and_raw01uw_dbm_accuracy() {
        assert_eq!(raw01uw_to_dbm(0), -40.0);
        assert!((raw01uw_to_dbm(1) - (-40.0)).abs() < 1e-9);
        assert!((raw01uw_to_dbm(10) - (-30.0)).abs() < 1e-9);
        assert!((raw01uw_to_dbm(100) - (-20.0)).abs() < 1e-9);
        assert!((raw01uw_to_dbm(1_000) - (-10.0)).abs() < 1e-9);
        assert!((raw01uw_to_dbm(10_000) - 0.0).abs() < 1e-9);
        assert!((raw01uw_to_dbm(20_000) - 3.0102999566).abs() < 1e-6);
        // Live-verified G7615AV5 point: ~5675 (0.1 uW) -> -2.460 dBm
        assert!((raw01uw_to_dbm(5_675) - (-2.4603)).abs() < 1e-3);
        assert!((raw01uw_to_dbm(65_535) - 8.164733).abs() < 1e-4);

        // Verify pure_log10 across orders of magnitude including sub-unity & large values.
        for &(x, expect) in &[
            (0.001, -3.0),
            (0.5, -0.30102999566),
            (1.0, 0.0),
            (2.0, 0.30102999566),
            (3.1622776601683795, 0.5),
            (10.0, 1.0),
            (12345.0, 4.09149109427),
            (1.0e9, 9.0),
        ] {
            let got = pure_log10(x);
            assert!(
                (got - expect).abs() < 1e-8,
                "pure_log10({x}) = {got}, expected {expect}"
            );
        }
        assert!(pure_log10(-1.0).is_nan());
        assert!(pure_log10(0.0).is_infinite() && pure_log10(0.0).is_sign_negative());
    }

    #[test]
    fn cal_blob_ieee754_le_decode_crc_and_ddm_precision() {
        let coeffs = Ux3326DdmCoeffs::default();
        let init = sample_init_block();
        let mut blob = Ux3326Calibration::build_blob(&init, &coeffs, true);

        let parsed = Ux3326Calibration::parse_bytes(&blob).unwrap();
        assert_eq!(parsed.init_block, init);
        assert_eq!(parsed.ddm, coeffs);
        assert!(parsed.lut_enabled);

        // Decode G7615AV5-like live ADC readings:
        // temp ~ 55.0 C: raw_t = (55 * 256 + 28981.266) / 1.906392536 ~= 22588
        // vcc  ~ 3.30 V: raw_v = (3.30 * 10000 - 168.0) / 0.917 ~= 35804
        // bias ~ 19.0 mA: raw_b = (19.0 * 500) / 1.278 ~= 7433
        // txp  ~ -2.46 dBm (5675 * 0.1 uW): raw_p = 5675 / 5.591 ~= 1015
        let sample = Ux3326DdmSample::decode(22_588, 35_804, 7_433, 1_015, &parsed.ddm);
        assert!((sample.temp_c - 55.0).abs() < 0.1, "temp={}", sample.temp_c);
        assert!((sample.vcc_v - 3.30).abs() < 0.01, "vcc={}", sample.vcc_v);
        assert!((sample.bias_ma - 19.0).abs() < 0.1, "bias={}", sample.bias_ma);
        assert!(
            (sample.tx_power_dbm - (-2.46)).abs() < 0.05,
            "tx={}",
            sample.tx_power_dbm
        );
        assert_eq!(
            evaluate_alarm_level(true, false, true, Some(&sample)),
            Ux3326AlarmLevel::Normal
        );

        // Corrupt 1 byte -> CRC32 rejection
        blob[0x4e0] ^= 0x01;
        assert!(Ux3326Calibration::parse_bytes(&blob).is_err());

        // Invalid NaN / negative slope -> sanity rejection even with valid CRC
        let bad_coeffs = Ux3326DdmCoeffs {
            txp_slope: -1.0,
            ..coeffs
        };
        let bad_blob = Ux3326Calibration::build_blob(&init, &bad_coeffs, false);
        assert!(Ux3326Calibration::parse_bytes(&bad_blob).is_err());
    }

    #[test]
    fn gpio6_release_40b_init_readback_failure_and_drop_reset() {
        let spi = Arc::new(InMemoryBus::new_zx279201());
        let i2c = Arc::new(MockUx3326I2c::with_gpio6_bus(spi.clone()));
        let init = sample_init_block();
        let cal = Ux3326Calibration::parse_bytes(&Ux3326Calibration::build_blob(
            &init,
            &Ux3326DdmCoeffs::default(),
            true,
        ))
        .unwrap();

        // Seed realistic DDM ADC values at 0x2e..=0x35
        i2c.seed_be16(REG_DDM_TEMP_HI, 22_588);
        i2c.seed_be16(REG_DDM_VCC_HI, 35_804);
        i2c.seed_be16(REG_DDM_BIAS_HI, 7_433);
        i2c.seed_be16(REG_DDM_TXP_HI, 1_015);

        // Cold boot: GPIO6 BIT6 is LOW -> transceiver unreachable until released
        assert_eq!(spi.peek_reg(top::REG_GPIO_DIR_OUT) & top::GPIO6_UX3326_RST_N_BIT, 0);

        {
            let _guard = LaserSafetyGuard::arm(spi.clone(), 0, None, None).unwrap();
            let mut xcvr = Ux3326Transceiver::new(i2c.clone(), Some(cal.clone()))
                .with_sleep_enabled(false);

            let snap = xcvr.initialize(spi.as_ref(), true).unwrap();
            assert!(snap.hw_ready);
            assert!(snap.gpio6_released);
            assert!(snap.init_verified);
            assert!(!snap.brownout_alarm);
            assert!(snap.cal_loaded);
            assert_eq!(snap.alarm_level, Ux3326AlarmLevel::Normal);
            assert_eq!(i2c.write_log().len(), UX3326_INIT_BLOCK_LEN);
            assert_eq!(i2c.peek_reg(REG_LASER_APC_08), init[REG_LASER_APC_08 as usize]);

            // Second init while GPIO6 is already HIGH & 40B matches must NOT re-write or pulse!
            i2c.clear_write_log();
            let snap2 = xcvr.initialize(spi.as_ref(), true).unwrap();
            assert!(snap2.init_verified);
            assert!(i2c.write_log().is_empty());

            // Inject readback mismatch on reg 0x08 -> program_and_verify MUST fail!
            i2c.inject_stuck_reg(REG_LASER_APC_08, 0x00);
            assert!(xcvr.program_and_verify_init_block().is_err());
            assert!(!xcvr.is_init_verified());
            i2c.clear_stuck_reg(REG_LASER_APC_08);
            xcvr.program_and_verify_init_block().unwrap();
            assert!(xcvr.is_init_verified());
        }

        // LaserSafetyGuard dropped -> GPIO6 BIT6 MUST be forced LOW (hardware reset)!
        assert_eq!(spi.peek_reg(top::REG_GPIO_DIR_OUT) & top::GPIO6_UX3326_RST_N_BIT, 0);
    }

    #[test]
    fn brownout_sentinel_detects_reg_02_and_08_and_heals() {
        let spi = Arc::new(InMemoryBus::new_zx279201());
        let i2c = Arc::new(MockUx3326I2c::with_gpio6_bus(spi.clone()));
        let init = sample_init_block();
        let cal = Ux3326Calibration::parse_bytes(&Ux3326Calibration::build_blob(
            &init,
            &Ux3326DdmCoeffs::default(),
            true,
        ))
        .unwrap();

        let mut xcvr = Ux3326Transceiver::new(i2c.clone(), Some(cal)).with_sleep_enabled(false);
        xcvr.initialize(spi.as_ref(), true).unwrap();
        assert!(!xcvr.check_brownout_sentinel(false).unwrap());

        // Case 1: Brown-out corrupts reg 0x02 -> detected & alarm raised
        i2c.inject_brownout(REG_SENTINEL_02, 0x00);
        assert!(xcvr.check_brownout_sentinel(false).unwrap());
        assert!(xcvr.has_brownout_alarm());
        assert!(!xcvr.is_init_verified());
        assert_eq!(xcvr.snapshot(true).alarm_level, Ux3326AlarmLevel::Alarm);

        // Self-heal via auto_reinit -> 40B reprogrammed & verified
        assert!(xcvr.check_brownout_sentinel(true).unwrap());
        assert!(xcvr.is_init_verified());
        assert_eq!(i2c.peek_reg(REG_SENTINEL_02), init[REG_SENTINEL_02 as usize]);
        // Next clean check clears brownout alarm
        assert!(!xcvr.check_brownout_sentinel(false).unwrap());
        assert!(!xcvr.has_brownout_alarm());

        // Case 2: Brown-out corrupts reg 0x08 (laser/APC) -> detected & auto-healed
        i2c.inject_brownout(REG_LASER_APC_08, 0x11);
        assert!(xcvr.check_brownout_sentinel(true).unwrap());
        assert!(xcvr.has_brownout_alarm());
        assert_eq!(i2c.peek_reg(REG_LASER_APC_08), init[REG_LASER_APC_08 as usize]);
        assert!(!xcvr.check_brownout_sentinel(false).unwrap());
        assert!(!xcvr.has_brownout_alarm());
    }

    #[test]
    fn alarm_level_thresholds_and_missing_cal_safe_degradation() {
        let spi = Arc::new(InMemoryBus::new_zx279201());
        let i2c = Arc::new(MockUx3326I2c::with_gpio6_bus(spi.clone()));
        i2c.seed_be16(REG_DDM_TEMP_HI, 22_588);
        i2c.seed_be16(REG_DDM_VCC_HI, 35_804);
        i2c.seed_be16(REG_DDM_BIAS_HI, 7_433);
        i2c.seed_be16(REG_DDM_TXP_HI, 0); // laser off -> -40 dBm

        // Missing calibration file -> safely degrades without panic; laser OFF does not false-alarm
        let mut xcvr = Ux3326Transceiver::new(i2c.clone(), None).with_sleep_enabled(false);
        let snap = xcvr.initialize(spi.as_ref(), false).unwrap();
        assert!(snap.hw_ready);
        assert!(!snap.cal_loaded);
        assert!(!snap.init_verified);
        assert_eq!(snap.alarm_level, Ux3326AlarmLevel::Normal);

        // With laser_on=true and -40 dBm TX power -> Alarm!
        assert_eq!(xcvr.snapshot(true).alarm_level, Ux3326AlarmLevel::Alarm);

        // High temperature warning (70 C) and critical alarm (80 C)
        let warn_ddm = Ux3326DdmSample {
            raw_temp: 0,
            raw_vcc: 0,
            raw_bias: 0,
            raw_txp: 0,
            temp_c: 70.0,
            vcc_v: 3.30,
            bias_ma: 20.0,
            tx_power_dbm: -2.4,
        };
        assert_eq!(
            evaluate_alarm_level(true, false, true, Some(&warn_ddm)),
            Ux3326AlarmLevel::Warning
        );
        let crit_ddm = Ux3326DdmSample {
            temp_c: 80.0,
            ..warn_ddm
        };
        assert_eq!(
            evaluate_alarm_level(true, false, true, Some(&crit_ddm)),
            Ux3326AlarmLevel::Alarm
        );
    }
}
