# Build environment for the firmware: ESP-IDF 6.1 (its GCC for the C side and
# linking) + the espup Xtensa Rust toolchain (rustc, libclang for bindgen).
# QSFP_IDF_PATH: another ESP-IDF checkout (default ~/esp-idf-v6.1).
. "${QSFP_IDF_PATH:-$HOME/esp-idf-v6.1}/export.sh" > /dev/null
export LIBCLANG_PATH="$(ls -d ~/.rustup/toolchains/esp/xtensa-esp32-elf-clang/esp-*/esp-clang/lib | tail -1)"
# ESP-IDF needs the partition table's absolute path: a generated sdkconfig
# fragment names it
_fw="$(cd "$(dirname "${BASH_SOURCE[0]:-${(%):-%x}}")" && pwd)"
mkdir -p "$_fw/target"
printf 'CONFIG_PARTITION_TABLE_CUSTOM=y\nCONFIG_PARTITION_TABLE_CUSTOM_FILENAME="%s/partitions.csv"\nCONFIG_PARTITION_TABLE_FILENAME="%s/partitions.csv"\n' "$_fw" "$_fw" > "$_fw/target/sdkconfig.partitions"
export ESP_IDF_SDKCONFIG_DEFAULTS="$_fw/sdkconfig.defaults;$_fw/target/sdkconfig.partitions"
unset _fw
