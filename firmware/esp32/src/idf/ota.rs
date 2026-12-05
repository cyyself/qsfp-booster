//! Firmware updates: writing an image to the other app slot, and the
//! confirmation (or rollback) of a newly booted image.

use core::ptr;

use esp_idf_svc::sys::{self, esp, EspError};

/// The checks an image gets before anything is erased: the first 48 bytes.
pub const HEADER_LEN: usize = 0x30;

/// Why an image is refused before it is written.
pub fn check_header(head: &[u8]) -> Result<(), &'static str> {
    if head.len() < HEADER_LEN || head[0] != 0xE9 {
        return Err("not an ESP32 app image (use the .bin from flash.sh, not the ELF)");
    }
    // esp_image_header_t: chip_id at offset 12 (little endian)
    let chip = u16::from_le_bytes([head[12], head[13]]);
    if chip != sys::esp_chip_id_t_ESP_CHIP_ID_ESP32S3 {
        return Err("an image for another chip (not ESP32-S3)");
    }
    // the app description follows the image and first segment headers
    let magic = u32::from_le_bytes([head[0x20], head[0x21], head[0x22], head[0x23]]);
    if magic != sys::ESP_APP_DESC_MAGIC_WORD {
        return Err("not an application image (no app description)");
    }
    Ok(())
}

/// An update being written to the next app slot; aborted on drop unless
/// finished.
pub struct OtaWriter {
    handle: sys::esp_ota_handle_t,
    partition: *const sys::esp_partition_t,
    done: bool,
}

impl OtaWriter {
    /// Start an update of `size` bytes: erases only what the image needs.
    pub fn begin(size: usize) -> Result<OtaWriter, EspError> {
        // SAFETY: a lookup in the partition table (a static entry or NULL).
        let partition = unsafe { sys::esp_ota_get_next_update_partition(ptr::null()) };
        if partition.is_null() {
            return Err(EspError::from_infallible::<{ sys::ESP_ERR_NOT_FOUND }>());
        }
        let mut handle: sys::esp_ota_handle_t = 0;
        // SAFETY: a valid partition and out pointer.
        esp!(unsafe { sys::esp_ota_begin(partition, size, &mut handle) })?;
        Ok(OtaWriter { handle, partition, done: false })
    }

    pub fn write(&mut self, data: &[u8]) -> Result<(), EspError> {
        // SAFETY: an open update; data is valid for its length.
        esp!(unsafe { sys::esp_ota_write(self.handle, data.as_ptr().cast(), data.len()) })
    }

    /// Verify the image and make it the one that boots next.
    pub fn finish(mut self) -> Result<(), EspError> {
        self.done = true;
        // SAFETY: an open update, ended once; then its partition.
        unsafe {
            esp!(sys::esp_ota_end(self.handle))?;
            esp!(sys::esp_ota_set_boot_partition(self.partition))
        }
    }
}

impl Drop for OtaWriter {
    fn drop(&mut self) {
        if !self.done {
            // SAFETY: an open update, aborted once.
            unsafe { sys::esp_ota_abort(self.handle) };
        }
    }
}

/// This firmware was just installed and has not confirmed itself yet.
pub fn running_is_unconfirmed() -> bool {
    let mut state: sys::esp_ota_img_states_t = 0;
    // SAFETY: the running partition (static) and a valid out pointer.
    unsafe {
        let running = sys::esp_ota_get_running_partition();
        !running.is_null()
            && sys::esp_ota_get_state_partition(running, &mut state) == sys::ESP_OK
            && state == sys::esp_ota_img_states_t_ESP_OTA_IMG_PENDING_VERIFY
    }
}

/// Keep this firmware.
pub fn confirm() -> Result<(), EspError> {
    // SAFETY: a plain call.
    esp!(unsafe { sys::esp_ota_mark_app_valid_cancel_rollback() })
}

/// Give up on this firmware: back to the previous one (restarts).
pub fn rollback() -> EspError {
    // SAFETY: restarts into the previous app when one is valid.
    let code = unsafe { sys::esp_ota_mark_app_invalid_rollback_and_reboot() };
    EspError::from(code).unwrap_or_else(EspError::from_infallible::<{ sys::ESP_FAIL }>)
}
