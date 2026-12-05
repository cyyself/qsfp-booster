//! A module's management memory (2-wire address 0x50) and what it says:
//! identity, live monitors, alarm / warning thresholds.
//!
//! SFF-8636 (QSFP+ / QSFP28) is decoded in full; CMIS modules (QSFP-DD, QSFP+
//! with CMIS) get the identity, temperature, supply voltage, module state, the
//! lane monitors of page 11h and the thresholds of page 02h. All offsets
//! below are byte addresses as the specifications give them: 0-127 is the
//! lower page, 128-255 the selected upper page.

use serde::Serialize;

use crate::sff8024;
use crate::units::mw_to_dbm;

/// Lanes of a QSFP module.
pub const LANES: usize = 4;

/// The memory map a module uses, from its identifier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MemMap {
    Sff8636,
    Cmis,
    #[default]
    Unknown,
}

impl MemMap {
    pub fn from_identifier(id: u8) -> MemMap {
        match id {
            0x0C | 0x0D | 0x11 => MemMap::Sff8636,
            0x18 | 0x19 | 0x1E..=0x25 => MemMap::Cmis,
            _ => MemMap::Unknown,
        }
    }
}

/// SFF-8636 lower page.
pub mod sff8636 {
    pub const STATUS: usize = 2;
    pub const STATUS_DATA_NOT_READY: u8 = 0x01;
    pub const STATUS_FLAT_MEM: u8 = 0x04;
    pub const LOS: usize = 3;
    pub const FAULT: usize = 4;
    pub const LOL: usize = 5;
    pub const TEMP_FLAGS: usize = 6;
    pub const VCC_FLAGS: usize = 7;
    pub const RX_POWER_FLAGS: usize = 9;
    pub const TX_BIAS_FLAGS: usize = 11;
    pub const TX_POWER_FLAGS: usize = 13;
    pub const TEMPERATURE: usize = 22;
    pub const VCC: usize = 26;
    pub const RX_POWER: usize = 34;
    pub const TX_BIAS: usize = 42;
    pub const TX_POWER: usize = 50;
    pub const TX_DISABLE: usize = 86;
    /// Byte 98: Tx CDR on (bits 7-4, lane 4 first), Rx CDR on (bits 3-0).
    pub const CDR_CONTROL: usize = 98;
    pub const POWER_CONTROL: usize = 93;
    /// Byte 93: Power_override (bit 0), Power_set (bit 1), High Power Class
    /// Enable for classes 5-7 (bit 2) and for class 8 (bit 3).
    pub const POWER_OVERRIDE: u8 = 0x01;
    pub const POWER_SET: u8 = 0x02;
    pub const HIGH_POWER_5_7: u8 = 0x04;
    pub const HIGH_POWER_8: u8 = 0x08;
    /// Class 8 maximum power, 0.1 W units.
    pub const MAX_POWER_CLASS8: usize = 107;
    pub const PAGE_SELECT: usize = 127;
    /// Upper page 03h: the thresholds.
    pub const THRESHOLD_PAGE: u8 = 0x03;
}

/// CMIS lower page and the pages used here.
pub mod cmis {
    pub const MEMORY_MODEL: usize = 2;
    pub const MEMORY_MODEL_FLAT: u8 = 0x80;
    pub const MODULE_STATE: usize = 3;
    pub const MODULE_FLAGS: usize = 9;
    pub const TEMPERATURE: usize = 14;
    pub const VCC: usize = 16;
    /// Byte 26 bit 4: LowPwrRequestSW.
    pub const MODULE_CONTROL: usize = 26;
    pub const LOW_POWER_REQUEST_SW: u8 = 0x10;
    pub const MEDIA_TYPE: usize = 85;
    pub const PAGE_SELECT: usize = 127;
    pub const ADVERTISING_PAGE: u8 = 0x01;
    pub const THRESHOLD_PAGE: u8 = 0x02;
    pub const LANE_PAGE: u8 = 0x11;
    /// Page 11h, Active Control Set: CDREnableTx / CDREnableRx, a bit per lane.
    pub const CDR_ENABLE_TX: usize = 221;
    pub const CDR_ENABLE_RX: usize = 222;
}

/// The memory read from a module: the lower page and the upper pages read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemImage {
    pub lower: [u8; 128],
    pages: Vec<(u8, [u8; 128])>,
}

impl MemImage {
    pub fn new(lower: [u8; 128]) -> MemImage {
        MemImage { lower, pages: Vec::new() }
    }

    pub fn set_page(&mut self, page: u8, data: [u8; 128]) {
        match self.pages.iter_mut().find(|(p, _)| *p == page) {
            Some(slot) => slot.1 = data,
            None => self.pages.push((page, data)),
        }
    }

    pub fn page(&self, page: u8) -> Option<&[u8; 128]> {
        self.pages.iter().find(|(p, _)| *p == page).map(|(_, d)| d)
    }

    /// The memory as seen with upper page `page` selected.
    pub fn view(&self, page: u8) -> Option<View<'_>> {
        self.page(page).map(|upper| View { lower: &self.lower, upper })
    }
}

/// Bytes 0-255 of the memory with one upper page selected.
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub lower: &'a [u8; 128],
    pub upper: &'a [u8; 128],
}

impl View<'_> {
    pub fn b(&self, offset: usize) -> u8 {
        if offset < 128 {
            self.lower[offset]
        } else {
            self.upper[offset - 128]
        }
    }

    pub fn u16(&self, offset: usize) -> u16 {
        u16::from(self.b(offset)) << 8 | u16::from(self.b(offset + 1))
    }

    pub fn i16(&self, offset: usize) -> i16 {
        self.u16(offset) as i16
    }

    /// An ASCII field, trailing spaces / NULs removed, anything not printable
    /// shown as '?'.
    pub fn text(&self, offset: usize, len: usize) -> String {
        let s: String = (offset..offset + len)
            .map(|o| self.b(o))
            .map(|c| if (0x20..0x7F).contains(&c) { c as char } else if c == 0 { ' ' } else { '?' })
            .collect();
        s.trim_end().to_owned()
    }
}

fn u16_at(bytes: &[u8; 128], offset: usize) -> u16 {
    u16::from(bytes[offset]) << 8 | u16::from(bytes[offset + 1])
}

/// What a module is: read once when it is inserted.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Identity {
    pub identifier: u8,
    /// "QSFP28", "QSFP+", ...
    pub kind: String,
    pub mem_map: MemMap,
    /// The memory map revision (SFF-8636 byte 1, CMIS byte 1).
    pub revision: u8,
    /// Upper pages other than 00h exist (not flat memory).
    pub paged: bool,
    pub vendor: String,
    pub vendor_oui: String,
    pub part_number: String,
    pub vendor_rev: String,
    pub serial: String,
    pub date_code: String,
    pub connector: String,
    /// Compliance / media names.
    pub media: Vec<String>,
    pub technology: String,
    /// A passive copper cable: no electronics, no monitors.
    pub passive_copper: bool,
    pub length: Option<String>,
    pub wavelength_nm: Option<f32>,
    /// SFF-8679 power class 1-8.
    pub power_class: u8,
    pub max_power_w: f32,
    pub nominal_rate_gbd: Option<f32>,
    pub max_case_temp_c: Option<u8>,
    /// Rx power is average power (else OMA).
    pub rx_power_average: bool,
    pub has_temperature: bool,
    pub has_tx_power: bool,
    /// CMIS Tx bias scaling (1, 2 or 4).
    #[serde(skip)]
    pub tx_bias_scale: u8,
    /// The clock and data recovery (retimer) on the electrical input from
    /// the host, and on the output to the host.
    pub tx_cdr: CdrCaps,
    pub rx_cdr: CdrCaps,
}

/// What the module says of its CDR on one side (SFF-8636 page 00h bytes 129
/// and 194, CMIS page 01h bytes 157/158 and 161/162).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CdrCaps {
    pub present: bool,
    /// The host can turn it off (bypass it).
    pub bypassable: bool,
    /// The module flags a loss of lock per lane.
    pub lol_flag: bool,
}

impl CdrCaps {
    /// "none", or what it can do: "bypassable, lock flags".
    pub fn describe(&self) -> String {
        if !self.present {
            return "none".to_owned();
        }
        format!(
            "{}, {}",
            if self.bypassable { "bypassable" } else { "always on" },
            if self.lol_flag { "lock flags" } else { "no lock flags" }
        )
    }
}

/// One lane's CDR on one side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CdrState {
    #[default]
    None,
    /// Turned off by the host: the signal goes around it.
    Bypassed,
    /// On, and in lock since the previous read.
    Locked,
    /// On, and lost lock since the previous read (the flag is latched).
    Unlocked,
    /// On; the module has no lock flags.
    On,
}

impl CdrState {
    /// From the module's capabilities, its enable bit for the lane and the
    /// lane's latched loss-of-lock flag.
    pub fn new(caps: CdrCaps, enabled: bool, lol: bool) -> CdrState {
        if caps.present && caps.bypassable && !enabled {
            CdrState::Bypassed
        } else if lol {
            // a module that flags a loss of lock has a CDR, whatever it says
            CdrState::Unlocked
        } else if !caps.present {
            CdrState::None
        } else if caps.lol_flag {
            CdrState::Locked
        } else {
            CdrState::On
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CdrState::None => "-",
            CdrState::Bypassed => "bypass",
            CdrState::Locked => "lock",
            CdrState::Unlocked => "LOL",
            CdrState::On => "on",
        }
    }
}

/// Decode the identity from the lower page and upper page 00h (CMIS: page
/// 01h too, when read). None if page 00h was not read.
pub fn decode_identity(image: &MemImage) -> Option<Identity> {
    let v = image.view(0)?;
    let identifier = v.b(0);
    let mem_map = MemMap::from_identifier(identifier);
    let mut id = Identity {
        identifier,
        kind: sff8024::identifier_name(identifier).to_owned(),
        mem_map,
        revision: v.b(1),
        tx_bias_scale: 1,
        ..Identity::default()
    };
    match mem_map {
        MemMap::Sff8636 | MemMap::Unknown => decode_sff8636_identity(&v, &mut id),
        MemMap::Cmis => decode_cmis_identity(&v, image.view(cmis::ADVERTISING_PAGE), &mut id),
    }
    Some(id)
}

fn date_code(v: &View<'_>, offset: usize) -> String {
    let raw = v.text(offset, 8);
    let digits = |s: &str| s.len() == 2 && s.bytes().all(|c| c.is_ascii_digit());
    match (raw.get(0..2), raw.get(2..4), raw.get(4..6)) {
        (Some(y), Some(m), Some(d)) if digits(y) && digits(m) && digits(d) => {
            let lot = raw.get(6..).unwrap_or("").trim();
            if lot.is_empty() {
                format!("20{y}-{m}-{d}")
            } else {
                format!("20{y}-{m}-{d} lot {lot}")
            }
        }
        _ => raw,
    }
}

fn oui(v: &View<'_>, offset: usize) -> String {
    format!("{:02X}:{:02X}:{:02X}", v.b(offset), v.b(offset + 1), v.b(offset + 2))
}

fn decode_sff8636_identity(v: &View<'_>, id: &mut Identity) {
    id.paged = v.b(sff8636::STATUS) & sff8636::STATUS_FLAT_MEM == 0;
    id.vendor = v.text(148, 16);
    id.vendor_oui = oui(v, 165);
    id.part_number = v.text(168, 16);
    id.vendor_rev = v.text(184, 2);
    id.serial = v.text(196, 16);
    id.date_code = date_code(v, 212);
    id.connector = sff8024::connector_name(v.b(130)).to_owned();

    let technology = v.b(147) >> 4;
    id.technology = sff8024::sff8636_technology_name(technology).to_owned();
    id.passive_copper = sff8024::is_passive_copper(technology);
    let copper = technology >= 0x0A;

    let ethernet = v.b(131);
    let mut media: Vec<String> =
        sff8024::ethernet_compliance_names(ethernet).into_iter().map(str::to_owned).collect();
    if ethernet & 0x80 != 0 {
        match sff8024::extended_compliance_name(v.b(192)) {
            Some(name) => media.insert(0, name.to_owned()),
            None => media.insert(0, format!("extended compliance 0x{:02X}", v.b(192))),
        }
    }
    id.media = media;

    // power class: byte 129 bits 7-6 (classes 1-4), bits 1-0 (5-7), bit 5 (8)
    let ext = v.b(129);
    let (class, max_w) = if ext & 0x20 != 0 {
        (8, f32::from(v.b(sff8636::MAX_POWER_CLASS8)) / 10.0)
    } else if ext & 0x03 != 0 {
        let c = ext & 0x03;
        (4 + c, [4.0, 4.5, 5.0][usize::from(c - 1)])
    } else {
        let c = ext >> 6;
        (1 + c, [1.5, 2.0, 2.5, 3.5][usize::from(c)])
    };
    id.power_class = class;
    id.max_power_w = max_w;

    // byte 129 bit 3 / 2: a Tx / Rx CDR; byte 194 bits 7 / 6: it can be
    // turned off, bits 5 / 4: it has loss-of-lock flags
    let options = v.b(194);
    id.tx_cdr = CdrCaps { present: ext & 0x08 != 0, bypassable: options & 0x80 != 0, lol_flag: options & 0x20 != 0 };
    id.rx_cdr = CdrCaps { present: ext & 0x04 != 0, bypassable: options & 0x40 != 0, lol_flag: options & 0x10 != 0 };

    id.length = if copper {
        (v.b(146) > 0).then(|| format!("{} m", v.b(146)))
    } else if v.b(142) > 0 {
        Some(format!("{} km (SMF)", v.b(142)))
    } else if v.b(146) > 0 {
        Some(format!("{} m (OM4)", u32::from(v.b(146)) * 2))
    } else if v.b(143) > 0 {
        Some(format!("{} m (OM3)", u32::from(v.b(143)) * 2))
    } else if v.b(144) > 0 {
        Some(format!("{} m (OM2)", v.b(144)))
    } else {
        None
    };
    if !copper {
        let wl = v.u16(186);
        id.wavelength_nm = (wl != 0).then(|| f32::from(wl) / 20.0);
    }
    id.nominal_rate_gbd = match v.b(140) {
        0 => None,
        0xFF => (v.b(222) != 0).then(|| f32::from(v.b(222)) * 0.25),
        r => Some(f32::from(r) / 10.0),
    };
    id.max_case_temp_c = (v.b(190) != 0).then(|| v.b(190));
    let diag = v.b(220);
    id.rx_power_average = diag & 0x08 != 0;
    id.has_tx_power = diag & 0x04 != 0;
    // byte 220 bit 5 "temperature monitoring implemented" exists from
    // revision 2.8 (byte 1 = 08h) on; older modules always had a thermometer
    id.has_temperature = !id.passive_copper && (id.revision < 0x08 || diag & 0x20 != 0);
}

fn cmis_module_state(code: u8) -> &'static str {
    match code {
        1 => "LowPwr",
        2 => "PwrUp",
        3 => "Ready",
        4 => "PwrDn",
        5 => "Fault",
        _ => "Reserved",
    }
}

fn decode_cmis_identity(v: &View<'_>, page01: Option<View<'_>>, id: &mut Identity) {
    id.paged = v.b(cmis::MEMORY_MODEL) & cmis::MEMORY_MODEL_FLAT == 0;
    id.vendor = v.text(129, 16);
    id.vendor_oui = oui(v, 145);
    id.part_number = v.text(148, 16);
    id.vendor_rev = v.text(164, 2);
    id.serial = v.text(166, 16);
    id.date_code = date_code(v, 182);
    id.connector = sff8024::connector_name(v.b(203)).to_owned();
    let technology = v.b(212);
    id.technology = sff8024::cmis_technology_name(technology).to_owned();
    let media_type = v.b(cmis::MEDIA_TYPE);
    id.passive_copper = media_type == 0x03 || sff8024::is_passive_copper(technology);
    id.media = vec![match media_type {
        0x01 => "Optical MMF",
        0x02 => "Optical SMF",
        0x03 => "Passive copper",
        0x04 => "Active cable",
        0x05 => "BASE-T",
        _ => "Undefined media",
    }
    .to_owned()];
    id.power_class = (v.b(200) >> 5) + 1;
    id.max_power_w = f32::from(v.b(201)) * 0.25;
    let len = v.b(202);
    if len & 0x3F != 0 {
        let meters = f32::from(len & 0x3F) * [0.1, 1.0, 10.0, 100.0][usize::from(len >> 6)];
        id.length = Some(format!("{meters} m"));
    }
    id.rx_power_average = true;
    id.has_temperature = !id.passive_copper;
    id.has_tx_power = !id.passive_copper;
    if let Some(p1) = page01 {
        let wl = p1.u16(138);
        id.wavelength_nm = (wl != 0 && !id.passive_copper).then(|| f32::from(wl) * 0.05);
        id.has_temperature = !id.passive_copper && p1.b(159) & 0x01 != 0;
        let adv = p1.b(160);
        id.has_tx_power = adv & 0x02 != 0;
        id.tx_bias_scale = match (adv >> 3) & 0x03 {
            1 => 2,
            2 => 4,
            _ => 1,
        };
        // bytes 161 / 162: bit 0 a Tx / Rx CDR, bit 1 it can be bypassed;
        // bytes 157 / 158 bit 2: Tx / Rx loss-of-lock flags
        let caps = |cdr: u8, flags: u8| CdrCaps {
            present: cdr & 0x01 != 0,
            bypassable: cdr & 0x02 != 0,
            lol_flag: flags & 0x04 != 0,
        };
        id.tx_cdr = caps(p1.b(161), p1.b(157));
        id.rx_cdr = caps(p1.b(162), p1.b(158));
    }
}

/// A monitored value against the module's own alarm and warning flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    #[default]
    Ok,
    LowWarn,
    HighWarn,
    LowAlarm,
    HighAlarm,
}

impl Level {
    /// From 4 flag bits: high alarm (bit 3), low alarm, high warning, low
    /// warning (bit 0).
    pub fn from_flags(nibble: u8) -> Level {
        if nibble & 0x08 != 0 {
            Level::HighAlarm
        } else if nibble & 0x04 != 0 {
            Level::LowAlarm
        } else if nibble & 0x02 != 0 {
            Level::HighWarn
        } else if nibble & 0x01 != 0 {
            Level::LowWarn
        } else {
            Level::Ok
        }
    }

    pub fn is_alarm(self) -> bool {
        matches!(self, Level::LowAlarm | Level::HighAlarm)
    }

    pub fn is_warning(self) -> bool {
        matches!(self, Level::LowWarn | Level::HighWarn)
    }

    pub fn is_high(self) -> bool {
        matches!(self, Level::HighWarn | Level::HighAlarm)
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::Ok => "",
            Level::LowWarn => "low warning",
            Level::HighWarn => "high warning",
            Level::LowAlarm => "LOW ALARM",
            Level::HighAlarm => "HIGH ALARM",
        }
    }
}

/// One lane's monitors and flags.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Lane {
    pub rx_power_mw: Option<f32>,
    pub rx_power_dbm: Option<f32>,
    pub rx_power_level: Level,
    pub tx_power_mw: Option<f32>,
    pub tx_power_dbm: Option<f32>,
    pub tx_power_level: Level,
    pub tx_bias_ma: Option<f32>,
    pub tx_bias_level: Level,
    pub rx_los: bool,
    pub tx_los: bool,
    pub tx_fault: bool,
    pub rx_lol: bool,
    pub tx_lol: bool,
    pub tx_disabled: bool,
    pub tx_cdr: CdrState,
    pub rx_cdr: CdrState,
}

/// The live state of a module, read every second. The flags are the
/// module's latched flags since the previous read.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Monitors {
    pub temperature_c: Option<f32>,
    pub temperature_level: Level,
    pub vcc_v: Option<f32>,
    pub vcc_level: Level,
    pub lanes: Vec<Lane>,
    /// CMIS module state ("Ready", "LowPwr", ...).
    pub module_state: Option<&'static str>,
    /// SFF-8636 Data_Not_Ready.
    pub data_not_ready: bool,
    /// SFF-8636 byte 93 (power control).
    pub power_control: Option<u8>,
}

impl Monitors {
    /// The worst flag of the module (alarms above warnings).
    pub fn worst_level(&self) -> Level {
        let lanes = self.lanes.iter().flat_map(|l| [l.rx_power_level, l.tx_power_level, l.tx_bias_level]);
        [self.temperature_level, self.vcc_level].into_iter().chain(lanes).max().unwrap_or_default()
    }

    /// Anything a module reports as wrong with itself (not with the light it
    /// receives): an alarm of temperature, supply, bias or Tx power, a Tx
    /// fault, or the CMIS Fault state.
    pub fn has_module_alarm(&self) -> bool {
        self.module_state == Some("Fault")
            || self.temperature_level.is_alarm()
            || self.vcc_level.is_alarm()
            || self.lanes.iter().any(|l| l.tx_fault || l.tx_bias_level.is_alarm() || l.tx_power_level.is_alarm())
    }

    /// Something to look at: a warning, Rx / Tx loss of signal or lock, or
    /// low received power.
    pub fn has_warning(&self) -> bool {
        self.data_not_ready
            || self.module_state.is_some_and(|s| s != "Ready")
            || self.worst_level() != Level::Ok
            || self.lanes.iter().any(|l| l.rx_los || l.tx_los || l.rx_lol || l.tx_lol)
    }
}

fn bit(byte: u8, n: usize) -> bool {
    byte >> n & 1 != 0
}

/// The SFF-8636 flag nibble of lane `lane` in a pair of flag bytes starting at
/// `offset` (lane 1 in the high nibble of the first byte).
fn sff8636_lane_flags(lower: &[u8; 128], offset: usize, lane: usize) -> Level {
    let byte = lower[offset + lane / 2];
    Level::from_flags(if lane % 2 == 0 { byte >> 4 } else { byte & 0x0F })
}

fn mw(raw: u16) -> f32 {
    f32::from(raw) / 10000.0
}

/// Decode the monitors of an SFF-8636 module from its lower page.
pub fn decode_sff8636_monitors(lower: &[u8; 128], id: &Identity) -> Monitors {
    let mut m = Monitors {
        data_not_ready: lower[sff8636::STATUS] & sff8636::STATUS_DATA_NOT_READY != 0,
        power_control: Some(lower[sff8636::POWER_CONTROL]),
        ..Monitors::default()
    };
    if id.passive_copper {
        return m;
    }
    // a module that is not ready has no valid monitors yet
    if id.has_temperature && !m.data_not_ready {
        m.temperature_c = Some(f32::from(u16_at(lower, sff8636::TEMPERATURE) as i16) / 256.0);
    }
    m.temperature_level = Level::from_flags(lower[sff8636::TEMP_FLAGS] >> 4);
    m.vcc_v = Some(f32::from(u16_at(lower, sff8636::VCC)) / 10000.0);
    m.vcc_level = Level::from_flags(lower[sff8636::VCC_FLAGS] >> 4);
    let (los, fault, lol, txdis, cdr) = (
        lower[sff8636::LOS],
        lower[sff8636::FAULT],
        lower[sff8636::LOL],
        lower[sff8636::TX_DISABLE],
        lower[sff8636::CDR_CONTROL],
    );
    m.lanes = (0..LANES)
        .map(|i| {
            let rx = mw(u16_at(lower, sff8636::RX_POWER + 2 * i));
            let tx = mw(u16_at(lower, sff8636::TX_POWER + 2 * i));
            Lane {
                rx_power_mw: Some(rx),
                rx_power_dbm: mw_to_dbm(rx),
                rx_power_level: sff8636_lane_flags(lower, sff8636::RX_POWER_FLAGS, i),
                tx_power_mw: id.has_tx_power.then_some(tx),
                tx_power_dbm: if id.has_tx_power { mw_to_dbm(tx) } else { None },
                tx_power_level: sff8636_lane_flags(lower, sff8636::TX_POWER_FLAGS, i),
                tx_bias_ma: Some(f32::from(u16_at(lower, sff8636::TX_BIAS + 2 * i)) * 0.002),
                tx_bias_level: sff8636_lane_flags(lower, sff8636::TX_BIAS_FLAGS, i),
                rx_los: bit(los, i),
                tx_los: bit(los, 4 + i),
                tx_fault: bit(fault, i),
                rx_lol: bit(lol, i),
                tx_lol: bit(lol, 4 + i),
                tx_disabled: bit(txdis, i),
                tx_cdr: CdrState::new(id.tx_cdr, bit(cdr, 4 + i), bit(lol, 4 + i)),
                rx_cdr: CdrState::new(id.rx_cdr, bit(cdr, i), bit(lol, i)),
            }
        })
        .collect();
    m
}

/// Decode the monitors of a CMIS module from its lower page and page 11h
/// (bank 0), when read.
pub fn decode_cmis_monitors(lower: &[u8; 128], page11: Option<&[u8; 128]>, id: &Identity) -> Monitors {
    let mut m = Monitors {
        module_state: Some(cmis_module_state(lower[cmis::MODULE_STATE] >> 1 & 0x07)),
        ..Monitors::default()
    };
    if id.passive_copper {
        return m;
    }
    if id.has_temperature {
        m.temperature_c = Some(f32::from(u16_at(lower, cmis::TEMPERATURE) as i16) / 256.0);
    }
    m.vcc_v = Some(f32::from(u16_at(lower, cmis::VCC)) / 10000.0);
    // byte 9: temperature high alarm (bit 0), low alarm, high warning, low
    // warning; the same for Vcc in bits 4-7
    let flags = lower[cmis::MODULE_FLAGS];
    let reorder = |n: u8| (n & 1) << 3 | (n >> 1 & 1) << 2 | (n >> 2 & 1) << 1 | (n >> 3 & 1);
    m.temperature_level = Level::from_flags(reorder(flags & 0x0F));
    m.vcc_level = Level::from_flags(reorder(flags >> 4));
    let Some(p) = page11 else { return m };
    let at = |offset: usize| p[offset - 128];
    let u16_p = |offset: usize| u16::from(at(offset)) << 8 | u16::from(at(offset + 1));
    // four flag bytes (high alarm, low alarm, high warning, low warning), one
    // bit per lane
    let level = |offset: usize, lane: usize| {
        Level::from_flags(
            u8::from(bit(at(offset), lane)) << 3
                | u8::from(bit(at(offset + 1), lane)) << 2
                | u8::from(bit(at(offset + 2), lane)) << 1
                | u8::from(bit(at(offset + 3), lane)),
        )
    };
    m.lanes = (0..LANES)
        .map(|i| {
            let rx = mw(u16_p(186 + 2 * i));
            let tx = mw(u16_p(154 + 2 * i));
            Lane {
                rx_power_mw: Some(rx),
                rx_power_dbm: mw_to_dbm(rx),
                rx_power_level: level(149, i),
                tx_power_mw: id.has_tx_power.then_some(tx),
                tx_power_dbm: if id.has_tx_power { mw_to_dbm(tx) } else { None },
                tx_power_level: level(139, i),
                tx_bias_ma: Some(f32::from(u16_p(170 + 2 * i)) * 0.002 * f32::from(id.tx_bias_scale)),
                tx_bias_level: level(143, i),
                tx_fault: bit(at(135), i),
                tx_los: bit(at(136), i),
                tx_lol: bit(at(137), i),
                rx_los: bit(at(147), i),
                rx_lol: bit(at(148), i),
                tx_disabled: false,
                tx_cdr: CdrState::new(id.tx_cdr, bit(at(cmis::CDR_ENABLE_TX), i), bit(at(137), i)),
                rx_cdr: CdrState::new(id.rx_cdr, bit(at(cmis::CDR_ENABLE_RX), i), bit(at(148), i)),
            }
        })
        .collect();
    m
}

/// Alarm and warning thresholds of one quantity.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Limits {
    pub high_alarm: f32,
    pub low_alarm: f32,
    pub high_warn: f32,
    pub low_warn: f32,
}

/// The module's thresholds (SFF-8636 page 03h, CMIS page 02h).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Thresholds {
    pub temperature_c: Option<Limits>,
    pub vcc_v: Option<Limits>,
    pub rx_power_mw: Option<Limits>,
    pub tx_bias_ma: Option<Limits>,
    pub tx_power_mw: Option<Limits>,
}

/// Decode the thresholds from the threshold page of the module's memory map
/// (offsets 128-255 of that page).
pub fn decode_thresholds(page: &[u8; 128], mem_map: MemMap, tx_bias_scale: u8) -> Thresholds {
    let raw = |offset: usize| u16_at(page, offset - 128);
    let limits = |offset: usize, scale: &dyn Fn(u16) -> f32| {
        let values = [raw(offset), raw(offset + 2), raw(offset + 4), raw(offset + 6)];
        (values != [0; 4]).then(|| Limits {
            high_alarm: scale(values[0]),
            low_alarm: scale(values[1]),
            high_warn: scale(values[2]),
            low_warn: scale(values[3]),
        })
    };
    let temp = |r: u16| f32::from(r as i16) / 256.0;
    let volt = |r: u16| f32::from(r) / 10000.0;
    let bias_scale = f32::from(tx_bias_scale.max(1));
    let bias = move |r: u16| f32::from(r) * 0.002 * bias_scale;
    let (rx, tx) = match mem_map {
        MemMap::Cmis => (192, 176),
        _ => (176, 192),
    };
    Thresholds {
        temperature_c: limits(128, &temp),
        vcc_v: limits(if mem_map == MemMap::Cmis { 136 } else { 144 }, &volt),
        rx_power_mw: limits(rx, &mw),
        tx_bias_ma: limits(184, &bias),
        tx_power_mw: limits(tx, &mw),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A 100GBASE-LR4 QSFP28 (class 4, paged), as a test module.
    pub(crate) fn lr4_image() -> MemImage {
        let mut lower = [0u8; 128];
        lower[0] = 0x11;
        lower[1] = 0x07;
        lower[2] = 0x00; // paged, data ready
        lower[22] = 41; // 41.5 C
        lower[23] = 0x80;
        lower[26..28].copy_from_slice(&33000u16.to_be_bytes()); // 3.3 V
        for lane in 0..4 {
            let o = 34 + 2 * lane;
            lower[o..o + 2].copy_from_slice(&5000u16.to_be_bytes()); // 0.5 mW
            let o = 42 + 2 * lane;
            lower[o..o + 2].copy_from_slice(&20000u16.to_be_bytes()); // 40 mA
            let o = 50 + 2 * lane;
            lower[o..o + 2].copy_from_slice(&10000u16.to_be_bytes()); // 1 mW
        }
        let mut upper = [0u8; 128];
        let set = |u: &mut [u8; 128], offset: usize, data: &[u8]| {
            u[offset - 128..offset - 128 + data.len()].copy_from_slice(data)
        };
        set(&mut upper, 128, &[0x11, 0xC0, 0x07, 0x80]); // class 4, LC, extended compliance
        set(&mut upper, 140, &[0xFF]);
        set(&mut upper, 142, &[10]);
        set(&mut upper, 147, &[0x40]); // 1310 nm DFB
        set(&mut upper, 148, b"ACME OPTICS     ");
        set(&mut upper, 165, &[0x00, 0x02, 0xC9]);
        set(&mut upper, 168, b"QSFP-100G-LR4   ");
        set(&mut upper, 184, b"A1");
        set(&mut upper, 186, &(1310u16 * 20).to_be_bytes());
        set(&mut upper, 190, &[70]);
        set(&mut upper, 192, &[0x03]);
        set(&mut upper, 196, b"SN12345678      ");
        set(&mut upper, 212, b"23051401");
        set(&mut upper, 220, &[0x0C]);
        set(&mut upper, 222, &[103]);
        let mut image = MemImage::new(lower);
        image.set_page(0, upper);
        let mut p3 = [0u8; 128];
        set(&mut p3, 128, &[75, 0, 0xFB, 0, 70, 0, 0, 0]); // temperature 75 / -5 / 70 / 0
        image.set_page(3, p3);
        image
    }

    #[test]
    fn sff8636_identity() {
        let id = decode_identity(&lr4_image()).unwrap();
        assert_eq!(id.kind, "QSFP28");
        assert_eq!(id.mem_map, MemMap::Sff8636);
        assert!(id.paged);
        assert_eq!(id.vendor, "ACME OPTICS");
        assert_eq!(id.vendor_oui, "00:02:C9");
        assert_eq!(id.part_number, "QSFP-100G-LR4");
        assert_eq!(id.serial, "SN12345678");
        assert_eq!(id.date_code, "2023-05-14 lot 01");
        assert_eq!(id.connector, "LC");
        assert_eq!(id.media, vec!["100GBASE-LR4"]);
        assert_eq!(id.technology, "1310 nm DFB");
        assert_eq!(id.wavelength_nm, Some(1310.0));
        assert_eq!(id.length.as_deref(), Some("10 km (SMF)"));
        assert_eq!((id.power_class, id.max_power_w), (4, 3.5));
        assert_eq!(id.nominal_rate_gbd, Some(25.75));
        assert!(id.has_temperature && id.has_tx_power && id.rx_power_average);
        assert!(!id.passive_copper);
    }

    #[test]
    fn power_classes() {
        let mut image = lr4_image();
        let mut upper = *image.page(0).unwrap();
        upper[1] = 0xC3; // class 7
        image.set_page(0, upper);
        let id = decode_identity(&image).unwrap();
        assert_eq!((id.power_class, id.max_power_w), (7, 5.0));
        upper[1] = 0xE0; // class 8, max power in byte 107
        image.set_page(0, upper);
        image.lower[107] = 62;
        let id = decode_identity(&image).unwrap();
        assert_eq!(id.power_class, 8);
        assert!((id.max_power_w - 6.2).abs() < 1e-6);
    }

    #[test]
    fn sff8636_monitors_and_flags() {
        let mut image = lr4_image();
        image.lower[3] = 0x02; // Rx2 LOS
        image.lower[6] = 0x20; // temperature high warning
        image.lower[9] = 0x04; // lane 2 Rx power low alarm (low nibble: bit 2)
        let id = decode_identity(&image).unwrap();
        let m = decode_sff8636_monitors(&image.lower, &id);
        assert_eq!(m.temperature_c, Some(41.5));
        assert_eq!(m.temperature_level, Level::HighWarn);
        assert!((m.vcc_v.unwrap() - 3.3).abs() < 1e-6);
        assert_eq!(m.lanes.len(), 4);
        let l = &m.lanes[0];
        assert!((l.rx_power_mw.unwrap() - 0.5).abs() < 1e-6);
        assert!((l.rx_power_dbm.unwrap() + 3.0103).abs() < 1e-3);
        assert!((l.tx_bias_ma.unwrap() - 40.0).abs() < 1e-4);
        assert_eq!(l.tx_power_dbm, Some(0.0));
        assert!(!l.rx_los);
        assert!(m.lanes[1].rx_los);
        assert_eq!(m.lanes[1].rx_power_level, Level::LowAlarm);
        assert_eq!(m.worst_level(), Level::LowAlarm);
        assert!(!m.has_module_alarm());
        assert!(m.has_warning());
    }

    #[test]
    fn sff8636_thresholds() {
        let image = lr4_image();
        let t = decode_thresholds(image.page(3).unwrap(), MemMap::Sff8636, 1);
        let temp = t.temperature_c.unwrap();
        assert_eq!((temp.high_alarm, temp.low_alarm, temp.high_warn, temp.low_warn), (75.0, -5.0, 70.0, 0.0));
        assert!(t.vcc_v.is_none());
    }

    #[test]
    fn passive_copper_has_no_monitors() {
        let mut image = lr4_image();
        let mut upper = *image.page(0).unwrap();
        upper[147 - 128] = 0xA0;
        upper[146 - 128] = 3;
        upper[130 - 128] = 0x23;
        image.set_page(0, upper);
        let id = decode_identity(&image).unwrap();
        assert!(id.passive_copper && !id.has_temperature);
        assert_eq!(id.length.as_deref(), Some("3 m"));
        assert_eq!(id.wavelength_nm, None);
        let m = decode_sff8636_monitors(&image.lower, &id);
        assert_eq!(m.temperature_c, None);
        assert!(m.lanes.is_empty());
    }

    #[test]
    fn sff8636_cdr() {
        let mut image = lr4_image();
        let mut upper = *image.page(0).unwrap();
        upper[129 - 128] |= 0x0C; // Tx and Rx CDR
        upper[194 - 128] = 0xF0; // both bypassable, both with lock flags
        image.set_page(0, upper);
        image.lower[98] = 0xFE; // Rx1 CDR off
        image.lower[5] = 0x10; // Tx1 loss of lock
        let id = decode_identity(&image).unwrap();
        let caps = CdrCaps { present: true, bypassable: true, lol_flag: true };
        assert_eq!((id.tx_cdr, id.rx_cdr), (caps, caps));
        assert_eq!(caps.describe(), "bypassable, lock flags");
        let m = decode_sff8636_monitors(&image.lower, &id);
        assert_eq!((m.lanes[0].tx_cdr, m.lanes[0].rx_cdr), (CdrState::Unlocked, CdrState::Bypassed));
        assert_eq!((m.lanes[1].tx_cdr, m.lanes[1].rx_cdr), (CdrState::Locked, CdrState::Locked));

        // no on/off control: the enable bits mean nothing, the CDR is on
        upper[194 - 128] = 0x00;
        image.set_page(0, upper);
        image.lower[98] = 0x00;
        image.lower[5] = 0x00;
        let id = decode_identity(&image).unwrap();
        assert_eq!(id.tx_cdr.describe(), "always on, no lock flags");
        let m = decode_sff8636_monitors(&image.lower, &id);
        assert_eq!((m.lanes[0].tx_cdr, m.lanes[0].rx_cdr), (CdrState::On, CdrState::On));

        // no CDR at all
        let id = decode_identity(&lr4_image()).unwrap();
        assert_eq!(id.rx_cdr.describe(), "none");
        let m = decode_sff8636_monitors(&lr4_image().lower, &id);
        assert_eq!(m.lanes[3].rx_cdr, CdrState::None);
    }

    #[test]
    fn cmis_cdr() {
        let mut lower = [0u8; 128];
        lower[0] = 0x18;
        lower[3] = 3 << 1;
        lower[85] = 0x02;
        let mut p1 = [0u8; 128];
        p1[157 - 128] = 0x04; // Tx lock flags
        p1[161 - 128] = 0x03; // Tx CDR, bypassable
        p1[162 - 128] = 0x01; // Rx CDR, always on
        let mut p11 = [0u8; 128];
        p11[137 - 128] = 0x02; // lane 2 Tx loss of lock
        p11[221 - 128] = 0x0E; // lane 1 Tx CDR bypassed
        let mut image = MemImage::new(lower);
        image.set_page(0, [0u8; 128]);
        image.set_page(cmis::ADVERTISING_PAGE, p1);
        let id = decode_identity(&image).unwrap();
        assert_eq!(id.tx_cdr, CdrCaps { present: true, bypassable: true, lol_flag: true });
        assert_eq!(id.rx_cdr, CdrCaps { present: true, bypassable: false, lol_flag: false });
        let m = decode_cmis_monitors(&image.lower, Some(&p11), &id);
        let states: Vec<_> = m.lanes.iter().map(|l| (l.tx_cdr, l.rx_cdr)).collect();
        assert_eq!(
            states,
            [
                (CdrState::Bypassed, CdrState::On),
                (CdrState::Unlocked, CdrState::On),
                (CdrState::Locked, CdrState::On),
                (CdrState::Locked, CdrState::On),
            ]
        );
    }

    #[test]
    fn cmis_basics() {
        let mut lower = [0u8; 128];
        lower[0] = 0x18;
        lower[1] = 0x50;
        lower[3] = 3 << 1; // Ready
        lower[9] = 0x04; // temperature high warning
        lower[14] = 50;
        lower[16..18].copy_from_slice(&32500u16.to_be_bytes());
        lower[85] = 0x02;
        let mut upper = [0u8; 128];
        upper[129 - 128..145 - 128].copy_from_slice(b"VENDOR CMIS     ");
        upper[200 - 128] = 4 << 5; // class 5
        upper[201 - 128] = 20; // 5 W
        upper[212 - 128] = 0x06;
        let mut p11 = [0u8; 128];
        p11[147 - 128] = 0x01; // lane 1 Rx LOS
        p11[151 - 128] = 0x02; // lane 2 Rx power high warning
        p11[186 - 128..188 - 128].copy_from_slice(&1000u16.to_be_bytes());
        let mut image = MemImage::new(lower);
        image.set_page(0, upper);
        let id = decode_identity(&image).unwrap();
        assert_eq!(id.mem_map, MemMap::Cmis);
        assert_eq!(id.vendor, "VENDOR CMIS");
        assert_eq!((id.power_class, id.max_power_w), (5, 5.0));
        let m = decode_cmis_monitors(&image.lower, Some(&p11), &id);
        assert_eq!(m.module_state, Some("Ready"));
        assert_eq!(m.temperature_c, Some(50.0));
        assert_eq!(m.temperature_level, Level::HighWarn);
        assert!(m.lanes[0].rx_los);
        assert_eq!(m.lanes[0].rx_power_dbm, Some(-10.0));
        assert_eq!(m.lanes[1].rx_power_level, Level::HighWarn);
    }
}
