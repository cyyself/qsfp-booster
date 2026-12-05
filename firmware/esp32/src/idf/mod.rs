//! The firmware's only `unsafe` code: thin wrappers over the ESP-IDF C APIs
//! (GPIO, the I2C master, the console UART and USB-Serial-JTAG drivers, the
//! tachometer's pulse counter, system information). The rest of the
//! firmware is safe Rust (`#![deny(unsafe_code)]` in main.rs).

pub mod gpio;
pub mod i2c;
pub mod ota;
pub mod serial;
pub mod system;
pub mod tach;
