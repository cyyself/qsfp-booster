//! ESP32-S3 firmware of the QSFP Booster: watches the four QSFP ports
//! (presence, identity, monitors, high power class), drives the fan from the
//! hottest module, and offers a serial console (UART0 and native USB) and a
//! password-protected web interface over Wi-Fi.
//!
//! All `unsafe` code is in [`idf`], the wrappers over the ESP-IDF C APIs.

#![deny(unsafe_code)]
// the QEMU build has Ethernet instead of Wi-Fi
#![cfg_attr(feature = "qemu", allow(dead_code, unused_imports))]

mod board;
mod console;
#[allow(unsafe_code)]
mod idf;
mod monitor;
mod settings;
mod state;
mod web;
mod wifi;

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::nvs::EspDefaultNvsPartition;

/// Something start-up cannot do without: report it and restart.
fn fatal(what: &str, e: impl std::fmt::Display) -> ! {
    log::error!("{what}: {e}; restarting in 10 s");
    thread::sleep(Duration::from_secs(10));
    idf::system::restart();
}

/// A firmware installed over the web confirms itself once the monitor has run
/// a few cycles and the web server is up (so the next update can be made);
/// otherwise it gives up after a minute and the previous firmware boots.
fn confirm_firmware() {
    if !idf::ota::running_is_unconfirmed() {
        return;
    }
    log::warn!("new firmware: it confirms itself once fan control and the web server run");
    let spawned = thread::Builder::new().stack_size(4096).spawn(|| {
        let shared = state::shared();
        let deadline = idf::system::uptime_ms() + 60_000;
        loop {
            let monitor_ok = shared.monitor_cycles.load(std::sync::atomic::Ordering::Relaxed) >= 5;
            let web_ok = shared.web_up.load(std::sync::atomic::Ordering::Relaxed);
            if monitor_ok && web_ok {
                match idf::ota::confirm() {
                    Ok(()) => log::info!("new firmware confirmed"),
                    Err(e) => log::error!("cannot confirm the new firmware ({e})"),
                }
                return;
            }
            if idf::system::uptime_ms() > deadline {
                log::error!(
                    "new firmware failed its start-up check (fan control {}, web server {}): rolling back",
                    if monitor_ok { "ok" } else { "NOT running" },
                    if web_ok { "ok" } else { "NOT running" }
                );
                thread::sleep(Duration::from_millis(200));
                let e = idf::ota::rollback();
                log::error!("rollback failed ({e})");
                return;
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
    if let Err(e) = spawned {
        log::error!("firmware confirmation: {e}");
    }
}

fn main() {
    esp_idf_svc::sys::link_patches();
    // the fan runs at full speed until the controller takes over: a board
    // that fails to start (or restarts in a loop) still cools its modules
    monitor::fan_on_at_boot();
    esp_idf_svc::log::EspLogger::initialize_default();
    log::info!("QSFP Booster firmware {}", env!("CARGO_PKG_VERSION"));

    let peripherals = Peripherals::take().unwrap_or_else(|e| fatal("peripherals", e));
    #[cfg(not(feature = "qemu"))]
    if let Err(e) = board::rgb_led_off(peripherals.pins.gpio48) {
        log::warn!("dev board RGB LED (IO48): could not turn it off ({e})");
    }
    let sysloop = EspSystemEventLoop::take().unwrap_or_else(|e| fatal("event loop", e));
    let nvs = EspDefaultNvsPartition::take().unwrap_or_else(|e| fatal("NVS", e));
    let store = settings::Store::open(nvs.clone()).unwrap_or_else(|e| fatal("settings storage", e));

    let (monitor_tx, monitor_rx) = mpsc::channel();
    let (wifi_tx, wifi_rx) = mpsc::channel();
    state::init(store, monitor_tx, wifi_tx);

    let fan = monitor::FanHw::new(peripherals.ledc.timer0, peripherals.ledc.channel0, peripherals.pins.gpio45)
        .inspect_err(|e| log::error!("fan power switch unavailable ({e}): no fan control"))
        .ok();
    if let Err(e) = monitor::start(fan, monitor_rx) {
        fatal("monitor task", e);
    }
    console::start();
    confirm_firmware();

    if state::shared().password().is_none() {
        log::warn!("no web password set: the web console stays locked until 'web passwd' sets one");
    }
    #[cfg(feature = "qemu")]
    {
        let _ = (peripherals.modem, wifi_rx);
        let _eth = qemu_ethernet(peripherals.mac, sysloop).inspect_err(|e| log::error!("Ethernet: {e}"));
        let _server = start_web();
        loop {
            thread::sleep(Duration::from_secs(3600));
        }
    }
    #[cfg(not(feature = "qemu"))]
    match wifi::Station::new(peripherals.modem, sysloop) {
        Ok(station) => {
            // after the Wi-Fi driver: it brings up the TCP/IP stack
            let _server = start_web();
            station.run(wifi_rx);
        }
        Err(e) => {
            log::error!("Wi-Fi driver failed to start ({e}): no web interface");
            state::lock(&state::shared().wifi).last_error = Some(format!("driver failed ({e})"));
        }
    }
    // without Wi-Fi the console and the monitor keep running
    #[allow(unreachable_code)]
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}

fn start_web() -> Option<esp_idf_svc::http::server::EspHttpServer<'static>> {
    let server = web::start().inspect_err(|e| log::error!("web server failed to start ({e})")).ok();
    state::shared().web_up.store(server.is_some(), std::sync::atomic::Ordering::Relaxed);
    server
}

/// QEMU: Ethernet on QEMU's NIC (DHCP from its user network).
#[cfg(feature = "qemu")]
fn qemu_ethernet(
    mac: esp_idf_svc::hal::mac::MAC<'static>,
    sysloop: EspSystemEventLoop,
) -> Result<esp_idf_svc::eth::BlockingEth<esp_idf_svc::eth::EspEth<'static, esp_idf_svc::eth::OpenEth>>, esp_idf_svc::sys::EspError> {
    use esp_idf_svc::eth::{BlockingEth, EspEth, EthConfiguration, EthDriver};
    let driver = EthDriver::new_openeth(mac, &EthConfiguration::new(), sysloop.clone())?;
    let mut eth = BlockingEth::wrap(EspEth::wrap(driver)?, sysloop)?;
    eth.start()?;
    eth.wait_netif_up()?;
    let ip = eth.eth().netif().get_ip_info()?;
    log::info!("QEMU Ethernet up: http://{}/", ip.ip);
    lock_wifi_ip(ip.ip.to_string());
    Ok(eth)
}

/// QEMU: show the Ethernet address where the console shows the Wi-Fi one.
#[cfg(feature = "qemu")]
fn lock_wifi_ip(ip: String) {
    let mut w = state::lock(&state::shared().wifi);
    w.ip = Some(ip);
    w.ssid = "(QEMU Ethernet)".into();
    w.state = wifi::WifiState::Connected;
}
