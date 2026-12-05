//! The monitor task: it owns the ports' lines, the I2C controller and the
//! fan. Every 100 ms it samples presence, interrupt and the module rail;
//! every second it talks to the modules, runs the fan controller and
//! publishes snapshots for the console and the web interface. It is under
//! the task watchdog: should it ever stop, the chip restarts (and the fan
//! runs at full speed from boot until the controller takes over again).

use std::ffi::CStr;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::Duration;

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::gpio::Gpio45;
use esp_idf_svc::hal::ledc::config::TimerConfig;
use esp_idf_svc::hal::ledc::{LedcDriver, LedcTimerDriver, Resolution, CHANNEL0, TIMER0};
use esp_idf_svc::hal::task::thread::ThreadSpawnConfiguration;
use esp_idf_svc::hal::units::Hertz;
use esp_idf_svc::sys::EspError;
use qsfp_core::fan::{rpm_from_pulses, FanController, FanOutput, FanStatus};
use qsfp_core::module::{cmis, sff8636, MemMap};
use qsfp_core::port::{read_upper_page, ModuleBus, Port, PortEvent, PowerPolicy, UnavailableBus};

use crate::board::{self, PortPins, PORTS};
use crate::idf::gpio;
use crate::idf::i2c::I2cSession;
use crate::idf::system::{self, uptime_ms};
use crate::idf::tach::Tach;
use crate::state::{led_to_u8, lock, shared};

const TICK: Duration = Duration::from_millis(100);
const POLL_MS: u64 = 1000;
/// ResetL low for this long (SFF-8636: at least 10 us).
const RESET_PULSE: Duration = Duration::from_millis(100);
/// Commands handled per tick (the rest wait for the next one).
const COMMANDS_PER_TICK: usize = 2;

pub enum MonitorCmd {
    /// Pulse a module's ResetL and start it up again.
    Reset(usize),
    /// A module's lower page (as last polled) and upper page `page` (read
    /// now): 256 bytes, and whether the lower page is the polled copy.
    Dump { port: usize, page: u8, reply: Sender<Result<(Vec<u8>, bool), String>> },
}

/// GPIO45, the fan PWM pin (also taken as `pins.gpio45` for the LEDC driver).
const FAN_PWM_GPIO: gpio::Pin = 45;

/// The fan at full speed from boot until the controller runs: its power on.
/// GPIO45 is left as reset made it (an input with the strap pin's pull-down),
/// so Q3 is off and the fan's PWM line floats high: full speed. (Each pin is
/// configured once: ESP-IDF warns about a pin configured twice.)
pub fn fan_on_at_boot() {
    let _ = gpio::output(board::FAN_ENABLE, true);
}

/// The fan's switch, PWM and tachometer.
pub struct FanHw {
    /// None if the PWM failed: the PWM pin is then held low, so the fan runs
    /// at full speed whenever it is switched on.
    pwm: Option<LedcDriver<'static>>,
    tach: Option<Tach>,
    last_tach_ms: u64,
    fault: Option<String>,
}

impl FanHw {
    /// The fan's drivers (after [`fan_on_at_boot`]), the fan left running at
    /// full speed until the first [`apply`](Self::apply).
    pub fn new(timer: TIMER0<'static>, channel: CHANNEL0<'static>, pin: Gpio45<'static>) -> Result<FanHw, EspError> {
        // configured (on) by fan_on_at_boot, which main() calls first
        gpio::set(board::FAN_ENABLE, true);
        let pwm = (|| {
            let config = TimerConfig::new().frequency(Hertz(board::FAN_PWM_HZ)).resolution(Resolution::Bits10);
            let mut pwm = LedcDriver::new(channel, LedcTimerDriver::new(timer, &config)?, pin)?;
            pwm.set_duty(0)?; // pin low: full speed
            Ok::<_, EspError>(pwm)
        })();
        let mut fault = None;
        let pwm = match pwm {
            Ok(p) => Some(p),
            Err(e) => {
                log::error!("fan PWM unavailable ({e}): the fan runs at full speed when on");
                fault = Some(format!("PWM unavailable ({e}): full speed when on"));
                let _ = gpio::output(FAN_PWM_GPIO, false);
                None
            }
        };
        let tach = match Tach::new(board::FAN_TACH) {
            Ok(t) => Some(t),
            Err(e) => {
                log::warn!("fan tachometer unavailable ({e})");
                fault.get_or_insert_with(|| format!("no tachometer ({e}): no speed, no stall detection"));
                None
            }
        };
        Ok(FanHw { pwm, tach, last_tach_ms: uptime_ms(), fault })
    }

    fn apply(&mut self, out: &FanOutput) {
        if let Some(pwm) = self.pwm.as_mut() {
            // Q3 inverts: the fan's PWM line is low while the pin is high
            let pin_percent = if out.power { 100 - u32::from(out.duty.min(100)) } else { 0 };
            let duty = pwm.get_max_duty() * pin_percent / 100;
            if let Err(e) = pwm.set_duty(duty) {
                // give the pin back to the GPIO matrix, held low: full speed
                log::error!("fan PWM failed ({e}): the fan runs at full speed when on");
                self.fault = Some(format!("PWM failed ({e}): full speed when on"));
                self.pwm = None;
                let _ = gpio::output(FAN_PWM_GPIO, false);
            }
        }
        gpio::set(board::FAN_ENABLE, out.power);
    }

    /// The fan speed since the last call (None: no tachometer reading).
    fn rpm(&mut self, pulses_per_rev: u8) -> Option<u32> {
        let tach = self.tach.as_mut()?;
        let pulses = tach.take();
        let now = uptime_ms(); // when the counter was sampled
        let interval = u32::try_from(now.saturating_sub(self.last_tach_ms)).unwrap_or(u32::MAX);
        self.last_tach_ms = now;
        pulses.map(|p| rpm_from_pulses(p, interval, pulses_per_rev))
    }
}

fn setup_pins() {
    for p in &PORTS {
        for pin in [p.present_l, p.int_l, p.sda, p.scl] {
            if let Err(e) = gpio::input(pin) {
                log::error!("{}: GPIO{pin}: {e}", p.name);
            }
        }
        // released: the board's pull-up keeps the module out of reset
        let _ = gpio::open_drain(p.reset_l, true);
        let _ = gpio::output(p.led, false);
    }
}

/// Spawn a thread on core 1 (Wi-Fi and lwIP run on core 0) at `priority`, so
/// fan control and monitoring keep their pace whatever the network does.
fn spawn_on_core1(name: &'static CStr, stack: usize, priority: u8, f: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    let config =
        ThreadSpawnConfiguration { name: Some(name), stack_size: stack, priority, pin_to_core: Some(Core::Core1), ..Default::default() };
    if let Err(e) = config.set() {
        log::warn!("thread configuration: {e}");
    }
    let result = thread::Builder::new().stack_size(stack).spawn(f).map(|_| ());
    let _ = ThreadSpawnConfiguration::default().set();
    result
}

pub fn start(fan_hw: Option<FanHw>, rx: Receiver<MonitorCmd>) -> std::io::Result<()> {
    setup_pins();
    crate::idf::i2c::quiet_driver_logs();
    // above the consoles and the web server (5), below Wi-Fi (23)
    spawn_on_core1(c"monitor", 12 * 1024, 10, move || run(fan_hw, rx))?;
    spawn_on_core1(c"leds", 3 * 1024, 9, leds)
}

fn log_event(name: &str, event: PortEvent) {
    match event {
        PortEvent::Inserted => log::info!("{name}: module inserted"),
        PortEvent::Removed => log::info!("{name}: module removed"),
        PortEvent::Ready(summary) => log::info!("{name}: {summary}"),
        PortEvent::HighPowerEnabled(class) => log::info!("{name}: high power class {class} enabled"),
        PortEvent::PowerLimited(why) => log::warn!("{name}: {why}"),
        PortEvent::Failed(why) => log::warn!("{name}: {why}"),
        PortEvent::Recovered => log::info!("{name}: module answers again"),
    }
}

/// The lower page (the last polled copy if there is one: reading it again
/// would consume its latched flags) and upper page `page`, read now.
fn dump(pins: &PortPins, polled: Option<&[u8; 128]>, page: u8) -> Result<(Vec<u8>, bool), String> {
    let mut bus = I2cSession::open(pins.sda, pins.scl).map_err(|e| format!("I2C: {e}"))?;
    let lower = match polled {
        Some(lower) => *lower,
        None => {
            let mut lower = [0u8; 128];
            bus.read(0, &mut lower).map_err(|e| e.to_string())?;
            lower
        }
    };
    let mem_map = MemMap::from_identifier(lower[0]);
    let paged = match mem_map {
        MemMap::Cmis => lower[cmis::MEMORY_MODEL] & cmis::MEMORY_MODEL_FLAT == 0,
        _ => lower[sff8636::STATUS] & sff8636::STATUS_FLAT_MEM == 0,
    };
    let upper = if paged {
        let upper = read_upper_page(&mut bus, mem_map, page).map_err(|e| e.to_string())?;
        if page != 0 {
            let _ = read_upper_page(&mut bus, mem_map, 0);
        }
        upper.ok_or_else(|| format!("the module has no page {page:02X}h"))?
    } else if page == 0 {
        let mut upper = [0u8; 128];
        bus.read(128, &mut upper).map_err(|e| e.to_string())?;
        upper
    } else {
        return Err("the module has flat memory: only page 00h".into());
    };
    let mut out = lower.to_vec();
    out.extend_from_slice(&upper);
    Ok((out, polled.is_some()))
}

fn run(mut fan_hw: Option<FanHw>, rx: Receiver<MonitorCmd>) {
    let shared = shared();
    if !system::watchdog_subscribe() {
        log::warn!("monitor: not under the task watchdog");
    }
    let mut ports: Vec<Port> = PORTS.iter().enumerate().map(|(i, p)| Port::new(i, p.name, p.kind)).collect();
    let mut fan = FanController::new();
    let mut next_poll = uptime_ms() + 300;
    let mut rail_was = true;
    loop {
        system::watchdog_feed();
        let started = uptime_ms();
        let now = started;
        // with the module rail off (no 12 V) every pulled-up line reads low;
        // SCL is high whenever the rail is up (no transfer runs now)
        let rail = PORTS.iter().any(|p| gpio::is_high(p.scl));
        if rail != rail_was {
            if rail {
                log::info!("module 3.3 V rail is up");
            } else {
                log::warn!("module 3.3 V rail is off: no 12 V input?");
            }
            rail_was = rail;
            shared.rail_on.store(rail, Ordering::Relaxed);
        }
        for (port, pins) in ports.iter_mut().zip(&PORTS) {
            port.set_rail(rail, now);
            port.sample_presence(!gpio::is_high(pins.present_l), now);
            port.set_interrupt(rail && !gpio::is_high(pins.int_l));
        }

        for cmd in rx.try_iter().take(COMMANDS_PER_TICK) {
            match cmd {
                MonitorCmd::Reset(i) => {
                    if let (Some(port), Some(pins)) = (ports.get_mut(i), PORTS.get(i)) {
                        log::info!("{}: resetting the module", pins.name);
                        gpio::set(pins.reset_l, false);
                        thread::sleep(RESET_PULSE);
                        gpio::set(pins.reset_l, true);
                        port.reinit(uptime_ms());
                    }
                }
                MonitorCmd::Dump { port, page, reply } => {
                    let result = match (ports.get(port), PORTS.get(port)) {
                        (Some(p), Some(pins)) if p.present() && rail => dump(pins, p.last_lower(), page),
                        (Some(_), Some(_)) => Err("no module (or no power)".into()),
                        _ => Err("no such port".into()),
                    };
                    let _ = reply.send(result);
                }
            }
        }

        if now >= next_poll {
            next_poll = now + POLL_MS;
            let settings = shared.settings();
            let policy = PowerPolicy { max_power_w: settings.max_module_power_w as f32 };
            for (port, pins) in ports.iter_mut().zip(&PORTS) {
                if !port.wants_bus(now) {
                    continue;
                }
                match I2cSession::open(pins.sda, pins.scl) {
                    Ok(mut bus) => port.poll(&mut bus, now, &policy),
                    // the same as a module that does not answer
                    Err(e) => port.poll(&mut UnavailableBus(e.code()), now, &policy),
                }
            }
            for port in &mut ports {
                for event in port.take_events() {
                    log_event(port.name, event);
                }
            }

            let cfg = &settings.fan;
            let rpm = fan_hw.as_mut().and_then(|f| f.rpm(cfg.pulses_per_rev));
            let fan_now = uptime_ms();
            let output = if rail {
                let sources: Vec<_> = ports.iter().filter_map(|p| p.thermal(fan_now)).collect();
                fan.step(cfg, fan_now, &sources, rpm)
            } else {
                fan.no_power(fan_now)
            };
            if let Some(hw) = fan_hw.as_mut() {
                hw.apply(&output);
            }
            let fault = match fan_hw.as_ref() {
                Some(hw) => hw.fault.clone(),
                None => Some("fan power switch unavailable: no fan control".into()),
            };
            let previous = lock(&shared.fan).as_ref().map(|f| f.output.stalled);
            if output.stalled && previous == Some(false) {
                log::warn!("fan stalled: 0 rpm at {} % duty", output.duty);
            }
            *lock(&shared.fan) = Some(FanStatus { output, rpm, fault, config: cfg.clone() });
            *lock(&shared.ports) = ports.iter().map(|p| p.status(now)).collect();
            shared.monitor_cycles.fetch_add(1, Ordering::Relaxed);
            shared.stack.monitor.store(system::stack_high_water_mark(), Ordering::Relaxed);
        }
        for (led, port) in shared.leds.iter().zip(&ports) {
            led.store(led_to_u8(port.led()), Ordering::Relaxed);
        }

        let spent = Duration::from_millis(uptime_ms().saturating_sub(started));
        thread::sleep(TICK.saturating_sub(spent).max(Duration::from_millis(10)));
    }
}

/// The LED task: slow blink 1 Hz, fast blink 4 Hz, identify 8 Hz.
fn leds() {
    use crate::state::led_from_u8;
    use qsfp_core::port::Led;
    let shared = shared();
    let mut phase: u32 = 0;
    loop {
        let now = uptime_ms();
        for (i, pins) in PORTS.iter().enumerate() {
            let on = if shared.identifying(i, now) {
                phase % 2 == 0
            } else {
                match led_from_u8(shared.leds[i].load(Ordering::Relaxed)) {
                    Led::Off => false,
                    Led::On => true,
                    Led::SlowBlink => phase / 8 % 2 == 0,
                    Led::FastBlink => phase / 2 % 2 == 0,
                }
            };
            gpio::set(pins.led, on);
        }
        phase = phase.wrapping_add(1);
        thread::sleep(Duration::from_millis(62));
    }
}
