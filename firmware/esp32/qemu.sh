#!/bin/sh
# Build the QEMU variant (qemu/Cargo.toml: Ethernet instead of Wi-Fi, no
# native USB console) and run it in Espressif's QEMU with the console on
# stdio and the web interface on http://127.0.0.1:8080/. In the env.sh
# environment.
#   ./qemu.sh               build and run (Ctrl-A X quits)
#   ./qemu.sh --build-only  only build qemu/target/.../flash.bin
# QEMU has no module hardware: every port line reads low, so the board
# reports "no 12 V"; the console, settings, web interface and start-up run.
set -e
cd "$(dirname "$0")"
# built in qemu/ with its own target dir: esp-idf-sys takes the extra
# components from the crate next to the target dir
(cd qemu && ESP_IDF_SDKCONFIG_DEFAULTS="$ESP_IDF_SDKCONFIG_DEFAULTS;$PWD/../sdkconfig.qemu" \
    CARGO_TARGET_DIR="$PWD/target" cargo build --release)
T=qemu/target/xtensa-esp32s3-espidf/release
python -m esptool --chip esp32s3 elf2image --flash-mode dio --flash-size 8MB -o $T/app.bin $T/qsfp-booster-fw > /dev/null
python "$IDF_PATH/components/partition_table/gen_esp32part.py" partitions.csv $T/partitions.bin > /dev/null
python -m esptool --chip esp32s3 merge-bin --pad-to-size 8MB -o $T/flash.bin \
    0x0 $T/bootloader.bin 0x8000 $T/partitions.bin 0x10000 $T/app.bin > /dev/null
[ "$1" = "--build-only" ] && exit 0
QEMU=${QEMU:-$(ls ~/.espressif/tools/qemu-xtensa/*/qemu/bin/qemu-system-xtensa | tail -1)}
cp $T/flash.bin $T/run.bin
head -c 1024 /dev/zero > $T/efuse.bin
exec "$QEMU" -M esp32s3 -m 32M -drive file=$T/run.bin,if=mtd,format=raw \
    -drive file=$T/efuse.bin,if=none,format=raw,id=efuse -global driver=nvram.esp32s3.efuse,property=drive,value=efuse \
    -global driver=timer.esp32s3.timg,property=wdt_disable,value=true -nographic -serial mon:stdio \
    -nic user,model=open_eth,hostfwd=tcp:127.0.0.1:8080-:80
