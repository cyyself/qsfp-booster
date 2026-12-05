//! System information and services: time, randomness, memory, restart,
//! Wi-Fi link quality.

use esp_idf_svc::sys;

/// Milliseconds since boot.
pub fn uptime_ms() -> u64 {
    // SAFETY: a plain read of the system timer.
    u64::try_from(unsafe { sys::esp_timer_get_time() } / 1000).unwrap_or(0)
}

/// Random bytes from the hardware RNG (true random with the radio on).
pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    // SAFETY: the buffer is valid for N bytes.
    unsafe { sys::esp_fill_random(out.as_mut_ptr().cast(), N) };
    out
}

pub fn restart() -> ! {
    // SAFETY: restarts the chip; never returns.
    unsafe { sys::esp_restart() }
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Heap {
    pub free: u32,
    pub min_free: u32,
    pub largest_block: u32,
}

pub fn heap() -> Heap {
    // SAFETY: plain reads of the heap statistics.
    unsafe {
        Heap {
            free: sys::esp_get_free_heap_size(),
            min_free: sys::esp_get_minimum_free_heap_size(),
            largest_block: u32::try_from(sys::heap_caps_get_largest_free_block(sys::MALLOC_CAP_8BIT))
                .unwrap_or(u32::MAX),
        }
    }
}

/// The station MAC address.
pub fn sta_mac() -> [u8; 6] {
    let mut mac = [0u8; 6];
    // SAFETY: a 6-byte buffer, as the call needs.
    unsafe { sys::esp_read_mac(mac.as_mut_ptr(), sys::esp_mac_type_t_ESP_MAC_WIFI_STA) };
    mac
}

pub fn fmt_mac(mac: &[u8; 6]) -> String {
    mac.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// The signal of the access point the station is connected to, dBm.
pub fn wifi_rssi() -> Option<i8> {
    let mut info = sys::wifi_ap_record_t::default();
    // SAFETY: a valid out pointer; fails cleanly when not connected.
    (unsafe { sys::esp_wifi_sta_get_ap_info(&mut info) } == sys::ESP_OK).then_some(info.rssi)
}

/// The size of the app slot the next firmware update goes to.
pub fn update_slot_size() -> Option<u64> {
    // SAFETY: a lookup in the partition table; the result points to a static entry.
    let part = unsafe { sys::esp_ota_get_next_update_partition(core::ptr::null()) };
    // SAFETY: a non-null pointer from the call above.
    (!part.is_null()).then(|| u64::from(unsafe { (*part).size }))
}

/// No Wi-Fi modem sleep (the board is mains powered; the web interface
/// answers without delay).
pub fn wifi_power_save_off() {
    // SAFETY: called after Wi-Fi is started.
    unsafe { sys::esp_wifi_set_ps(sys::wifi_ps_type_t_WIFI_PS_NONE) };
}

pub fn reset_reason() -> &'static str {
    // SAFETY: a plain read.
    match unsafe { sys::esp_reset_reason() } {
        sys::esp_reset_reason_t_ESP_RST_POWERON => "power-on",
        sys::esp_reset_reason_t_ESP_RST_EXT => "external pin",
        sys::esp_reset_reason_t_ESP_RST_SW => "software restart",
        sys::esp_reset_reason_t_ESP_RST_PANIC => "panic",
        sys::esp_reset_reason_t_ESP_RST_INT_WDT => "interrupt watchdog",
        sys::esp_reset_reason_t_ESP_RST_TASK_WDT => "task watchdog",
        sys::esp_reset_reason_t_ESP_RST_WDT => "watchdog",
        sys::esp_reset_reason_t_ESP_RST_DEEPSLEEP => "deep sleep",
        sys::esp_reset_reason_t_ESP_RST_BROWNOUT => "brownout",
        sys::esp_reset_reason_t_ESP_RST_USB => "USB",
        _ => "other",
    }
}

/// The ESP-IDF log level of every tag.
pub fn set_log_level(level: log::LevelFilter) {
    let idf = match level {
        log::LevelFilter::Off => sys::esp_log_level_t_ESP_LOG_NONE,
        log::LevelFilter::Error => sys::esp_log_level_t_ESP_LOG_ERROR,
        log::LevelFilter::Warn => sys::esp_log_level_t_ESP_LOG_WARN,
        log::LevelFilter::Info => sys::esp_log_level_t_ESP_LOG_INFO,
        _ => sys::esp_log_level_t_ESP_LOG_DEBUG,
    };
    // SAFETY: a NUL-terminated tag.
    unsafe { sys::esp_log_level_set(c"*".as_ptr(), idf) };
    log::set_max_level(level);
}

/// Put the calling task under the task watchdog (`CONFIG_ESP_TASK_WDT_*`:
/// a task that stops feeding it restarts the chip).
pub fn watchdog_subscribe() -> bool {
    // SAFETY: NULL subscribes the calling task.
    unsafe { sys::esp_task_wdt_add(core::ptr::null_mut()) == sys::ESP_OK }
}

/// Feed the task watchdog for the calling (subscribed) task.
pub fn watchdog_feed() {
    // SAFETY: a plain call for the calling task.
    unsafe { sys::esp_task_wdt_reset() };
}

/// The least free stack the calling task has had, bytes.
pub fn stack_high_water_mark() -> u32 {
    // SAFETY: NULL asks about the calling task.
    unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) }
}

/// Listen `min_ms`..`max_ms` on each channel in every station scan, the
/// connect scan included (the driver's default is at most 120 ms), and
/// `passive_ms` on the channels it may not probe (default 360 ms). A scan
/// that leaves a time 0 gets these. Only once the station is started.
pub fn wifi_scan_time(min_ms: u32, max_ms: u32, passive_ms: u32) -> Result<(), sys::EspError> {
    let mut params = sys::wifi_scan_default_params_t::default();
    // SAFETY: plain struct parameters; called after the Wi-Fi driver is initialised.
    sys::esp!(unsafe { sys::esp_wifi_get_scan_parameters(&mut params) })?;
    params.scan_time.active.min = min_ms;
    params.scan_time.active.max = max_ms;
    params.scan_time.passive = passive_ms;
    // SAFETY: as above.
    sys::esp!(unsafe { sys::esp_wifi_set_scan_parameters(&params) })
}

/// Erase the whole default NVS partition (settings, and anything older
/// firmware or the Wi-Fi driver stored there). Restart right after.
pub fn erase_nvs() -> Result<(), sys::EspError> {
    // SAFETY: erases the default partition (deinitialising it first).
    sys::esp!(unsafe { sys::nvs_flash_erase() })
}
