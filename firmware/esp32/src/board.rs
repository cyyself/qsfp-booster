//! The QSFP Booster's ESP32-S3 pin map (docs/hardware.md "ESP32-S3 I/O map").

use qsfp_core::port::PortKind;

use crate::idf::gpio::Pin;

/// One QSFP port's lines. Every line has a 4.7 kOhm pull-up to the module
/// 3.3 V rail and a 100 Ohm series resistor at the ESP32 socket; ModSelL and
/// LPMode are tied low (module always selected, high power allowed).
pub struct PortPins {
    pub name: &'static str,
    pub kind: PortKind,
    pub sda: Pin,
    pub scl: Pin,
    /// ModPrsL: low = module present.
    pub present_l: Pin,
    /// IntL: low = the module asks for attention.
    pub int_l: Pin,
    /// ResetL: low = module in reset (driven open-drain).
    pub reset_l: Pin,
    /// The port LED (active high, 330 Ohm to the LED).
    pub led: Pin,
}

/// In console order: DAC1, DAC2, OPT1, OPT2 (1-4).
pub const PORTS: [PortPins; 4] = [
    PortPins { name: "DAC1", kind: PortKind::Dac, sda: 3, scl: 18, present_l: 8, int_l: 17, reset_l: 16, led: 21 },
    PortPins { name: "DAC2", kind: PortKind::Dac, sda: 10, scl: 12, present_l: 11, int_l: 13, reset_l: 14, led: 47 },
    PortPins { name: "OPT1", kind: PortKind::Optical, sda: 42, scl: 40, present_l: 41, int_l: 39, reset_l: 38, led: 1 },
    PortPins { name: "OPT2", kind: PortKind::Optical, sda: 4, scl: 6, present_l: 5, int_l: 7, reset_l: 15, led: 2 },
];

// Fan PWM: GPIO45 (taken as `peripherals.pins.gpio45` for the LEDC driver)
// drives the gate of Q3, an open-drain N-MOSFET on the fan's PWM wire, so the
// fan sees the inverse of the pin (pin high = PWM line low).
/// Fan power: high switches the fan's 12 V on (Q2 -> Q6); R46 holds it off
/// during reset.
pub const FAN_ENABLE: Pin = 46;
/// Fan tachometer (open collector, pulled up to 3.3 V by R44).
pub const FAN_TACH: Pin = 9;
/// The fan PWM frequency (Intel 4-wire fan specification).
pub const FAN_PWM_HZ: u32 = 25_000;

/// The dev board's WS2812 RGB LED data input (YD-ESP32-S3, DevKitC-1 v1.0;
/// nothing on this board uses the pin). The firmware does not use the LED,
/// but a WS2812 keeps the last colour it was sent for as long as it has
/// power, so whatever earlier firmware left lit stays lit until it is sent
/// "off".
#[cfg(not(feature = "qemu"))]
pub fn rgb_led_off(pin: impl esp_idf_svc::hal::gpio::OutputPin) -> Result<(), esp_idf_svc::sys::EspError> {
    use esp_idf_svc::hal::rmt::config::{TransmitConfig, TxChannelConfig};
    use esp_idf_svc::hal::rmt::encoder::CopyEncoder;
    use esp_idf_svc::hal::rmt::{PinState, Pulse, PulseTicks, Symbol, TxChannelDriver};
    use esp_idf_svc::hal::units::FromValueType;

    // 0.1 us ticks; a WS2812 "0" bit is 0.4 us high, 0.8 us low
    let config = TxChannelConfig { resolution: 10.MHz().into(), ..Default::default() };
    let mut channel = TxChannelDriver::new(pin, &config)?;
    let zero = Symbol::new(Pulse::new(PinState::High, PulseTicks::new(4)?), Pulse::new(PinState::Low, PulseTicks::new(8)?));
    // then 600 us low: the LED latches the colour (24 zero bits: G, R, B off)
    let latch = Symbol::new(Pulse::new(PinState::Low, PulseTicks::new(3000)?), Pulse::new(PinState::Low, PulseTicks::new(3000)?));
    let mut frame = [zero; 25];
    frame[24] = latch;
    channel.send_and_wait(CopyEncoder::new()?, &frame, &TransmitConfig::default())?;
    drop(channel);
    // keep the data line low (an idle WS2812 input), not floating
    crate::idf::gpio::output(DEV_RGB_LED, false)
}

#[cfg(not(feature = "qemu"))]
const DEV_RGB_LED: Pin = 48;
