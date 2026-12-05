//! The settings kept in flash: one JSON document in the default NVS
//! partition (namespace "qsfp", key "settings").

use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use esp_idf_svc::sys::EspError;
use qsfp_core::fan::FanConfig;
use serde::{Deserialize, Serialize};

const NAMESPACE: &str = "qsfp";
const KEY: &str = "settings";
/// The largest settings document read back.
const MAX_LEN: usize = 4096;
/// The range of the module power limit, W (the board is built for 5 W).
pub const MIN_MODULE_POWER_W: f64 = 1.5;
pub const MAX_MODULE_POWER_W: f64 = 8.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub wifi_enabled: bool,
    pub wifi_ssid: String,
    pub wifi_password: String,
    /// The web password hash (`auth::PasswordHash::encode`); empty: none set,
    /// the web console is locked.
    pub web_password: String,
    pub fan: FanConfig,
    /// The most power a module's high power class may be enabled for, W.
    pub max_module_power_w: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            wifi_enabled: true,
            wifi_ssid: String::new(),
            wifi_password: String::new(),
            web_password: String::new(),
            fan: FanConfig::default(),
            max_module_power_w: 5.0,
        }
    }
}

pub struct Store(EspNvs<NvsDefault>);

impl Store {
    pub fn open(partition: EspDefaultNvsPartition) -> Result<Store, EspError> {
        Ok(Store(EspNvs::new(partition, NAMESPACE, true)?))
    }

    /// The stored settings, or the defaults (with a warning when they cannot
    /// be read); values out of range are replaced by their defaults.
    pub fn load(&self) -> Settings {
        let mut s = self.load_raw();
        if let Err(e) = s.fan.validate() {
            log::warn!("stored fan settings invalid ({e}): using the defaults");
            s.fan = FanConfig::default();
        }
        if !(MIN_MODULE_POWER_W..=MAX_MODULE_POWER_W).contains(&s.max_module_power_w) {
            log::warn!("stored module power limit {} W invalid: using 5 W", s.max_module_power_w);
            s.max_module_power_w = Settings::default().max_module_power_w;
        }
        s
    }

    fn load_raw(&self) -> Settings {
        let mut buf = vec![0u8; MAX_LEN];
        match self.0.get_blob(KEY, &mut buf) {
            Ok(Some(data)) => serde_json::from_slice(data).unwrap_or_else(|e| {
                log::warn!("stored settings unreadable ({e}): using defaults");
                Settings::default()
            }),
            Ok(None) => Settings::default(),
            Err(e) => {
                log::warn!("settings cannot be read ({e}): using defaults");
                Settings::default()
            }
        }
    }

    pub fn save(&self, settings: &Settings) -> Result<(), String> {
        let json = serde_json::to_vec(settings).map_err(|e| e.to_string())?;
        self.0.set_blob(KEY, &json).map_err(|e| format!("settings not saved ({e})"))
    }
}
