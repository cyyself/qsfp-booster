//! The Wi-Fi task: joins the configured network as a station, keeps the
//! connection up (retrying with a growing delay), and runs scans. The
//! console and the web interface talk to it through [`WifiCmd`].

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use esp_idf_svc::eventloop::{EspSubscription, EspSystemEventLoop, System};
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::sys::{self, EspError};
use esp_idf_svc::wifi::config::{ScanConfig, ScanType};
use esp_idf_svc::wifi::{AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi, WifiEvent};
use serde::Serialize;

use crate::idf::system::{fmt_mac, sta_mac, uptime_ms, wifi_power_save_off, wifi_rssi};
use crate::settings::Settings;
use crate::state::{lock, shared};

/// Time on each channel in a scan, ms (about 7 s for all 13). Some access
/// points beacon only every 512 ms and ignore broadcast probe requests: the
/// driver's default (at most 120 ms) misses them, so a connection fails with
/// "not found" or picks a distant access point of the same network.
const SCAN_MIN_MS: u32 = 550;
const SCAN_MAX_MS: u32 = 600;
/// Time on each channel the driver only listens on, ms: 12 and 13 until an
/// access point tells it the country. Its default (360 ms) caught a nearby
/// mesh node on channel 13, beaconing every 0.5-1 s, in about half the scans,
/// so the board joined a distant node on channel 1 instead.
const SCAN_PASSIVE_MS: u32 = 1100;

/// Retry delays after failed connection attempts.
const RETRY_MIN_MS: u64 = 5_000;
const RETRY_MAX_MS: u64 = 120_000;

pub enum WifiCmd {
    /// The settings changed: apply them (reconnect).
    Reconfigure,
    Scan(Sender<Result<Vec<AccessPoint>, String>>),
}

#[derive(Clone, Debug, Serialize)]
pub struct AccessPoint {
    pub ssid: String,
    pub rssi: i8,
    pub channel: u8,
    pub auth: String,
    pub bssid: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WifiState {
    #[default]
    Starting,
    Disabled,
    NotConfigured,
    Connecting,
    Connected,
    /// The last attempt failed; retrying later.
    Retrying,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct WifiStatus {
    pub state: WifiState,
    pub ssid: String,
    pub ip: Option<String>,
    pub gateway: Option<String>,
    pub rssi: Option<i8>,
    pub mac: String,
    pub hostname: String,
    pub last_error: Option<String>,
    pub connected_since_ms: Option<u64>,
}

fn client_config(settings: &Settings) -> Result<Configuration, String> {
    let ssid = settings.wifi_ssid.as_str().try_into().map_err(|_| "the SSID is too long (32 bytes at most)")?;
    let password =
        settings.wifi_password.as_str().try_into().map_err(|_| "the password is too long (64 characters at most)")?;
    Ok(Configuration::Client(ClientConfiguration {
        ssid,
        password,
        auth_method: if settings.wifi_password.is_empty() { AuthMethod::None } else { AuthMethod::WPA2Personal },
        ..Default::default()
    }))
}

/// The driver's last "disconnected" event: bit 24 set, the reason in bits
/// 0-15 and the access point's signal (dBm, i8) in bits 16-23; 0 = none.
static LAST_DISCONNECT: AtomicU32 = AtomicU32::new(0);

/// Why a connection attempt failed, from the driver's disconnect reason.
#[allow(non_upper_case_globals)]
fn disconnect_text(reason: u32, rssi: i8) -> String {
    use sys::*;
    let why = match reason {
        wifi_err_reason_t_WIFI_REASON_NO_AP_FOUND => "network not found (the ESP32 only sees 2.4 GHz networks)",
        wifi_err_reason_t_WIFI_REASON_NO_AP_FOUND_W_COMPATIBLE_SECURITY
        | wifi_err_reason_t_WIFI_REASON_NO_AP_FOUND_IN_AUTHMODE_THRESHOLD => {
            "the network's security does not match (open, or older than WPA2?)"
        }
        wifi_err_reason_t_WIFI_REASON_NO_AP_FOUND_IN_RSSI_THRESHOLD => "the network's signal is too weak",
        wifi_err_reason_t_WIFI_REASON_AUTH_EXPIRE => {
            "the access point did not answer (weak signal, or a MAC address filter?)"
        }
        wifi_err_reason_t_WIFI_REASON_AUTH_FAIL => "authentication refused (wrong password, or a MAC address filter?)",
        wifi_err_reason_t_WIFI_REASON_4WAY_HANDSHAKE_TIMEOUT
        | wifi_err_reason_t_WIFI_REASON_HANDSHAKE_TIMEOUT
        | wifi_err_reason_t_WIFI_REASON_MIC_FAILURE => "wrong password?",
        wifi_err_reason_t_WIFI_REASON_ASSOC_FAIL | wifi_err_reason_t_WIFI_REASON_ASSOC_TOOMANY => {
            "the access point refused the connection"
        }
        wifi_err_reason_t_WIFI_REASON_BEACON_TIMEOUT => "lost the access point's signal",
        _ => "connection failed",
    };
    if rssi == 0 {
        format!("{why} (reason {reason})")
    } else {
        format!("{why} (reason {reason}, signal {rssi} dBm)")
    }
}

/// The board's network name (DHCP host name).
pub fn hostname() -> &'static str {
    std::ffi::CStr::from_bytes_with_nul(sys::CONFIG_LWIP_LOCAL_HOSTNAME)
        .ok()
        .and_then(|c| c.to_str().ok())
        .unwrap_or("qsfp-booster")
}

/// Check new credentials before they are stored.
pub fn validate(ssid: &str, password: &str) -> Result<(), String> {
    if ssid.is_empty() || ssid.len() > 32 {
        return Err("the SSID must have 1-32 bytes".into());
    }
    if !password.is_empty() && !(8..=64).contains(&password.len()) {
        return Err("a WPA password has 8-63 characters (64 hex digits), or none for an open network".into());
    }
    Ok(())
}

pub struct Station {
    wifi: BlockingWifi<EspWifi<'static>>,
    /// Records disconnect reasons in [`LAST_DISCONNECT`].
    _events: EspSubscription<'static, System>,
    started: bool,
    /// The settings the station was configured with (SSID, password).
    applied: Option<(String, String)>,
    next_attempt_ms: u64,
    retry_ms: u64,
}

impl Station {
    fn set_status(&self, f: impl FnOnce(&mut WifiStatus)) {
        f(&mut lock(&shared().wifi));
    }

    fn stop(&mut self) {
        if self.started {
            let _ = self.wifi.disconnect();
            let _ = self.wifi.stop();
            self.started = false;
        }
        self.applied = None;
    }

    fn ensure_started(&mut self) -> Result<(), EspError> {
        if !self.started {
            // station mode only (scans need it); service() sets the network
            if !matches!(self.wifi.get_configuration()?, Configuration::Client(_)) {
                self.wifi.set_configuration(&Configuration::Client(ClientConfiguration::default()))?;
            }
            self.wifi.start()?;
            // for the connect scan too, so it finds the nearest access point
            // (the station must be started first)
            if let Err(e) = crate::idf::system::wifi_scan_time(SCAN_MIN_MS, SCAN_MAX_MS, SCAN_PASSIVE_MS) {
                log::warn!("Wi-Fi: scan time not set ({e})");
            }
            // mains powered: no modem sleep, so the web interface answers at once
            wifi_power_save_off();
            self.started = true;
        }
        Ok(())
    }

    fn scan(&mut self) -> Result<Vec<AccessPoint>, String> {
        self.ensure_started().map_err(|e| e.to_string())?;
        let config = ScanConfig {
            scan_type: ScanType::Active {
                min: Duration::from_millis(SCAN_MIN_MS.into()),
                max: Duration::from_millis(SCAN_MAX_MS.into()),
            },
            ..ScanConfig::new()
        };
        let driver = self.wifi.wifi_mut();
        let mut aps: Vec<AccessPoint> = driver
            .start_scan(&config, true)
            .and_then(|()| driver.get_scan_result())
            .map_err(|e| format!("scan failed ({e})"))?
            .into_iter()
            .map(|ap| AccessPoint {
                ssid: ap.ssid.as_str().to_owned(),
                rssi: ap.signal_strength,
                channel: ap.channel,
                bssid: fmt_mac(&ap.bssid),
                auth: ap.auth_method.map_or("?".to_owned(), |a| format!("{a:?}")),
            })
            .collect();
        aps.sort_by_key(|ap| std::cmp::Reverse(ap.rssi));
        Ok(aps)
    }

    /// Bring the connection to what the settings ask for.
    fn service(&mut self) {
        let s = shared().settings();
        if !s.wifi_enabled || s.wifi_ssid.is_empty() {
            self.stop();
            let state = if s.wifi_enabled { WifiState::NotConfigured } else { WifiState::Disabled };
            self.set_status(|w| {
                w.state = state;
                w.ip = None;
                w.gateway = None;
                w.rssi = None;
                w.connected_since_ms = None;
            });
            return;
        }
        let wanted = (s.wifi_ssid.clone(), s.wifi_password.clone());
        if self.applied.as_ref() != Some(&wanted) {
            if self.started {
                let _ = self.wifi.disconnect();
            }
            let config = match client_config(&s) {
                Ok(c) => c,
                Err(e) => {
                    self.set_status(|w| w.last_error = Some(e));
                    return;
                }
            };
            if let Err(e) = self.wifi.set_configuration(&config).and_then(|()| self.ensure_started()) {
                self.set_status(|w| w.last_error = Some(format!("Wi-Fi start failed ({e})")));
                return;
            }
            self.applied = Some(wanted);
            self.next_attempt_ms = 0;
            self.retry_ms = RETRY_MIN_MS;
            self.set_status(|w| {
                w.ssid = s.wifi_ssid.clone();
                w.state = WifiState::Connecting;
                w.ip = None;
                w.rssi = None;
                w.connected_since_ms = None;
            });
        }
        let connected = self.wifi.is_connected().unwrap_or(false);
        let up = connected && self.wifi.is_up().unwrap_or(false);
        if up {
            let ip = self.wifi.wifi().sta_netif().get_ip_info().ok();
            self.set_status(|w| {
                if w.state != WifiState::Connected {
                    w.connected_since_ms = Some(uptime_ms());
                }
                w.state = WifiState::Connected;
                w.ip = ip.map(|i| i.ip.to_string());
                w.gateway = ip.map(|i| i.subnet.gateway.to_string());
                w.rssi = wifi_rssi();
                w.last_error = None;
            });
            return;
        }
        if uptime_ms() < self.next_attempt_ms {
            return;
        }
        self.set_status(|w| {
            if w.state == WifiState::Connected {
                log::warn!("Wi-Fi: connection to '{}' lost", w.ssid);
            }
            w.state = WifiState::Connecting;
            w.ip = None;
            w.rssi = None;
            w.connected_since_ms = None;
        });
        log::info!("Wi-Fi: connecting to '{}'", s.wifi_ssid);
        let result = (|| {
            if connected {
                let _ = self.wifi.disconnect();
            }
            LAST_DISCONNECT.store(0, Ordering::Relaxed);
            self.wifi.connect()?;
            self.wifi.wait_netif_up()
        })();
        match result {
            Ok(()) => {
                self.retry_ms = RETRY_MIN_MS;
                let ip = self.wifi.wifi().sta_netif().get_ip_info().ok();
                log::info!(
                    "Wi-Fi: connected to '{}', web interface at http://{}/",
                    s.wifi_ssid,
                    ip.map_or("?".to_owned(), |i| i.ip.to_string())
                );
                self.set_status(|w| {
                    w.state = WifiState::Connected;
                    w.ip = ip.map(|i| i.ip.to_string());
                    w.gateway = ip.map(|i| i.subnet.gateway.to_string());
                    w.rssi = wifi_rssi();
                    w.last_error = None;
                    w.connected_since_ms = Some(uptime_ms());
                });
            }
            Err(e) => {
                // read before disconnect(): its own "leaving" event is not the cause
                let last = LAST_DISCONNECT.load(Ordering::Relaxed);
                let _ = self.wifi.disconnect();
                let why = if last != 0 {
                    disconnect_text(last & 0xFFFF, (last >> 16) as u8 as i8)
                } else if e.code() == sys::ESP_ERR_TIMEOUT {
                    "no connection (network not found or wrong password?)".to_owned()
                } else {
                    format!("connection failed ({e})")
                };
                log::warn!("Wi-Fi: {why}; retrying in {} s", self.retry_ms / 1000);
                self.next_attempt_ms = uptime_ms() + self.retry_ms;
                self.retry_ms = (self.retry_ms * 2).min(RETRY_MAX_MS);
                self.set_status(|w| {
                    w.state = WifiState::Retrying;
                    w.last_error = Some(why);
                });
            }
        }
    }
}

impl Station {
    /// Create the Wi-Fi driver (this also brings up the TCP/IP stack). The
    /// driver gets no NVS: it neither loads a configuration some earlier
    /// firmware left there (an access point, say) nor stores one, so the
    /// firmware's settings are the only copy of the credentials.
    pub fn new(modem: Modem<'static>, sysloop: EspSystemEventLoop) -> Result<Station, EspError> {
        let events = sysloop.subscribe::<WifiEvent<'static>, _>(|event| {
            if let WifiEvent::StaDisconnected(d) = event {
                // the station's own leaving (disconnect()) says nothing about the network
                let own = [sys::wifi_err_reason_t_WIFI_REASON_ASSOC_LEAVE, sys::wifi_err_reason_t_WIFI_REASON_STA_LEAVING];
                if own.contains(&u32::from(d.reason())) {
                    return;
                }
                let packed = 1 << 24 | u32::from(d.rssi() as u8) << 16 | u32::from(d.reason());
                LAST_DISCONNECT.store(packed, Ordering::Relaxed);
            }
        })?;
        let wifi = BlockingWifi::wrap(EspWifi::new(modem, sysloop.clone(), None)?, sysloop)?;
        let mut status = lock(&shared().wifi);
        status.mac = fmt_mac(&sta_mac());
        status.hostname = hostname().to_owned();
        Ok(Station { wifi, _events: events, started: false, applied: None, next_attempt_ms: 0, retry_ms: RETRY_MIN_MS })
    }

    /// Run the Wi-Fi task in the calling thread (the main task: it has the
    /// stack Wi-Fi start-up needs).
    pub fn run(mut self, rx: Receiver<WifiCmd>) {
        loop {
            self.service();
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(WifiCmd::Reconfigure) => self.applied = None,
                Ok(WifiCmd::Scan(reply)) => {
                    let _ = reply.send(self.scan());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}
