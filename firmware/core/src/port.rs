//! One QSFP port: presence, the module's start-up (identity, thresholds,
//! high power class), the monitors read every second, error recovery, and
//! what the port's LED shows.
//!
//! The port talks to its module through [`ModuleBus`], so the whole state
//! machine runs on the host against a simulated module in the tests.

use std::fmt;

use serde::Serialize;

use crate::module::{
    cmis, decode_cmis_monitors, decode_identity, decode_sff8636_monitors, decode_thresholds, sff8636,
    Identity, MemImage, MemMap, Monitors, Thresholds,
};

/// Why a transfer with a module failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusError {
    /// The module did not acknowledge (busy, absent, not ready).
    Nack,
    /// The bus hung or was held low.
    Timeout,
    /// Any other driver error (its code).
    Other(i32),
}

impl fmt::Display for BusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BusError::Nack => f.write_str("no acknowledge"),
            BusError::Timeout => f.write_str("bus timeout"),
            BusError::Other(code) => write!(f, "I2C error {code}"),
        }
    }
}

/// The 2-wire interface of one module (address 0x50).
pub trait ModuleBus {
    /// Read `buf.len()` bytes from `offset` (offset + length at most 256).
    fn read(&mut self, offset: u8, buf: &mut [u8]) -> Result<(), BusError>;
    /// Write `data` at `offset`.
    fn write(&mut self, offset: u8, data: &[u8]) -> Result<(), BusError>;
    fn delay_ms(&mut self, ms: u32);
}

/// The first access after insertion or reset (SFF-8679: the module's 2-wire
/// interface may not answer during its first few hundred ms).
pub const INIT_DELAY_MS: u64 = 500;
/// A module that has not answered, or not become ready, by then is an error
/// (SFF-8636 t_init is 2 s).
pub const INIT_TIMEOUT_MS: u64 = 10_000;
/// Failed polls in a row that make a working module an error.
pub const MAX_POLL_FAILURES: u32 = 3;
/// How often a port in error tries again.
pub const ERROR_RETRY_MS: u64 = 5_000;
/// Settling time after a write to a control byte.
const WRITE_SETTLE_MS: u32 = 20;
/// A page select is read back every `PAGE_POLL_MS` for up to
/// `PAGE_CHANGE_MS` (CMIS 5.2 allows a 10 ms page change holdoff).
const PAGE_POLL_MS: u32 = 2;
const PAGE_CHANGE_MS: u32 = 12;
/// A module's temperature counts for the fan this long after it was read.
pub const TEMP_MAX_AGE_MS: u64 = 3_000;
/// A module still starting up after this long counts as an unknown heat
/// source for the fan.
pub const INIT_THERMAL_GRACE_MS: u64 = 3_000;
/// Modules up to this power without a thermometer are no concern for the fan.
const UNMONITORED_OK_W: f32 = 1.5;

/// A bus that could not be opened: every transfer fails with `code`, so the
/// port treats it like a module that does not answer.
pub struct UnavailableBus(pub i32);

impl ModuleBus for UnavailableBus {
    fn read(&mut self, _offset: u8, _buf: &mut [u8]) -> Result<(), BusError> {
        Err(BusError::Other(self.0))
    }

    fn write(&mut self, _offset: u8, _data: &[u8]) -> Result<(), BusError> {
        Err(BusError::Other(self.0))
    }

    fn delay_ms(&mut self, _ms: u32) {}
}

/// Select upper page `page` (CMIS: in bank 0) and read it. The select is read
/// back until it shows the page; None if the module refuses the page.
pub fn read_upper_page(bus: &mut dyn ModuleBus, mem_map: MemMap, page: u8) -> Result<Option<[u8; 128]>, BusError> {
    let select = sff8636::PAGE_SELECT as u8;
    if mem_map == MemMap::Cmis && page >= 0x10 {
        // banked pages: bank and page in one write (CMIS 8.2.13)
        bus.write(select - 1, &[0, page])?;
    } else {
        bus.write(select, &[page])?;
    }
    let mut waited = 0;
    let mut check = [0u8; 1];
    loop {
        bus.delay_ms(PAGE_POLL_MS);
        waited += PAGE_POLL_MS;
        match bus.read(select, &mut check) {
            Ok(()) if check[0] == page => break,
            Ok(()) if waited >= PAGE_CHANGE_MS => return Ok(None),
            Err(e) if waited >= PAGE_CHANGE_MS => return Err(e),
            _ => {}
        }
    }
    let mut upper = [0u8; 128];
    bus.read(128, &mut upper)?;
    Ok(Some(upper))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PortKind {
    Dac,
    Optical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PortState {
    /// The module 3.3 V rail is off (no 12 V): nothing can be read.
    NoPower,
    Empty,
    Initializing,
    Ready,
    Error,
}

impl PortState {
    pub fn label(self) -> &'static str {
        match self {
            PortState::NoPower => "no power",
            PortState::Empty => "empty",
            PortState::Initializing => "initializing",
            PortState::Ready => "ready",
            PortState::Error => "error",
        }
    }
}

/// What a port LED shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Led {
    Off,
    On,
    /// Initializing, or a warning (no light, low Rx power, a warning flag).
    SlowBlink,
    /// An error or an alarm.
    FastBlink,
}

/// The board's power policy for modules.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PowerPolicy {
    /// The most a module may be allowed to draw (the board is built for 5 W
    /// optics, SFF-8679 power class 7).
    pub max_power_w: f32,
}

impl Default for PowerPolicy {
    fn default() -> Self {
        PowerPolicy { max_power_w: 5.0 }
    }
}

/// The module's power class and what the port made of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PowerStatus {
    pub class: u8,
    pub max_power_w: f32,
    /// Classes 5-8 must be enabled by the host (SFF-8636 byte 93).
    pub high_power_needed: bool,
    pub high_power_enabled: bool,
    /// The module needs more than the policy allows: asked to stay in low
    /// power (SFF-8636 Power_override + Power_set, CMIS LowPwrRequestSW).
    pub limited: bool,
    /// The module's control byte (SFF-8636) or state (CMIS) shows what the
    /// port asked for.
    pub confirmed: bool,
}

/// What the fan controller needs from a port.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThermalInput {
    pub port: usize,
    pub temperature_c: Option<f32>,
    /// The module's own high temperature warning threshold.
    pub high_warn_c: Option<f32>,
    /// The module flags a high temperature warning or alarm.
    pub over_temperature: bool,
    /// A module that should report a temperature but cannot be read.
    pub unknown: bool,
}

/// A snapshot of a port for the console and the web interface.
#[derive(Clone, Debug, Serialize)]
pub struct PortStatus {
    pub index: usize,
    pub name: &'static str,
    pub kind: PortKind,
    pub present: bool,
    pub state: PortState,
    pub error: Option<String>,
    pub identity: Option<Identity>,
    pub monitors: Option<Monitors>,
    pub thresholds: Option<Thresholds>,
    pub power: Option<PowerStatus>,
    /// The monitors are from before the last failed read.
    pub stale: bool,
    /// Seconds since the module was inserted.
    pub inserted_s: Option<u64>,
    pub i2c_errors: u32,
    pub led: Led,
    /// IntL is asserted (set by the board code).
    pub interrupt: bool,
}

/// Something that happened to a port, for the log.
#[derive(Clone, Debug, PartialEq)]
pub enum PortEvent {
    Inserted,
    Removed,
    Ready(String),
    HighPowerEnabled(u8),
    PowerLimited(String),
    Failed(String),
    Recovered,
}

pub struct Port {
    pub index: usize,
    pub name: &'static str,
    pub kind: PortKind,
    state: PortState,
    rail_on: bool,
    present: bool,
    raw_present: bool,
    /// Equal presence samples in a row.
    stable: u8,
    inserted_ms: u64,
    /// The next access is due then (init delay, error retry).
    next_ms: u64,
    identity: Option<Identity>,
    image: Option<MemImage>,
    thresholds: Option<Thresholds>,
    monitors: Option<Monitors>,
    power: Option<PowerStatus>,
    failures: u32,
    i2c_errors: u32,
    error: Option<String>,
    stale: bool,
    interrupt: bool,
    /// When the module's temperature was last read.
    last_temp_ms: Option<u64>,
    /// The lower page of the last successful read (its latched flags are
    /// consumed by that read).
    last_lower: Option<[u8; 128]>,
    events: Vec<PortEvent>,
}

impl Port {
    pub fn new(index: usize, name: &'static str, kind: PortKind) -> Port {
        Port {
            index,
            name,
            kind,
            state: PortState::Empty,
            rail_on: true,
            present: false,
            raw_present: false,
            stable: 0,
            inserted_ms: 0,
            next_ms: 0,
            identity: None,
            image: None,
            thresholds: None,
            monitors: None,
            power: None,
            failures: 0,
            i2c_errors: 0,
            error: None,
            stale: false,
            interrupt: false,
            last_temp_ms: None,
            last_lower: None,
            events: Vec::new(),
        }
    }

    pub fn state(&self) -> PortState {
        self.state
    }

    pub fn present(&self) -> bool {
        self.present
    }

    pub fn identity(&self) -> Option<&Identity> {
        self.identity.as_ref()
    }

    pub fn monitors(&self) -> Option<&Monitors> {
        self.monitors.as_ref()
    }

    /// The lower page of the last successful read.
    pub fn last_lower(&self) -> Option<&[u8; 128]> {
        self.last_lower.as_ref()
    }

    /// The events since the last call.
    pub fn take_events(&mut self) -> Vec<PortEvent> {
        std::mem::take(&mut self.events)
    }

    fn clear_module(&mut self) {
        self.identity = None;
        self.image = None;
        self.thresholds = None;
        self.monitors = None;
        self.power = None;
        self.failures = 0;
        self.error = None;
        self.stale = false;
        self.last_temp_ms = None;
        self.last_lower = None;
    }

    fn start_init(&mut self, now: u64) {
        self.clear_module();
        self.state = PortState::Initializing;
        self.inserted_ms = now;
        self.next_ms = now + INIT_DELAY_MS;
    }

    /// The module 3.3 V rail is on or off (off: every line reads low).
    pub fn set_rail(&mut self, on: bool, now: u64) {
        if on == self.rail_on {
            return;
        }
        self.rail_on = on;
        if on {
            self.state = PortState::Empty;
            self.present = false;
            self.stable = 0;
        } else {
            self.clear_module();
            self.state = PortState::NoPower;
            self.present = false;
        }
        let _ = now;
    }

    /// A presence sample (ModPrsL low), taken every ~100 ms: a change counts
    /// once two samples in a row agree.
    pub fn sample_presence(&mut self, raw_present: bool, now: u64) {
        if !self.rail_on {
            return;
        }
        if raw_present == self.raw_present {
            self.stable = self.stable.saturating_add(1);
        } else {
            self.raw_present = raw_present;
            self.stable = 0;
        }
        if self.stable < 1 || raw_present == self.present {
            return;
        }
        self.present = raw_present;
        if raw_present {
            self.events.push(PortEvent::Inserted);
            self.start_init(now);
        } else {
            self.events.push(PortEvent::Removed);
            self.clear_module();
            self.state = PortState::Empty;
        }
    }

    /// IntL level (asserted = low on the wire), for the status.
    pub fn set_interrupt(&mut self, asserted: bool) {
        self.interrupt = asserted;
    }

    /// The module was reset (ResetL pulsed): start it up again.
    pub fn reinit(&mut self, now: u64) {
        if self.present && self.rail_on {
            self.start_init(now);
        }
    }

    /// The module needs the bus now (else [`poll`](Self::poll) does nothing).
    pub fn wants_bus(&self, now: u64) -> bool {
        match self.state {
            PortState::Initializing | PortState::Error => now >= self.next_ms,
            PortState::Ready => true,
            PortState::NoPower | PortState::Empty => false,
        }
    }

    /// Talk to the module: start it up, or read its monitors. Called about
    /// once a second while [`wants_bus`](Self::wants_bus).
    pub fn poll(&mut self, bus: &mut dyn ModuleBus, now: u64, policy: &PowerPolicy) {
        if !self.wants_bus(now) {
            return;
        }
        match self.state {
            PortState::Initializing => {
                let timed_out = now.saturating_sub(self.inserted_ms) >= INIT_TIMEOUT_MS;
                self.try_init(bus, now, policy, timed_out)
            }
            PortState::Ready => self.poll_monitors(bus, now, policy),
            PortState::Error => {
                // start over: the module may have been reset or swapped
                // meanwhile, so nothing read before is trusted
                self.next_ms = now + ERROR_RETRY_MS;
                self.try_init(bus, now, policy, true)
            }
            PortState::NoPower | PortState::Empty => {}
        }
    }

    fn fail(&mut self, now: u64, message: String) {
        if self.state != PortState::Error || self.error.as_deref() != Some(&message) {
            self.events.push(PortEvent::Failed(message.clone()));
        }
        self.state = PortState::Error;
        self.error = Some(message);
        self.stale = self.monitors.is_some();
        self.next_ms = now + ERROR_RETRY_MS;
    }

    fn read_lower(&mut self, bus: &mut dyn ModuleBus) -> Result<[u8; 128], BusError> {
        let mut lower = [0u8; 128];
        bus.read(0, &mut lower).inspect_err(|_| self.i2c_errors += 1)?;
        Ok(lower)
    }

    fn read_page(&mut self, bus: &mut dyn ModuleBus, mem_map: MemMap, page: u8) -> Result<Option<[u8; 128]>, BusError> {
        read_upper_page(bus, mem_map, page).inspect_err(|_| self.i2c_errors += 1)
    }

    /// Start the module up. `timed_out`: this is the last attempt, a failure
    /// is an error (else the next poll tries again).
    fn try_init(&mut self, bus: &mut dyn ModuleBus, now: u64, policy: &PowerPolicy, timed_out: bool) {
        let lower = match self.read_lower(bus) {
            Ok(lower) => lower,
            Err(e) if timed_out => {
            return self.fail(now, format!("module does not answer on I2C ({e}): a module fault or a tripped port fuse?"))
        }
            Err(_) => return,
        };
        let mem_map = MemMap::from_identifier(lower[0]);
        let not_ready = match mem_map {
            MemMap::Sff8636 => lower[sff8636::STATUS] & sff8636::STATUS_DATA_NOT_READY != 0,
            // CMIS: the identity can be read in any state
            MemMap::Cmis => false,
            // some modules read 0 until they are ready
            MemMap::Unknown => lower[0] == 0,
        };
        if not_ready && !timed_out {
            return;
        }
        if mem_map == MemMap::Unknown {
            return self.fail(now, format!("unsupported module (identifier 0x{:02X})", lower[0]));
        }
        let paged = match mem_map {
            MemMap::Cmis => lower[cmis::MEMORY_MODEL] & cmis::MEMORY_MODEL_FLAT == 0,
            _ => lower[sff8636::STATUS] & sff8636::STATUS_FLAT_MEM == 0,
        };
        let mut image = MemImage::new(lower);
        let page0 = if paged {
            self.read_page(bus, mem_map, 0)
        } else {
            let mut upper = [0u8; 128];
            bus.read(128, &mut upper).map(|()| Some(upper)).inspect_err(|_| self.i2c_errors += 1)
        };
        match page0 {
            Ok(Some(upper)) => image.set_page(0, upper),
            Ok(None) => return self.fail(now, "module refuses page 00h".to_owned()),
            Err(e) if timed_out => return self.fail(now, format!("cannot read page 00h ({e})")),
            Err(_) => return,
        }
        if paged {
            // optional pages: missing ones only lose thresholds / advertising
            let extra: &[u8] = match mem_map {
                MemMap::Cmis => &[cmis::ADVERTISING_PAGE, cmis::THRESHOLD_PAGE],
                _ => &[sff8636::THRESHOLD_PAGE],
            };
            for &page in extra {
                if let Ok(Some(data)) = self.read_page(bus, mem_map, page) {
                    image.set_page(page, data);
                }
            }
            let _ = self.read_page(bus, mem_map, 0);
        }
        let Some(identity) = decode_identity(&image) else {
            return self.fail(now, "cannot decode the module identity".to_owned());
        };
        let threshold_page = if mem_map == MemMap::Cmis { cmis::THRESHOLD_PAGE } else { sff8636::THRESHOLD_PAGE };
        self.thresholds = image
            .page(threshold_page)
            .filter(|_| !identity.passive_copper)
            .map(|p| decode_thresholds(p, mem_map, identity.tx_bias_scale));
        let recovered = self.state == PortState::Error;
        let summary = format!(
            "{} {} {} (SN {}){}",
            identity.kind,
            identity.vendor,
            identity.part_number,
            identity.serial,
            identity.media.first().map(|m| format!(", {m}")).unwrap_or_default()
        );
        self.identity = Some(identity);
        self.image = Some(image);
        self.power = None;
        if recovered {
            self.events.push(PortEvent::Recovered);
        }
        self.events.push(PortEvent::Ready(summary));
        // the monitors come from the lower page just read: a second read
        // would lose the latched flags of this one
        self.process_lower(bus, now, policy, lower);
    }

    /// Bring the module's power mode to what the policy asks for, every
    /// poll (a module that resets itself forgets it):
    /// * SFF-8636: LPMode is tied low on the board, so with Power_override
    ///   clear a module runs at its class 1-4 power, and the enable bits of
    ///   byte 93 unlock classes 5-8. Power_override with Power_set holds it in
    ///   low power (1.5 W) whatever its class.
    /// * CMIS: the module leaves low power by itself; LowPwrRequestSW holds it
    ///   in (or sends it back to) low power.
    fn enforce_power(&mut self, bus: &mut dyn ModuleBus, lower: &[u8; 128], policy: &PowerPolicy) {
        let Some((mem_map, class, max_w)) = self.identity.as_ref().map(|i| (i.mem_map, i.power_class, i.max_power_w))
        else {
            return;
        };
        // a module that states no maximum (class 8 with 0 W) is not trusted
        let allowed = max_w > 0.0 && max_w <= policy.max_power_w + 0.01;
        let was = self.power.clone();
        let mut power = PowerStatus { class, max_power_w: max_w, limited: !allowed, ..PowerStatus::default() };
        match mem_map {
            MemMap::Sff8636 => {
                const MODE_BITS: u8 = 0x0F;
                let desired = if !allowed {
                    sff8636::POWER_OVERRIDE | sff8636::POWER_SET
                } else if class >= 8 {
                    sff8636::HIGH_POWER_5_7 | sff8636::HIGH_POWER_8
                } else if class >= 5 {
                    sff8636::HIGH_POWER_5_7
                } else {
                    0
                };
                power.high_power_needed = class >= 5;
                let reg = sff8636::POWER_CONTROL as u8;
                let current = lower[sff8636::POWER_CONTROL];
                let actual = if current & MODE_BITS == desired {
                    Some(current)
                } else {
                    let mut check = [0u8; 1];
                    let written = bus.write(reg, &[current & !MODE_BITS | desired]).is_ok() && {
                        bus.delay_ms(WRITE_SETTLE_MS);
                        bus.read(reg, &mut check).is_ok()
                    };
                    written.then_some(check[0])
                };
                if actual.is_none() {
                    self.i2c_errors += 1;
                }
                power.confirmed = actual.is_some_and(|v| v & MODE_BITS == desired);
                power.high_power_enabled = allowed && power.high_power_needed && power.confirmed;
            }
            MemMap::Cmis => {
                let reg = cmis::MODULE_CONTROL as u8;
                let current = lower[cmis::MODULE_CONTROL];
                let requested = current & cmis::LOW_POWER_REQUEST_SW != 0;
                let want_low_power = !allowed;
                let ok = requested == want_low_power || {
                    let value = if allowed {
                        current & !cmis::LOW_POWER_REQUEST_SW
                    } else {
                        current | cmis::LOW_POWER_REQUEST_SW
                    };
                    bus.write(reg, &[value]).is_ok()
                };
                if !ok {
                    self.i2c_errors += 1;
                }
                const LOW_PWR: u8 = 1;
                let state = lower[cmis::MODULE_STATE] >> 1 & 0x07;
                power.confirmed = ok && (allowed || state == LOW_PWR);
                power.high_power_enabled = allowed;
            }
            MemMap::Unknown => {}
        }
        if power.limited && was.as_ref().is_none_or(|w| !w.limited) {
            self.events.push(PortEvent::PowerLimited(format!(
                "module needs {}, above the {:.1} W limit: held in low power",
                if max_w > 0.0 { format!("{max_w:.1} W (class {class})") } else { format!("an unstated power (class {class})") },
                policy.max_power_w
            )));
        }
        if power.high_power_enabled && power.high_power_needed && was.as_ref().is_none_or(|w| !w.high_power_enabled) {
            self.events.push(PortEvent::HighPowerEnabled(class));
        }
        self.power = Some(power);
    }

    fn poll_failed(&mut self, now: u64, e: BusError) {
        self.failures += 1;
        self.stale = self.monitors.is_some();
        if self.failures >= MAX_POLL_FAILURES || self.state == PortState::Error {
            self.fail(now, format!("module stopped answering ({e})"));
        }
    }

    fn poll_monitors(&mut self, bus: &mut dyn ModuleBus, now: u64, policy: &PowerPolicy) {
        let lower = match self.read_lower(bus) {
            Ok(lower) => lower,
            Err(e) => return self.poll_failed(now, e),
        };
        if self.identity.as_ref().is_some_and(|id| lower[0] != id.identifier) {
            // another module (swapped faster than the presence pin showed)
            // or garbage: start over
            self.start_init(now);
            return;
        }
        self.process_lower(bus, now, policy, lower);
    }

    /// The monitors from a freshly read lower page (CMIS: and page 11h), and
    /// the power mode checked against the policy.
    fn process_lower(&mut self, bus: &mut dyn ModuleBus, now: u64, policy: &PowerPolicy, lower: [u8; 128]) {
        let Some(identity) = self.identity.clone() else { return };
        let monitors = match identity.mem_map {
            MemMap::Cmis if identity.paged && !identity.passive_copper => {
                // the lane page is optional for this poll: its failure keeps
                // the lower page's temperature and the previous lanes
                let page = self.read_page(bus, identity.mem_map, cmis::LANE_PAGE).ok().flatten();
                let mut m = decode_cmis_monitors(&lower, page.as_ref(), &identity);
                if page.is_none() {
                    m.lanes = self.monitors.as_ref().map(|p| p.lanes.clone()).unwrap_or_default();
                }
                m
            }
            MemMap::Cmis => decode_cmis_monitors(&lower, None, &identity),
            _ => decode_sff8636_monitors(&lower, &identity),
        };
        if monitors.temperature_c.is_some() {
            self.last_temp_ms = Some(now);
        }
        self.state = PortState::Ready;
        self.error = None;
        self.failures = 0;
        self.stale = false;
        self.monitors = Some(monitors);
        self.last_lower = Some(lower);
        self.enforce_power(bus, &lower, policy);
    }

    /// The fan's view of this port at `now`: None when the port holds nothing
    /// that heats up (no module, a passive cable, a low-power module without a
    /// thermometer); `unknown` when a module that may heat up cannot be read
    /// (still starting after a grace time, in error, no fresh temperature).
    pub fn thermal(&self, now: u64) -> Option<ThermalInput> {
        if !self.present || matches!(self.state, PortState::NoPower | PortState::Empty) {
            return None;
        }
        let high_warn_c = self.thresholds.as_ref().and_then(|t| t.temperature_c).map(|l| l.high_warn);
        let unknown =
            Some(ThermalInput { port: self.index, temperature_c: None, high_warn_c, over_temperature: false, unknown: true });
        match (&self.identity, self.state) {
            (Some(id), _) if id.passive_copper => None,
            (Some(id), _) if !id.has_temperature => (id.max_power_w > UNMONITORED_OK_W).then_some(unknown).flatten(),
            // DAC ports hold passive cables: one that cannot be identified is no heat source
            (None, _) if self.kind == PortKind::Dac => None,
            (_, PortState::Initializing) => {
                (now.saturating_sub(self.inserted_ms) >= INIT_THERMAL_GRACE_MS).then_some(unknown).flatten()
            }
            (Some(_), PortState::Ready) => {
                let fresh = self.last_temp_ms.is_some_and(|t| now.saturating_sub(t) <= TEMP_MAX_AGE_MS);
                let m = self.monitors.as_ref().filter(|_| fresh);
                let temperature_c = m.and_then(|m| m.temperature_c);
                Some(ThermalInput {
                    port: self.index,
                    temperature_c,
                    high_warn_c,
                    over_temperature: m.is_some_and(|m| m.temperature_level.is_high()),
                    unknown: temperature_c.is_none(),
                })
            }
            // a module that cannot be read: assume the worst
            _ => unknown,
        }
    }

    pub fn led(&self) -> Led {
        match self.state {
            PortState::NoPower | PortState::Empty => Led::Off,
            PortState::Initializing => Led::SlowBlink,
            PortState::Error => Led::FastBlink,
            PortState::Ready => {
                if self.power.as_ref().is_some_and(|p| p.limited) {
                    return Led::FastBlink;
                }
                match &self.monitors {
                    Some(m) if m.has_module_alarm() => Led::FastBlink,
                    Some(m) if m.has_warning() => Led::SlowBlink,
                    _ => Led::On,
                }
            }
        }
    }

    pub fn status(&self, now: u64) -> PortStatus {
        PortStatus {
            index: self.index,
            name: self.name,
            kind: self.kind,
            present: self.present,
            state: self.state,
            error: self.error.clone(),
            identity: self.identity.clone(),
            monitors: self.monitors.clone(),
            thresholds: self.thresholds.clone(),
            power: self.power.clone(),
            stale: self.stale,
            inserted_s: self.present.then(|| now.saturating_sub(self.inserted_ms) / 1000),
            i2c_errors: self.i2c_errors,
            led: self.led(),
            interrupt: self.interrupt,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::module::tests::lr4_image;

    /// A module on a simulated 2-wire bus: paged memory, page select, a
    /// power control byte, failures on demand.
    pub(crate) struct SimModule {
        pub lower: [u8; 128],
        pub pages: Vec<(u8, [u8; 128])>,
        pub fail: bool,
        pub writes: Vec<(u8, Vec<u8>)>,
        pub clock_ms: u64,
        /// Reads NACKed after each page select (a slow page change).
        pub busy_after_select: u32,
        busy: u32,
    }

    impl SimModule {
        pub(crate) fn from_image(image: &MemImage) -> SimModule {
            let pages = [0u8, 3]
                .iter()
                .filter_map(|&p| image.page(p).map(|d| (p, *d)))
                .collect();
            SimModule { lower: image.lower, pages, fail: false, writes: Vec::new(), clock_ms: 0, busy_after_select: 0, busy: 0 }
        }

        fn byte(&self, offset: usize) -> u8 {
            if offset < 128 {
                return self.lower[offset];
            }
            let page = self.lower[127];
            self.pages.iter().find(|(p, _)| *p == page).map_or(0, |(_, d)| d[offset - 128])
        }
    }

    impl ModuleBus for SimModule {
        fn read(&mut self, offset: u8, buf: &mut [u8]) -> Result<(), BusError> {
            if self.fail {
                return Err(BusError::Nack);
            }
            if self.busy > 0 {
                self.busy -= 1;
                return Err(BusError::Nack);
            }
            for (i, b) in buf.iter_mut().enumerate() {
                *b = self.byte(usize::from(offset) + i);
            }
            Ok(())
        }

        fn write(&mut self, offset: u8, data: &[u8]) -> Result<(), BusError> {
            if self.fail {
                return Err(BusError::Nack);
            }
            self.writes.push((offset, data.to_vec()));
            if usize::from(offset) + data.len() > 127 && offset <= 127 {
                self.busy = self.busy_after_select;
            }
            for (i, &b) in data.iter().enumerate() {
                let o = usize::from(offset) + i;
                if o == 127 && !self.pages.iter().any(|(p, _)| *p == b) {
                    continue; // unsupported page: the select does not stick
                }
                if o < 128 {
                    self.lower[o] = b;
                }
            }
            Ok(())
        }

        fn delay_ms(&mut self, ms: u32) {
            self.clock_ms += u64::from(ms);
        }
    }

    fn insert(port: &mut Port, now: u64) {
        port.sample_presence(true, now);
        port.sample_presence(true, now + 100);
    }

    #[test]
    fn presence_is_debounced() {
        let mut port = Port::new(0, "OPT1", PortKind::Optical);
        port.sample_presence(true, 0);
        assert!(!port.present());
        port.sample_presence(false, 100);
        port.sample_presence(true, 200);
        assert!(!port.present());
        port.sample_presence(true, 300);
        assert!(port.present());
        assert_eq!(port.state(), PortState::Initializing);
        assert_eq!(port.take_events(), vec![PortEvent::Inserted]);
    }

    #[test]
    fn start_up_and_monitors() {
        let mut sim = SimModule::from_image(&lr4_image());
        let mut port = Port::new(2, "OPT1", PortKind::Optical);
        let policy = PowerPolicy::default();
        insert(&mut port, 0);
        assert!(!port.wants_bus(200)); // init delay
        port.poll(&mut sim, 1000, &policy);
        assert_eq!(port.state(), PortState::Ready);
        let id = port.identity().unwrap();
        assert_eq!(id.part_number, "QSFP-100G-LR4");
        let status = port.status(1000);
        assert_eq!(status.thresholds.unwrap().temperature_c.unwrap().high_warn, 70.0);
        assert_eq!(status.monitors.unwrap().temperature_c, Some(41.5));
        assert_eq!(status.led, Led::On);
        assert_eq!(sim.lower[127], 0, "page 00h selected again after start-up");
        let thermal = port.thermal(1000).unwrap();
        assert_eq!(thermal.temperature_c, Some(41.5));
        assert_eq!(thermal.high_warn_c, Some(70.0));
        // class 4: no high power write
        assert!(!sim.writes.iter().any(|(o, _)| *o == 93));
    }

    #[test]
    fn waits_for_data_ready() {
        let mut sim = SimModule::from_image(&lr4_image());
        sim.lower[2] |= sff8636::STATUS_DATA_NOT_READY;
        let mut port = Port::new(2, "OPT1", PortKind::Optical);
        insert(&mut port, 0);
        port.poll(&mut sim, 1000, &PowerPolicy::default());
        assert_eq!(port.state(), PortState::Initializing);
        sim.lower[2] &= !sff8636::STATUS_DATA_NOT_READY;
        port.poll(&mut sim, 2000, &PowerPolicy::default());
        assert_eq!(port.state(), PortState::Ready);
    }

    #[test]
    fn enables_high_power_class() {
        let image = lr4_image();
        let mut sim = SimModule::from_image(&image);
        sim.pages[0].1[1] = 0xC3; // class 7 (5 W)
        let mut port = Port::new(2, "OPT1", PortKind::Optical);
        insert(&mut port, 0);
        port.poll(&mut sim, 1000, &PowerPolicy::default());
        assert_eq!(sim.lower[93] & 0x0F, sff8636::HIGH_POWER_5_7);
        let power = port.status(1000).power.unwrap();
        assert!(power.high_power_needed && power.high_power_enabled && !power.limited);
        assert!(port.take_events().contains(&PortEvent::HighPowerEnabled(7)));
        // the module resets itself: enabled again at the next poll
        sim.lower[93] = 0;
        port.poll(&mut sim, 2000, &PowerPolicy::default());
        assert_eq!(sim.lower[93] & 0x0F, sff8636::HIGH_POWER_5_7);
    }

    #[test]
    fn limits_power_above_policy() {
        let mut sim = SimModule::from_image(&lr4_image());
        sim.pages[0].1[1] = 0xE0; // class 8
        sim.lower[107] = 80; // 8 W
        let mut port = Port::new(2, "OPT1", PortKind::Optical);
        insert(&mut port, 0);
        port.poll(&mut sim, 1000, &PowerPolicy::default());
        assert_eq!(sim.lower[93] & 0x0C, 0);
        let status = port.status(1000);
        assert!(status.power.unwrap().limited);
        assert_eq!(status.led, Led::FastBlink);
    }

    #[test]
    fn errors_and_recovery() {
        let mut sim = SimModule::from_image(&lr4_image());
        let mut port = Port::new(2, "OPT1", PortKind::Optical);
        let policy = PowerPolicy::default();
        insert(&mut port, 0);
        port.poll(&mut sim, 1000, &policy);
        port.take_events();
        sim.fail = true;
        port.poll(&mut sim, 2000, &policy);
        port.poll(&mut sim, 3000, &policy);
        assert_eq!(port.state(), PortState::Ready);
        assert!(port.status(3000).stale);
        port.poll(&mut sim, 4000, &policy);
        assert_eq!(port.state(), PortState::Error);
        assert!(port.thermal(4000).unwrap().unknown);
        assert_eq!(port.led(), Led::FastBlink);
        assert!(!port.wants_bus(5000));
        sim.fail = false;
        port.poll(&mut sim, 9000, &policy);
        assert_eq!(port.state(), PortState::Ready);
        let events = port.take_events();
        assert!(matches!(events[0], PortEvent::Failed(_)));
        assert_eq!(events[1], PortEvent::Recovered);
    }

    #[test]
    fn silent_module_times_out() {
        let mut sim = SimModule::from_image(&lr4_image());
        sim.fail = true;
        let mut port = Port::new(0, "DAC1", PortKind::Dac);
        insert(&mut port, 0);
        port.poll(&mut sim, 1000, &PowerPolicy::default());
        assert_eq!(port.state(), PortState::Initializing);
        port.poll(&mut sim, 10_100, &PowerPolicy::default());
        assert_eq!(port.state(), PortState::Error);
        assert!(port.status(10_100).error.unwrap().contains("does not answer"));
    }

    #[test]
    fn removal_and_rail() {
        let mut sim = SimModule::from_image(&lr4_image());
        let mut port = Port::new(2, "OPT1", PortKind::Optical);
        insert(&mut port, 0);
        port.poll(&mut sim, 1000, &PowerPolicy::default());
        port.sample_presence(false, 1100);
        port.sample_presence(false, 1200);
        assert_eq!(port.state(), PortState::Empty);
        assert!(port.identity().is_none());
        port.set_rail(false, 1300);
        assert_eq!(port.state(), PortState::NoPower);
        port.sample_presence(true, 1400);
        port.sample_presence(true, 1500);
        assert_eq!(port.state(), PortState::NoPower);
        port.set_rail(true, 1600);
        insert(&mut port, 1700);
        assert_eq!(port.state(), PortState::Initializing);
    }

    /// The JSON the web page reads (field names and enum spellings).
    #[test]
    fn status_json_for_the_web_page() {
        let mut ports = vec![Port::new(0, "DAC1", PortKind::Dac), Port::new(1, "DAC2", PortKind::Dac)];
        let mut opt1 = Port::new(2, "OPT1", PortKind::Optical);
        let mut sim = SimModule::from_image(&lr4_image());
        sim.lower[3] = 0x01; // lane 1 Rx LOS
        insert(&mut opt1, 0);
        opt1.poll(&mut sim, 1000, &PowerPolicy::default());
        let mut opt2 = Port::new(3, "OPT2", PortKind::Optical);
        let mut hot = SimModule::from_image(&lr4_image());
        hot.pages[0].1[1] = 0xC3; // class 7
        hot.lower[22] = 68;
        hot.lower[6] = 0x20;
        insert(&mut opt2, 0);
        opt2.poll(&mut hot, 1000, &PowerPolicy::default());
        let mut dac = SimModule::from_image(&lr4_image());
        dac.pages[0].1[147 - 128] = 0xA0;
        dac.pages[0].1[146 - 128] = 1;
        insert(&mut ports[0], 0);
        ports[0].poll(&mut dac, 1000, &PowerPolicy::default());
        ports.push(opt1);
        ports.push(opt2);
        let statuses: Vec<PortStatus> = ports.iter().map(|p| p.status(61_000)).collect();
        let json = serde_json::to_value(&statuses).unwrap();
        assert_eq!(json[2]["state"], "ready");
        assert_eq!(json[2]["led"], "slow-blink");
        assert_eq!(json[1]["state"], "empty");
        assert_eq!(json[0]["identity"]["passive_copper"], true);
        assert_eq!(json[2]["identity"]["part_number"], "QSFP-100G-LR4");
        assert_eq!(json[2]["monitors"]["lanes"][0]["rx_los"], true);
        assert_eq!(json[3]["monitors"]["temperature_level"], "high-warn");
        assert_eq!(json[3]["power"]["high_power_enabled"], true);
        assert_eq!(json[2]["thresholds"]["temperature_c"]["high_warn"], 70.0);
        assert_eq!(json[2]["kind"], "optical");
        if let Ok(path) = std::env::var("QSFP_SAMPLE_PORTS_JSON") {
            std::fs::write(path, json.to_string()).unwrap();
        }
    }

    fn ready_port(sim: &mut SimModule, kind: PortKind, policy: &PowerPolicy) -> Port {
        let mut port = Port::new(2, "OPT1", kind);
        insert(&mut port, 0);
        port.poll(sim, 1000, policy);
        port
    }

    #[test]
    fn unavailable_bus_counts_as_failure() {
        let mut sim = SimModule::from_image(&lr4_image());
        let policy = PowerPolicy::default();
        let mut port = ready_port(&mut sim, PortKind::Optical, &policy);
        for t in [2000, 3000, 4000] {
            port.poll(&mut UnavailableBus(-1), t, &policy);
        }
        assert_eq!(port.state(), PortState::Error);
        assert!(port.thermal(4000).unwrap().unknown);
    }

    #[test]
    fn temperature_goes_stale() {
        let mut sim = SimModule::from_image(&lr4_image());
        let port = ready_port(&mut sim, PortKind::Optical, &PowerPolicy::default());
        assert_eq!(port.thermal(1000 + TEMP_MAX_AGE_MS).unwrap().temperature_c, Some(41.5));
        let late = port.thermal(1001 + TEMP_MAX_AGE_MS).unwrap();
        assert!(late.unknown && late.temperature_c.is_none());
    }

    #[test]
    fn slow_start_up_is_an_unknown_heat_source_on_optical_ports_only() {
        let mut sim = SimModule::from_image(&lr4_image());
        sim.fail = true;
        let mut opt = Port::new(2, "OPT1", PortKind::Optical);
        let mut dac = Port::new(0, "DAC1", PortKind::Dac);
        for port in [&mut opt, &mut dac] {
            insert(port, 0);
            port.poll(&mut sim, 1000, &PowerPolicy::default());
        }
        assert!(opt.thermal(2000).is_none());
        assert!(opt.thermal(100 + INIT_THERMAL_GRACE_MS).unwrap().unknown);
        assert!(dac.thermal(100 + INIT_THERMAL_GRACE_MS).is_none());
    }

    #[test]
    fn data_not_ready_after_timeout_gives_no_temperature() {
        let mut sim = SimModule::from_image(&lr4_image());
        sim.lower[2] |= sff8636::STATUS_DATA_NOT_READY;
        let mut port = Port::new(2, "OPT1", PortKind::Optical);
        insert(&mut port, 0);
        port.poll(&mut sim, 10_100, &PowerPolicy::default());
        assert_eq!(port.state(), PortState::Ready);
        assert!(port.thermal(10_100).unwrap().unknown);
        assert_eq!(port.led(), Led::SlowBlink);
    }

    #[test]
    fn power_limit_holds_class_1_to_4_modules_in_low_power() {
        let mut sim = SimModule::from_image(&lr4_image()); // class 4, 3.5 W
        let port = ready_port(&mut sim, PortKind::Optical, &PowerPolicy { max_power_w: 3.0 });
        assert_eq!(sim.lower[93] & 0x0F, sff8636::POWER_OVERRIDE | sff8636::POWER_SET);
        let power = port.status(1000).power.unwrap();
        assert!(power.limited && power.confirmed && !power.high_power_enabled);
    }

    #[test]
    fn class_8_without_a_stated_maximum_is_limited() {
        let mut sim = SimModule::from_image(&lr4_image());
        sim.pages[0].1[1] = 0xE0; // class 8, byte 107 = 0
        let port = ready_port(&mut sim, PortKind::Optical, &PowerPolicy::default());
        assert!(port.status(1000).power.unwrap().limited);
        assert_eq!(sim.lower[93] & 0x0C, 0);
    }

    #[test]
    fn raising_the_limit_releases_the_module() {
        let mut sim = SimModule::from_image(&lr4_image());
        sim.pages[0].1[1] = 0xC3; // class 7, 5 W
        let mut port = ready_port(&mut sim, PortKind::Optical, &PowerPolicy { max_power_w: 4.0 });
        assert_eq!(sim.lower[93] & 0x0F, 0x03);
        port.poll(&mut sim, 2000, &PowerPolicy::default());
        assert_eq!(sim.lower[93] & 0x0F, sff8636::HIGH_POWER_5_7);
        assert!(port.status(2000).power.unwrap().high_power_enabled);
    }

    fn cmis_sim(power_quarter_w: u8, state: u8) -> SimModule {
        let mut lower = [0u8; 128];
        lower[0] = 0x18;
        lower[3] = state << 1;
        lower[14] = 45;
        let mut p0 = [0u8; 128];
        p0[129 - 128..145 - 128].copy_from_slice(b"VENDOR CMIS     ");
        p0[200 - 128] = 6 << 5;
        p0[201 - 128] = power_quarter_w;
        let mut p1 = [0u8; 128];
        p1[159 - 128] = 0x01; // temperature monitor
        let image = MemImage::new(lower);
        let mut sim = SimModule::from_image(&image);
        sim.pages = vec![(0, p0), (1, p1), (2, [0u8; 128]), (0x11, [0u8; 128])];
        sim
    }

    #[test]
    fn cmis_power_limit_and_fault() {
        let mut sim = cmis_sim(24, 3); // 6 W, Ready
        let mut port = ready_port(&mut sim, PortKind::Optical, &PowerPolicy::default());
        assert_ne!(sim.lower[26] & cmis::LOW_POWER_REQUEST_SW, 0);
        let power = port.status(1000).power.unwrap();
        assert!(power.limited && !power.confirmed, "still Ready: not confirmed yet");
        sim.lower[3] = 1 << 1; // LowPwr
        port.poll(&mut sim, 2000, &PowerPolicy::default());
        assert!(port.status(2000).power.unwrap().confirmed);
        assert_eq!(port.thermal(2000).unwrap().temperature_c, Some(45.0));
        // within the limit, and the module reports a fault
        let mut sim = cmis_sim(16, 5); // 4 W, Fault
        let port = ready_port(&mut sim, PortKind::Optical, &PowerPolicy::default());
        assert_eq!(sim.lower[26] & cmis::LOW_POWER_REQUEST_SW, 0);
        assert_eq!(port.led(), Led::FastBlink);
    }

    #[test]
    fn cmis_lane_page_selects_bank_0() {
        let mut sim = cmis_sim(16, 3);
        ready_port(&mut sim, PortKind::Optical, &PowerPolicy::default());
        assert!(sim.writes.iter().any(|(o, d)| *o == 126 && d == &[0, 0x11]), "{:?}", sim.writes);
    }

    #[test]
    fn slow_page_change_is_waited_for() {
        let mut sim = SimModule::from_image(&lr4_image());
        sim.busy_after_select = 3; // NACKs for 3 reads (6 ms) after each select
        let port = ready_port(&mut sim, PortKind::Optical, &PowerPolicy::default());
        assert_eq!(port.state(), PortState::Ready);
        assert!(port.status(1000).thresholds.is_some());
    }
}
