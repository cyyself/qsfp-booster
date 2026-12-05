//! The serial consoles on UART0 and the native USB port: a line editor
//! (echo, backspace, Ctrl-C, hidden password entry) and the commands of
//! `qsfp_core::cmdline`. Each answer goes to the port the command came from;
//! the log goes to both.

use std::fmt::Write as _;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use qsfp_core::auth::{self, PasswordHash};
use qsfp_core::cmdline::{self, Command, FanSetting, PORT_NAMES};
use qsfp_core::fan::{FanConfig, FanMode};
use qsfp_core::report;
use qsfp_core::units::fmt_duration;

use crate::idf::serial::{self, SerialPort};
use crate::idf::system::{self, uptime_ms};
use crate::monitor::MonitorCmd;
use crate::state::{lock, shared};
use crate::wifi::{self, WifiCmd, WifiState};

const LINE_MAX: usize = 256;
/// The power a module may be enabled for, W: the board is built for 5 W.
const POWER_RANGE: std::ops::RangeInclusive<f64> = crate::settings::MIN_MODULE_POWER_W..=crate::settings::MAX_MODULE_POWER_W;
const BOARD_POWER_W: f64 = 5.0;

/// A question the next line answers.
enum Pending {
    None,
    WebPassword,
    WebPasswordRepeat(String),
    WifiPassword(String),
}

impl Pending {
    fn prompt(&self) -> &'static str {
        match self {
            Pending::None => "> ",
            Pending::WebPassword => "New web password (8-64 characters): ",
            Pending::WebPasswordRepeat(_) => "Repeat the password: ",
            Pending::WifiPassword(_) => "Wi-Fi password (empty for an open network): ",
        }
    }

    fn hidden(&self) -> bool {
        !matches!(self, Pending::None)
    }
}

struct Console {
    port: SerialPort,
    line: Vec<u8>,
    pending: Pending,
    /// Inside an escape sequence: 1 after ESC, 2 after ESC [.
    escape: u8,
    last_cr: bool,
}

impl Console {
    fn write(&self, text: &str) {
        let mut out = String::with_capacity(text.len() + 16);
        for c in text.chars() {
            if c == '\n' {
                out.push('\r');
            }
            out.push(c);
        }
        self.port.write(out.as_bytes());
    }

    fn println(&self, text: &str) {
        self.write(text);
        self.write("\n");
    }

    fn prompt(&self) {
        self.write(self.pending.prompt());
    }

    fn feed(&mut self, byte: u8) {
        match self.escape {
            1 => {
                self.escape = if byte == b'[' || byte == b'O' { 2 } else { 0 };
                return;
            }
            2 => {
                if (0x40..=0x7E).contains(&byte) {
                    self.escape = 0;
                }
                return;
            }
            _ => {}
        }
        let was_cr = std::mem::replace(&mut self.last_cr, byte == b'\r');
        match byte {
            0x1B => self.escape = 1,
            b'\n' if was_cr => {}
            b'\r' | b'\n' => {
                self.write("\n");
                let line = String::from_utf8_lossy(&self.line).into_owned();
                self.line.clear();
                self.submit(line);
                self.prompt();
                shared().stack.console.store(system::stack_high_water_mark(), std::sync::atomic::Ordering::Relaxed);
            }
            0x08 | 0x7F => {
                if self.line.pop().is_some() {
                    self.write("\x08 \x08");
                }
            }
            0x03 => {
                self.line.clear();
                self.pending = Pending::None;
                self.write("^C\n");
                self.prompt();
            }
            0x15 => {
                // Ctrl-U: erase the line
                for _ in 0..self.line.len() {
                    self.write("\x08 \x08");
                }
                self.line.clear();
            }
            0x20..=0x7E if self.line.len() < LINE_MAX => {
                self.line.push(byte);
                let echo = if self.pending.hidden() { b'*' } else { byte };
                self.port.write(&[echo]);
            }
            _ => {}
        }
    }

    fn submit(&mut self, line: String) {
        let out = match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::WebPassword => match auth::validate_password(&line) {
                Ok(()) => {
                    self.pending = Pending::WebPasswordRepeat(line);
                    return;
                }
                Err(e) => e,
            },
            Pending::WebPasswordRepeat(first) if first == line => set_web_password(&line),
            Pending::WebPasswordRepeat(_) => "the passwords differ: nothing changed".into(),
            Pending::WifiPassword(ssid) => set_wifi(&ssid, &line),
            Pending::None => match cmdline::parse(&line) {
                Ok(None) => return,
                Ok(Some(Command::WebPassword(None))) => {
                    self.pending = Pending::WebPassword;
                    return;
                }
                Ok(Some(Command::WifiSet { ssid, password: None })) => {
                    self.pending = Pending::WifiPassword(ssid);
                    return;
                }
                Ok(Some(cmd)) => execute(cmd),
                Err(e) => e,
            },
        };
        if !out.is_empty() {
            self.println(out.trim_end_matches('\n'));
        }
    }
}

fn set_web_password(password: &str) -> String {
    if let Err(e) = auth::validate_password(password) {
        return e;
    }
    let hash = PasswordHash::new(password, system::random::<16>(), auth::ITERATIONS).encode();
    match shared().set_password(Some(hash), None, None, uptime_ms()) {
        Ok(_) => {
            log::info!("console: web password set");
            "web password set (every web session ended)".into()
        }
        Err(e) => e,
    }
}

fn set_wifi(ssid: &str, password: &str) -> String {
    if let Err(e) = wifi::validate(ssid, password) {
        return e;
    }
    let result = shared().update_settings(|s| {
        s.wifi_ssid = ssid.to_owned();
        s.wifi_password = password.to_owned();
        s.wifi_enabled = true;
        Ok(())
    });
    match result {
        Ok(()) => {
            {
                let mut w = lock(&shared().wifi);
                w.ssid = ssid.to_owned();
                w.state = WifiState::Connecting;
                w.last_error = None;
            }
            let _ = shared().wifi_cmd.send(WifiCmd::Reconfigure);
            format!("Wi-Fi set to '{ssid}', connecting ('wifi' shows the status)")
        }
        Err(e) => e,
    }
}

fn fan_update(f: impl FnOnce(&mut FanConfig)) -> String {
    match shared().update_settings(|s| {
        f(&mut s.fan);
        Ok(())
    }) {
        Ok(()) => format!("fan settings saved\n{}", report::fan_config_text(&shared().settings().fan)),
        Err(e) => e,
    }
}

fn wifi_text() -> String {
    let w = lock(&shared().wifi).clone();
    let s = shared().settings();
    let mut out = match w.state {
        WifiState::Disabled => "Wi-Fi: off ('wifi on' to enable)".to_owned(),
        WifiState::NotConfigured => "Wi-Fi: not configured ('wifi set <ssid> [<password>]')".to_owned(),
        WifiState::Starting => "Wi-Fi: starting".to_owned(),
        WifiState::Connecting => format!("Wi-Fi: connecting to '{}'", s.wifi_ssid),
        WifiState::Retrying => format!("Wi-Fi: not connected to '{}', retrying", s.wifi_ssid),
        WifiState::Connected => format!(
            "Wi-Fi: connected to '{}', IP {}{}{}",
            w.ssid,
            w.ip.as_deref().unwrap_or("?"),
            w.gateway.as_ref().map(|g| format!(", gateway {g}")).unwrap_or_default(),
            w.rssi.map(|r| format!(", {r} dBm")).unwrap_or_default()
        ),
    };
    if let Some(e) = &w.last_error {
        let _ = write!(out, "\n  last error: {e}");
    }
    let _ = write!(out, "\n  MAC {}, host name {}", w.mac, w.hostname);
    out
}

fn web_text() -> String {
    let ip = lock(&shared().wifi).ip.clone();
    let sessions = shared().session_count();
    format!(
        "web console: {}, password {}, {} session(s)",
        ip.map_or("no network yet".to_owned(), |ip| format!("http://{ip}/")),
        if shared().password().is_some() { "set" } else { "NOT set (locked: 'web passwd' sets one)" },
        sessions
    )
}

fn status_text() -> String {
    let shared = shared();
    let mut out = format!(
        "QSFP Booster {}, up {}, module rail {}\n",
        env!("CARGO_PKG_VERSION"),
        fmt_duration(uptime_ms() / 1000),
        if shared.rail_on.load(std::sync::atomic::Ordering::Relaxed) { "on" } else { "OFF (no 12 V input?)" }
    );
    for p in lock(&shared.ports).iter() {
        let _ = writeln!(out, "{}", report::port_line(p));
    }
    if let Some(f) = lock(&shared.fan).as_ref() {
        let _ = writeln!(out, "{}", report::fan_text(f));
    }
    let _ = writeln!(out, "{}", wifi_text().lines().next().unwrap_or(""));
    out.push_str(&web_text());
    out
}

fn info_text() -> String {
    use esp_idf_svc::sys::{ESP_IDF_VERSION_MAJOR, ESP_IDF_VERSION_MINOR, ESP_IDF_VERSION_PATCH};
    use std::sync::atomic::Ordering::Relaxed;
    let heap = system::heap();
    let stack = &shared().stack;
    let mark = |v: &std::sync::atomic::AtomicU32| match v.load(Relaxed) {
        0 => "-".to_owned(),
        v => format!("{v}"),
    };
    format!(
        "QSFP Booster firmware {} (ESP-IDF {ESP_IDF_VERSION_MAJOR}.{ESP_IDF_VERSION_MINOR}.{ESP_IDF_VERSION_PATCH})\n  \
         uptime {}, last reset: {}\n  heap {} free, {} lowest, {} largest block\n  \
         least free stack: monitor {}, console {}, web {} bytes\n  MAC {}",
        env!("CARGO_PKG_VERSION"),
        fmt_duration(uptime_ms() / 1000),
        system::reset_reason(),
        heap.free,
        heap.min_free,
        heap.largest_block,
        mark(&stack.monitor),
        mark(&stack.console),
        mark(&stack.web),
        system::fmt_mac(&system::sta_mac())
    )
}

fn dump(port: usize, page: u8) -> String {
    let (tx, rx) = mpsc::channel();
    let _ = shared().monitor.send(MonitorCmd::Dump { port, page, reply: tx });
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok((bytes, polled))) => format!(
            "{} lower page{}\n{}{} upper page {page:02X}h\n{}",
            PORT_NAMES[port],
            if polled { " (as of the last poll: latched flags are read once)" } else { "" },
            report::hexdump(0, &bytes[..128]),
            PORT_NAMES[port],
            report::hexdump(128, &bytes[128..])
        ),
        Ok(Err(e)) => format!("dump failed: {e}"),
        Err(_) => "dump: no answer from the monitor task".into(),
    }
}

fn scan() -> String {
    let (tx, rx) = mpsc::channel();
    let _ = shared().wifi_cmd.send(WifiCmd::Scan(tx));
    match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(Ok(aps)) if aps.is_empty() => "no networks found".into(),
        Ok(Ok(aps)) => {
            let mut out = String::from("  dBm  ch  BSSID              security          SSID\n");
            for ap in aps {
                let _ = writeln!(out, "  {:>4} {:>3}  {}  {:<17} {}", ap.rssi, ap.channel, ap.bssid, ap.auth, ap.ssid);
            }
            out
        }
        Ok(Err(e)) => e,
        Err(_) => "scan: no answer (Wi-Fi busy connecting? try again)".into(),
    }
}

fn execute(cmd: Command) -> String {
    let shared = shared();
    match cmd {
        Command::Help => cmdline::HELP.into(),
        Command::Status => status_text(),
        Command::Info => info_text(),
        Command::Port(i) => lock(&shared.ports).get(i).map_or("no data yet".into(), report::port_details),
        Command::PortReset(i) => {
            let _ = shared.monitor.send(MonitorCmd::Reset(i));
            format!("{}: module reset", PORT_NAMES[i])
        }
        Command::PortIdentify(i) => {
            shared.identify(i, uptime_ms());
            format!("{}: LED blinks for 10 s", PORT_NAMES[i])
        }
        Command::Dump { port, page } => dump(port, page),
        Command::Fan => {
            let fan = lock(&shared.fan).clone();
            let mut out = fan.as_ref().map_or("fan: no data yet".into(), report::fan_text);
            out.push('\n');
            out.push_str(&report::fan_config_text(&shared.settings().fan));
            out
        }
        Command::FanAuto => fan_update(|f| f.mode = FanMode::Auto),
        Command::FanManual(duty) => fan_update(|f| {
            f.mode = FanMode::Manual;
            f.manual_duty = duty;
        }),
        Command::FanCurve(start, full) => fan_update(|f| {
            f.start_c = start;
            f.full_c = full;
        }),
        Command::FanSet(setting, v) => {
            let as_u8 = v.clamp(0.0, 255.0).round() as u8;
            fan_update(|f| match setting {
                FanSetting::Start => f.start_c = v,
                FanSetting::Full => f.full_c = v,
                FanSetting::Hysteresis => f.hysteresis_c = v,
                FanSetting::MinDuty => f.min_duty = as_u8,
                FanSetting::FailsafeDuty => f.failsafe_duty = as_u8,
                FanSetting::WarnMargin => f.warn_margin_c = v,
                FanSetting::OffDelay => f.off_delay_s = v.clamp(0.0, 1e6) as u32,
                FanSetting::Kick => f.kick_ms = v.clamp(0.0, 1e6) as u32,
                FanSetting::PulsesPerRev => f.pulses_per_rev = as_u8,
            })
        }
        Command::FanStall(on) => fan_update(|f| f.stall_detect = on),
        Command::FanDefaults => fan_update(|f| *f = FanConfig::default()),
        Command::PowerLimit(None) => format!(
            "modules may be enabled for up to {:.1} W each (the board is built for {BOARD_POWER_W:.0} W optics)",
            shared.settings().max_module_power_w
        ),
        Command::PowerLimit(Some(w)) if !POWER_RANGE.contains(&w) => {
            format!("the limit must be {:.1}-{:.1} W", POWER_RANGE.start(), POWER_RANGE.end())
        }
        Command::PowerLimit(Some(w)) => match shared.update_settings(|s| {
            s.max_module_power_w = w;
            Ok(())
        }) {
            Ok(()) => {
                let mut out = format!("module power limit {w:.1} W (applies to modules inserted or reset from now on)");
                if w > BOARD_POWER_W {
                    out.push_str("\nWARNING: above the board's 5 W design: check the 3.3 V supply, fuses and cooling");
                }
                out
            }
            Err(e) => e,
        },
        Command::Wifi => wifi_text(),
        Command::WifiSet { ssid, password } => set_wifi(&ssid, password.as_deref().unwrap_or("")),
        Command::WifiScan => scan(),
        Command::WifiEnable(on) => match shared.update_settings(|s| {
            s.wifi_enabled = on;
            Ok(())
        }) {
            Ok(()) => {
                let _ = shared.wifi_cmd.send(WifiCmd::Reconfigure);
                format!("Wi-Fi {}", if on { "on" } else { "off" })
            }
            Err(e) => e,
        },
        Command::WifiForget => match shared.update_settings(|s| {
            s.wifi_ssid.clear();
            s.wifi_password.clear();
            Ok(())
        }) {
            Ok(()) => {
                let _ = shared.wifi_cmd.send(WifiCmd::Reconfigure);
                "Wi-Fi network forgotten".into()
            }
            Err(e) => e,
        },
        Command::Web => web_text(),
        Command::WebPassword(Some(pw)) => set_web_password(&pw),
        Command::WebPassword(None) => String::new(), // handled by the line editor
        Command::WebReset => match shared.set_password(None, None, None, uptime_ms()) {
            Ok(_) => {
                log::warn!("console: web password removed");
                "web password removed: the web console is locked until 'web passwd' sets a new one".into()
            }
            Err(e) => e,
        },
        Command::WebLogoutAll => {
            shared.end_all_sessions();
            "every web session ended".into()
        }
        Command::Log(level) => {
            let filter = match level.as_str() {
                "off" | "none" => log::LevelFilter::Off,
                "error" => log::LevelFilter::Error,
                "warn" | "warning" => log::LevelFilter::Warn,
                "info" => log::LevelFilter::Info,
                "debug" => log::LevelFilter::Debug,
                _ => return "log levels: off, error, warn, info, debug".into(),
            };
            system::set_log_level(filter);
            crate::idf::i2c::quiet_driver_logs();
            format!("log level {level}")
        }
        Command::Reboot => {
            log::warn!("console: reboot");
            thread::sleep(Duration::from_millis(100));
            system::restart();
        }
        Command::FactoryReset => {
            // the whole NVS partition: the settings, and any Wi-Fi
            // credentials an older firmware let the driver store
            log::warn!("console: factory reset, erasing the settings and rebooting");
            thread::sleep(Duration::from_millis(100));
            if let Err(e) = system::erase_nvs() {
                log::error!("factory reset: erase failed ({e})");
            }
            system::restart();
        }
    }
}

fn run(port: SerialPort) {
    let mut console = Console { port, line: Vec::with_capacity(LINE_MAX), pending: Pending::None, escape: 0, last_cr: false };
    console.println(&format!(
        "\nQSFP Booster {} console: type 'help' for the commands, 'status' for an overview",
        env!("CARGO_PKG_VERSION")
    ));
    console.prompt();
    let mut buf = [0u8; 64];
    loop {
        let n = port.read(&mut buf, 100);
        for &b in &buf[..n] {
            console.feed(b);
        }
    }
}

pub fn start() {
    if let Err(e) = serial::install_uart(1024) {
        log::warn!("console: UART driver ({e}); UART input unavailable");
    } else if let Err(e) = thread::Builder::new().name("console-uart".into()).stack_size(10 * 1024).spawn(|| run(SerialPort::Uart0)) {
        log::error!("console: {e}");
    }
    #[cfg(not(feature = "qemu"))]
    match serial::install_usb_jtag() {
        Ok(()) => {
            if let Err(e) =
                thread::Builder::new().name("console-usb".into()).stack_size(10 * 1024).spawn(|| run(SerialPort::UsbJtag))
            {
                log::error!("console: {e}");
            }
        }
        Err(e) => log::warn!("console: USB-Serial-JTAG driver ({e}); USB console input unavailable"),
    }
}
