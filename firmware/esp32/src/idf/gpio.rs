//! GPIO pins by number: the board's status lines, LEDs and fan switch.

use esp_idf_svc::sys::{self, esp, EspError};

/// A GPIO number.
pub type Pin = i32;

fn config(pin: Pin, mode: sys::gpio_mode_t) -> Result<(), EspError> {
    let cfg = sys::gpio_config_t {
        pin_bit_mask: 1u64 << pin,
        mode,
        pull_up_en: sys::gpio_pullup_t_GPIO_PULLUP_DISABLE,
        pull_down_en: sys::gpio_pulldown_t_GPIO_PULLDOWN_DISABLE,
        intr_type: sys::gpio_int_type_t_GPIO_INTR_DISABLE,
    };
    // SAFETY: a valid, fully initialised configuration of one pin.
    esp!(unsafe { sys::gpio_config(&cfg) })
}

/// A plain input without pulls (the board has the pull-ups, on the module
/// rail: with the rail off the lines read low).
pub fn input(pin: Pin) -> Result<(), EspError> {
    config(pin, sys::gpio_mode_t_GPIO_MODE_INPUT)
}

/// A push-pull output, starting at `high`.
pub fn output(pin: Pin, high: bool) -> Result<(), EspError> {
    set(pin, high);
    config(pin, sys::gpio_mode_t_GPIO_MODE_INPUT_OUTPUT)?;
    set(pin, high);
    Ok(())
}

/// An open-drain output (it never drives high), starting released (`high`)
/// or pulled low.
pub fn open_drain(pin: Pin, high: bool) -> Result<(), EspError> {
    set(pin, high);
    config(pin, sys::gpio_mode_t_GPIO_MODE_INPUT_OUTPUT_OD)?;
    set(pin, high);
    Ok(())
}

pub fn is_high(pin: Pin) -> bool {
    // SAFETY: a plain register read.
    unsafe { sys::gpio_get_level(pin) != 0 }
}

pub fn set(pin: Pin, high: bool) {
    // SAFETY: a plain register write.
    unsafe { sys::gpio_set_level(pin, u32::from(high)) };
}
