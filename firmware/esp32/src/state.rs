//! The state the tasks share: settings, the latest port and fan snapshots,
//! the Wi-Fi status, web sessions, and the command queues of the monitor and
//! Wi-Fi tasks.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard, OnceLock};

use qsfp_core::auth::{LoginThrottle, PasswordHash, Sessions};
use qsfp_core::fan::FanStatus;
use qsfp_core::port::{Led, PortStatus};

use crate::monitor::MonitorCmd;
use crate::settings::{Settings, Store};
use crate::wifi::{WifiCmd, WifiStatus};

/// The least free stack seen in the tasks that report it, bytes.
#[derive(Default)]
pub struct StackMarks {
    pub monitor: AtomicU32,
    pub console: AtomicU32,
    pub web: AtomicU32,
}

pub struct Shared {
    /// The settings in use: locked only to copy or replace them.
    settings: Mutex<Settings>,
    /// The flash copy; held for the whole of an update (one at a time).
    store: Mutex<Store>,
    pub ports: Mutex<Vec<PortStatus>>,
    pub fan: Mutex<Option<FanStatus>>,
    /// The module 3.3 V rail is up (some SCL line is pulled high).
    pub rail_on: AtomicBool,
    pub wifi: Mutex<WifiStatus>,
    /// Web sessions; also the lock under which the password changes, so a
    /// session is never issued for a password that was just replaced.
    sessions: Mutex<Sessions>,
    /// Counts password changes and resets.
    credential_generation: AtomicU32,
    pub throttle: Mutex<LoginThrottle>,
    /// The LED pattern of each port ([`Led`] as u8).
    pub leds: [AtomicU8; 4],
    /// Blink a port's LED fast until then: uptime ms, wrapping 32 bits (no
    /// 64-bit atomics on the Xtensa core); 0 = not identifying.
    identify_until: [AtomicU32; 4],
    /// Completed monitor cycles (ports polled, fan set).
    pub monitor_cycles: AtomicU32,
    /// The web server is running.
    pub web_up: AtomicBool,
    pub stack: StackMarks,
    pub monitor: Sender<MonitorCmd>,
    pub wifi_cmd: Sender<WifiCmd>,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

/// The shared state (after [`init`]).
pub fn shared() -> &'static Shared {
    SHARED.get().expect("shared state initialised at start-up")
}

pub fn init(store: Store, monitor: Sender<MonitorCmd>, wifi_cmd: Sender<WifiCmd>) -> &'static Shared {
    let settings = store.load();
    let shared = Shared {
        settings: Mutex::new(settings),
        store: Mutex::new(store),
        ports: Mutex::new(Vec::new()),
        fan: Mutex::new(None),
        rail_on: AtomicBool::new(true),
        wifi: Mutex::new(WifiStatus::default()),
        sessions: Mutex::new(Sessions::new()),
        credential_generation: AtomicU32::new(0),
        throttle: Mutex::new(LoginThrottle::default()),
        leds: Default::default(),
        identify_until: Default::default(),
        monitor_cycles: AtomicU32::new(0),
        web_up: AtomicBool::new(false),
        stack: StackMarks::default(),
        monitor,
        wifi_cmd,
    };
    let _ = SHARED.set(shared);
    self::shared()
}

/// Lock a mutex, also after a panic in another task (the data stays usable).
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn led_to_u8(led: Led) -> u8 {
    match led {
        Led::Off => 0,
        Led::On => 1,
        Led::SlowBlink => 2,
        Led::FastBlink => 3,
    }
}

pub fn led_from_u8(v: u8) -> Led {
    match v {
        1 => Led::On,
        2 => Led::SlowBlink,
        3 => Led::FastBlink,
        _ => Led::Off,
    }
}

impl Shared {
    /// A copy of the settings.
    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    /// Change the settings with `f` and store them; nothing changes when `f`
    /// or the store fails. The settings in use are only locked to copy and
    /// replace them: a flash write never holds up a reader (the fan).
    pub fn update_settings(&self, f: impl FnOnce(&mut Settings) -> Result<(), String>) -> Result<(), String> {
        let store = lock(&self.store);
        let mut new = self.settings();
        f(&mut new)?;
        new.fan.validate()?;
        store.save(&new)?;
        *lock(&self.settings) = new;
        Ok(())
    }

    pub fn password(&self) -> Option<PasswordHash> {
        PasswordHash::decode(&lock(&self.settings).web_password)
    }

    /// The current credential generation (see [`Shared::issue_session`]).
    pub fn credential_generation(&self) -> u32 {
        self.credential_generation.load(Ordering::SeqCst)
    }

    /// Replace the web password (None: remove it, the web console is locked)
    /// and end every session; with `keep`, start a new session for the
    /// browser that made the change. `expected`: the generation the caller
    /// checked the old password in (None from the serial console).
    pub fn set_password(
        &self,
        hash: Option<String>,
        expected: Option<u32>,
        keep: Option<[u8; 16]>,
        now: u64,
    ) -> Result<Option<String>, String> {
        let mut sessions = lock(&self.sessions);
        if expected.is_some_and(|g| g != self.credential_generation()) {
            return Err("the password was changed meanwhile".into());
        }
        self.update_settings(|s| {
            s.web_password = hash.unwrap_or_default();
            Ok(())
        })?;
        self.credential_generation.fetch_add(1, Ordering::SeqCst);
        sessions.clear();
        Ok(keep.map(|token| sessions.create(token, now)))
    }

    /// A new session after a login checked in credential generation
    /// `generation`; None if the password changed (or was removed) since.
    pub fn issue_session(&self, generation: u32, token: [u8; 16], now: u64) -> Option<String> {
        let mut sessions = lock(&self.sessions);
        (generation == self.credential_generation() && self.password().is_some()).then(|| sessions.create(token, now))
    }

    /// The session cookie is valid (and now used); never with no password.
    pub fn check_session(&self, cookie: &str, now: u64) -> bool {
        let mut sessions = lock(&self.sessions);
        self.password().is_some() && sessions.check(cookie, now)
    }

    pub fn end_session(&self, cookie: &str) {
        lock(&self.sessions).remove(cookie);
    }

    pub fn end_all_sessions(&self) {
        lock(&self.sessions).clear();
    }

    pub fn session_count(&self) -> usize {
        lock(&self.sessions).count()
    }

    /// Blink the port's LED for 10 s.
    pub fn identify(&self, port: usize, now: u64) {
        if let Some(until) = self.identify_until.get(port) {
            until.store((now as u32).wrapping_add(10_000).max(1), Ordering::Relaxed);
        }
    }

    /// The port's LED is identifying it now (an expired deadline is cleared,
    /// so the 32-bit time never wraps into a false one).
    pub fn identifying(&self, port: usize, now: u64) -> bool {
        let Some(slot) = self.identify_until.get(port) else { return false };
        let until = slot.load(Ordering::Relaxed);
        if until == 0 {
            return false;
        }
        if (until.wrapping_sub(now as u32) as i32) > 0 {
            return true;
        }
        slot.store(0, Ordering::Relaxed);
        false
    }
}
