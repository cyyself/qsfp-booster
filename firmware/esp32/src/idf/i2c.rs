//! The modules' 2-wire interfaces. The board gives each of the four ports
//! its own SDA/SCL pair, and the ESP32-S3 has two I2C controllers: the
//! monitor task opens a session on one port's pins, talks to the module,
//! and closes it again (one port at a time, on I2C0).

use core::ptr;

use esp_idf_svc::sys::{self, esp, EspError};
use qsfp_core::port::{BusError, ModuleBus};

use super::gpio::{self, Pin};

/// The modules' 2-wire address (A0h in 8-bit notation).
const MODULE_ADDRESS: u16 = 0x50;
/// SFF-8636 / CMIS: 100 kHz is what every module supports.
const SCL_HZ: u32 = 100_000;
/// One transaction's timeout.
const TIMEOUT_MS: i32 = 50;
/// The longest read in one transaction: reads stay within these aligned
/// blocks, which never split a multi-byte value.
const CHUNK: usize = 32;

fn bus_error(e: EspError) -> BusError {
    match e.code() {
        sys::ESP_ERR_INVALID_RESPONSE | sys::ESP_ERR_NOT_FOUND => BusError::Nack,
        sys::ESP_ERR_TIMEOUT => BusError::Timeout,
        code => BusError::Other(code),
    }
}

/// An I2C master on one port's pins, with the module as its device; the
/// pins go back to plain inputs when it is dropped.
pub struct I2cSession {
    bus: sys::i2c_master_bus_handle_t,
    dev: sys::i2c_master_dev_handle_t,
    sda: Pin,
    scl: Pin,
}

impl I2cSession {
    pub fn open(sda: Pin, scl: Pin) -> Result<I2cSession, EspError> {
        let mut cfg = sys::i2c_master_bus_config_t {
            i2c_port: 0,
            sda_io_num: sda,
            scl_io_num: scl,
            glitch_ignore_cnt: 7,
            ..Default::default()
        };
        cfg.__bindgen_anon_1.clk_source = sys::soc_periph_i2c_clk_src_t_I2C_CLK_SRC_DEFAULT;
        // the board pulls the lines up to the module rail (4.7 kOhm)
        cfg.flags.set_enable_internal_pullup(0);
        let mut bus: sys::i2c_master_bus_handle_t = ptr::null_mut();
        // SAFETY: a valid configuration and out pointer; the bus is deleted on drop.
        esp!(unsafe { sys::i2c_new_master_bus(&cfg, &mut bus) })?;
        let dev_cfg = sys::i2c_device_config_t {
            dev_addr_length: sys::i2c_addr_bit_len_t_I2C_ADDR_BIT_LEN_7,
            device_address: MODULE_ADDRESS,
            scl_speed_hz: SCL_HZ,
            ..Default::default()
        };
        let mut dev: sys::i2c_master_dev_handle_t = ptr::null_mut();
        // SAFETY: the bus created above; a valid configuration and out pointer.
        if let Err(e) = esp!(unsafe { sys::i2c_master_bus_add_device(bus, &dev_cfg, &mut dev) }) {
            // SAFETY: the bus created above, with no device.
            unsafe { sys::i2c_del_master_bus(bus) };
            release_pins(sda, scl);
            return Err(e);
        }
        Ok(I2cSession { bus, dev, sda, scl })
    }

    fn read_chunk(&mut self, offset: u8, buf: &mut [u8]) -> Result<(), EspError> {
        let reg = [offset];
        // SAFETY: an open device; the buffers are valid for their lengths and
        // in internal RAM (the stack of the monitor task).
        esp!(unsafe {
            sys::i2c_master_transmit_receive(self.dev, reg.as_ptr(), 1, buf.as_mut_ptr(), buf.len(), TIMEOUT_MS)
        })
    }
}

fn release_pins(sda: Pin, scl: Pin) {
    let _ = gpio::input(sda);
    let _ = gpio::input(scl);
}

impl ModuleBus for I2cSession {
    fn read(&mut self, offset: u8, buf: &mut [u8]) -> Result<(), BusError> {
        let mut done = 0;
        while done < buf.len() {
            let at = usize::from(offset) + done;
            let len = (CHUNK - at % CHUNK).min(buf.len() - done);
            let mut chunk = [0u8; CHUNK];
            let at8 = u8::try_from(at).map_err(|_| BusError::Other(sys::ESP_ERR_INVALID_ARG))?;
            // one retry: a module may be busy for a moment
            if self.read_chunk(at8, &mut chunk[..len]).is_err() {
                self.delay_ms(2);
                self.read_chunk(at8, &mut chunk[..len]).map_err(bus_error)?;
            }
            buf[done..done + len].copy_from_slice(&chunk[..len]);
            done += len;
        }
        Ok(())
    }

    fn write(&mut self, offset: u8, data: &[u8]) -> Result<(), BusError> {
        let mut frame = Vec::with_capacity(data.len() + 1);
        frame.push(offset);
        frame.extend_from_slice(data);
        // SAFETY: an open device; the frame is valid for its length.
        esp!(unsafe { sys::i2c_master_transmit(self.dev, frame.as_ptr(), frame.len(), TIMEOUT_MS) }).map_err(bus_error)
    }

    fn delay_ms(&mut self, ms: u32) {
        std::thread::sleep(std::time::Duration::from_millis(u64::from(ms)));
    }
}

impl Drop for I2cSession {
    fn drop(&mut self) {
        // SAFETY: the device and bus created in open, removed once.
        unsafe {
            sys::i2c_master_bus_rm_device(self.dev);
            sys::i2c_del_master_bus(self.bus);
        }
        release_pins(self.sda, self.scl);
    }
}

/// Keep the I2C driver's own error messages out of the console: the monitor
/// reports failures itself, once.
pub fn quiet_driver_logs() {
    // SAFETY: NUL-terminated tag names.
    unsafe {
        sys::esp_log_level_set(c"i2c.master".as_ptr(), sys::esp_log_level_t_ESP_LOG_NONE);
        sys::esp_log_level_set(c"i2c.common".as_ptr(), sys::esp_log_level_t_ESP_LOG_NONE);
    }
}
