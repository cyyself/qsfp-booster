# QEMU only: esp-idf-svc's OpenETH driver asks for the DP83848 PHY driver,
# which ESP-IDF 6 moved to a managed component that is not published for the
# ESP32-S3. QEMU's NIC answers as a standard IEEE 802.3 PHY: the generic
# driver is enough. Named like the managed component so esp-idf-sys binds it.
idf_component_register(SRCS "dp83848_shim.c" INCLUDE_DIRS "include" REQUIRES esp_eth)
