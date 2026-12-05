#!/bin/sh
# Images and flashing, after `cargo build --release` in the env.sh environment.
#
#   ./flash.sh                  build the images only:
#                                 target/.../qsfp-booster-fw.bin  the app (for web updates)
#                                 target/.../flash.bin            the whole 8 MB flash (QEMU, or esptool at 0x0)
#   ./flash.sh /dev/ttyUSB0     also flash them: bootloader, partition table, a blank otadata
#                               (so slot ota_0 boots, whichever slot a web update chose before)
#                               and the app. Settings (NVS) are kept.
set -e
cd "$(dirname "$0")"
T=target/xtensa-esp32s3-espidf/release
# esptool 5 (ESP-IDF 6) spells the options with dashes, esptool 4 with underscores
if python -c 'import esptool, sys; sys.exit(int(esptool.__version__.split(".")[0]) < 5)'; then
    MODE=--flash-mode SIZE=--flash-size MERGE=merge-bin PAD=--pad-to-size WRITE=write-flash
else
    MODE=--flash_mode SIZE=--flash_size MERGE=merge_bin PAD=--fill-flash-size WRITE=write_flash
fi
python -m esptool --chip esp32s3 elf2image $MODE dio $SIZE 8MB -o $T/qsfp-booster-fw.bin $T/qsfp-booster-fw > /dev/null
python "$IDF_PATH/components/partition_table/gen_esp32part.py" partitions.csv $T/partitions.bin > /dev/null
python -c "open('$T/otadata.bin', 'wb').write(b'\xff' * 0x2000)"
python -m esptool --chip esp32s3 $MERGE $PAD 8MB -o $T/flash.bin \
    0x0 $T/bootloader.bin 0x8000 $T/partitions.bin 0xe000 $T/otadata.bin 0x10000 $T/qsfp-booster-fw.bin > /dev/null
ls -la $T/qsfp-booster-fw.bin $T/flash.bin
if [ -n "$1" ]; then
    python -m esptool --chip esp32s3 -p "$1" -b 921600 $WRITE $MODE dio $SIZE 8MB \
        0x0 $T/bootloader.bin 0x8000 $T/partitions.bin 0xe000 $T/otadata.bin 0x10000 $T/qsfp-booster-fw.bin
fi
