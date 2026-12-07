# QSFP Booster

Use high-power 40G/100G optical modules with a NIC that cannot power them.

Connect the NIC to the board with a passive DAC cable and plug the optical module into the other side. The
board powers the module from its own 12 V supply. It has two such ports, and an ESP32-S3 that monitors the
modules and controls the fan.

![PCB top view](docs/images/pcb_top.png)

> **Status:** first prototype. Use at your own risk.

## Web interface

![Web interface](docs/images/web-interface.png)

The ESP32-S3 serves a web page over Wi-Fi that shows each module's status and controls the fan.
[Set-up](firmware/README.md#first-set-up)

## Test results

![25.78 Gb/s eye scans through the board](docs/images/ibert-eye-25g.png)

Eye scans of all eight lanes at 25.78 Gb/s, measured with an AMD Virtex UltraScale+ FPGA. Top: DAC cables through the
board. Bottom: the FPGA's internal loopback, as a best case.

| Path through the board | Speed per lane | Result |
|---|---|---|
| DAC cables only | 25.78 Gb/s (100G) | no errors |
| 40G optics | 10.31 Gb/s (40G) | no errors |
| 100G optics | 25.78 Gb/s (100G) | needs tuning; a few errors remain, so use RS-FEC |

[Full test report](docs/link-test/README.md)

### Why 100G optics need tuning

The DAC and the board blur the fast 100G signal. The host's receiver can repair it, but an optical
module's input is much simpler and usually cannot:

```
host → DAC → board → DAC → host              strong equaliser (CTLE + DFE)    works
host → DAC → board → 100G optical module     weak equaliser (CTLE only)       needs tuning
```

To make 100G optics work, use short DACs (about 0.5 m), raise the NIC's TX emphasis, and turn on RS-FEC at both
ends. [More about this](docs/link-test/README.md#why-the-optics-need-tx-emphasis)

## Using the board

1. **Check the 3.3 V rail before the first use.** With no ESP32 and no modules fitted, apply 12 V and measure across C33. It must read 3.25–3.35 V; a fault there can destroy the modules.
1. **Use a regulated 12 V, 3 A, centre-positive adapter** with short-circuit protection. The board has no reverse-polarity protection.
1. **Stay within the power limits:** passive DACs only, optics up to 5 W each, fan up to 0.6 A. The board does not enforce them.
1. **If the link does not come up,** turn off auto-negotiation, because the NIC thinks it has a copper cable: `ethtool -s <if> autoneg off speed 100000` (or `40000`). Set the same FEC mode on both ends.

Read the full [power-up rules](docs/hardware.md#power-up-and-service-rules) and
[known limitations](docs/hardware.md#known-limitations) first.

## Documentation

| | |
|---|---|
| [Ordering and assembly](docs/ordering.md) | how to order the board from JLCPCB and what to solder by hand |
| [Hardware reference](docs/hardware.md) | specifications, pin map, power-up rules, known limitations |
| [Firmware](firmware/README.md) | building, flashing and using the ESP32-S3 firmware |
| [Link test](docs/link-test/README.md) | bit-error and eye-scan results |
| [Design specification](docs/design-spec.md) | the original design; the hardware reference is the final one |
| [`hardware/qsfp-booster.epro`](hardware/qsfp-booster.epro) | schematic and PCB, for JLCEDA Pro or KiCad 8+ |

## License

[MIT](LICENSE)
