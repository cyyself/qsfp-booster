//! The fan tachometer: a PCNT unit counting the rising edges of its pin
//! (esp-idf-hal's driver, which frees the unit on drop).

use esp_idf_svc::hal::gpio::AnyInputPin;
use esp_idf_svc::hal::pcnt::config::{ChannelConfig, ChannelEdgeAction, GlitchFilterConfig, UnitConfig};
use esp_idf_svc::hal::pcnt::PcntUnitDriver;
use esp_idf_svc::sys::{self, EspError};

use super::gpio::Pin;

pub struct Tach(PcntUnitDriver<'static>);

impl Tach {
    pub fn new(pin: Pin) -> Result<Tach, EspError> {
        let mut unit = PcntUnitDriver::new(&UnitConfig { low_limit: -1, high_limit: 30_000, ..Default::default() })?;
        unit.set_glitch_filter(Some(&GlitchFilterConfig {
            max_glitch: core::time::Duration::from_nanos(1000),
            ..Default::default()
        }))?;
        let pin = u8::try_from(pin).map_err(|_| EspError::from_infallible::<{ sys::ESP_ERR_INVALID_ARG }>())?;
        // SAFETY: the board's tachometer pin, used by this counter only.
        let pin = unsafe { AnyInputPin::steal(pin) };
        unit.add_channel(Some(pin), None::<AnyInputPin>, &ChannelConfig::default())?
            .set_edge_action(ChannelEdgeAction::Increase, ChannelEdgeAction::Hold)?;
        unit.enable()?;
        unit.start()?;
        Ok(Tach(unit))
    }

    /// The pulses since the last call; None if the counter cannot be read
    /// (not a speed of 0).
    pub fn take(&mut self) -> Option<u32> {
        let n = self.0.get_count().ok()?;
        self.0.clear_count().ok()?;
        u32::try_from(n).ok()
    }
}
