//! The two serial consoles: UART0 (the dev board's USB-UART port) and the
//! native USB port (USB-Serial-JTAG). Both carry the log; the firmware reads
//! commands from both and answers on the one a command came from.

use core::ptr;

use esp_idf_svc::sys::{self, esp, EspError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "qemu", allow(dead_code))]
pub enum SerialPort {
    Uart0,
    UsbJtag,
}

const UART: sys::uart_port_t = 0;

/// Install the UART0 driver (buffered, blocking input) and route the
/// standard output through it.
pub fn install_uart(rx_buffer: usize) -> Result<(), EspError> {
    let rx = i32::try_from(rx_buffer).unwrap_or(i32::MAX);
    // SAFETY: the console UART's driver, installed once, no event queue.
    unsafe {
        esp!(sys::uart_driver_install(UART, rx, 0, 0, ptr::null_mut(), 0))?;
        sys::uart_vfs_dev_use_driver(UART as i32);
    }
    Ok(())
}

/// Install the USB-Serial-JTAG driver; the log output (secondary console)
/// goes through it from now on. (Not in the QEMU build: linking the driver
/// links its connection monitor, whose start-up hangs in QEMU.)
#[cfg(not(feature = "qemu"))]
pub fn install_usb_jtag() -> Result<(), EspError> {
    let mut cfg = sys::usb_serial_jtag_driver_config_t { tx_buffer_size: 1024, rx_buffer_size: 512 };
    // SAFETY: a valid configuration; installed once.
    unsafe {
        esp!(sys::usb_serial_jtag_driver_install(&mut cfg))?;
        sys::usb_serial_jtag_vfs_use_driver();
    }
    Ok(())
}

impl SerialPort {
    /// Read what arrives within `timeout_ms`: the number of bytes.
    pub fn read(self, buf: &mut [u8], timeout_ms: u32) -> usize {
        let ticks = timeout_ms.max(1);
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        // SAFETY: installed drivers; buf is valid for len bytes.
        let n = unsafe {
            match self {
                SerialPort::Uart0 => sys::uart_read_bytes(UART, buf.as_mut_ptr().cast(), len, ticks),
                #[cfg(not(feature = "qemu"))]
                SerialPort::UsbJtag => sys::usb_serial_jtag_read_bytes(buf.as_mut_ptr().cast(), len, ticks),
                #[cfg(feature = "qemu")]
                SerialPort::UsbJtag => 0,
            }
        };
        usize::try_from(n).unwrap_or(0)
    }

    /// Write `bytes` (to a USB host only when one is connected).
    pub fn write(self, bytes: &[u8]) {
        // SAFETY: installed drivers; bytes is valid for its length.
        unsafe {
            match self {
                SerialPort::Uart0 => {
                    sys::uart_write_bytes(UART, bytes.as_ptr().cast(), bytes.len());
                }
                #[cfg(feature = "qemu")]
                SerialPort::UsbJtag => {}
                #[cfg(not(feature = "qemu"))]
                SerialPort::UsbJtag => {
                    if sys::usb_serial_jtag_is_connected() {
                        sys::usb_serial_jtag_write_bytes(bytes.as_ptr().cast(), bytes.len(), 50);
                    }
                }
            }
        }
    }
}
