# High-speed link test

Bit-error tests of the board's lanes with an FPGA, at the 100G lane rate (25.78125 Gb/s) and the
40G lane rate (10.3125 Gb/s), with optical modules and with DAC cables only.

![2D eye scans at 25.78125 Gb/s](../images/ibert-eye-25g.png)

## Summary

- **DAC cables through the board, 25.78125 Gb/s:** all 8 lanes error-free at the FPGA's default
  settings, with wide margin (open eyes, error-free at every TX emphasis setting and down to the
  lowest TX swing). The board's lanes are not the limit.
- **100G optics, 25.78125 Gb/s:** works only with strong TX emphasis from the host (7.84 dB
  post-cursor, 2.24 dB pre-cursor). With no emphasis no lane locked. Even tuned, five of the eight
  lanes had a residual BER of 3.5e-10 to 7e-8, which RS-FEC corrects.
- **40G optics, 10.3125 Gb/s:** all 8 lanes error-free at every setting.
- Lanes and polarity pass straight through the board: TX lane *n* of one host port arrives on RX
  lane *n* of the other, with no lane swapped or inverted.

## Set-up

| Item | Value |
|---|---|
| Tester | Inspur F37X FPGA card (AMD Virtex UltraScale+ XCVU37P), both QSFP28 cages, GTY transceivers |
| Pattern | Vivado 2025.2 IBERT, PRBS31 on all 8 lanes at once, both directions |
| Optical path | F37X QSFP1 → DAC → booster DAC1 → OPT1 module → fibre → OPT2 module → booster DAC2 → DAC → F37X QSFP2 |
| DAC-only path | the same, with the optical modules replaced by DAC cabling (no optics in the path) |
| TX defaults | 950 mV swing, 0 dB post-cursor, 0 dB pre-cursor; RX equaliser DFE (adaptive CTLE + DFE) |

Each link is named *TX lane > RX lane*: `QSFP1_L0>QSFP2_L0` is sent by lane 0 of the F37X's
QSFP1 cage and received on lane 0 of its QSFP2 cage. QSFP1→QSFP2 and QSFP2→QSFP1 cross the
board in opposite directions, so each direction uses a different set of traces.

## Results

BER from PRBS31 runs (`< x` = no errors in the run; x is one error over the bits received):

| Link | 100G optics, 25.78 Gb/s, tuned TX, 60 s | 40G optics, 10.31 Gb/s, defaults, 120 s | DAC only, 25.78 Gb/s, defaults, 60 s |
|---|---|---|---|
| QSFP1_L0>QSFP2_L0 | < 6.5e-13 | < 8.1e-13 | < 6.5e-13 |
| QSFP1_L1>QSFP2_L1 | < 6.5e-13 | < 8.1e-13 | < 6.5e-13 |
| QSFP1_L2>QSFP2_L2 | 4.7e-9 | < 8.1e-13 | < 6.5e-13 |
| QSFP1_L3>QSFP2_L3 | 3.5e-10 | < 8.1e-13 | < 6.5e-13 |
| QSFP2_L0>QSFP1_L0 | 1.4e-9 | < 8.1e-13 | < 6.5e-13 |
| QSFP2_L1>QSFP1_L1 | 2.2e-8 | < 8.1e-13 | < 6.5e-13 |
| QSFP2_L2>QSFP1_L2 | 7.0e-8 | < 8.1e-13 | < 6.5e-13 |
| QSFP2_L3>QSFP1_L3 | < 6.5e-13 | < 8.1e-13 | < 6.5e-13 |

### 100G optics at 25.78125 Gb/s

- At the defaults no lane locked (BER 0.14–0.28, eye closed).
- A TX sweep found the best setting at 950 mV, **7.84 dB post-cursor, 2.24 dB pre-cursor**, DFE.
  More post-cursor (9–12 dB) or pre-cursor (> 3 dB) made every lane worse.
- With RS-FEC (Clause 91, used by 100GBASE-SR4), the residual BERs above are far inside what the FEC
  corrects.

### 40G optics at 10.3125 Gb/s

- A sweep of DFE/LPM × post-cursor 0–7.84 dB × pre-cursor 0–2.24 dB (36 points, 3 s each) gave
  **0 errors on every lane at every point**.
- 120 s at the defaults: 0 errors on all 8 lanes, about 1.24e12 bits each. A second 60 s run: 0 errors.

### DAC cables only at 25.78125 Gb/s

- 60 s at the defaults: 0 errors on all 8 lanes, about 1.55e12 bits each.
- **DFE receiver:** 0 errors on every lane at every TX post-cursor 0–7.84 dB × pre-cursor 0–2.24 dB
  point, and at every TX swing from 1040 mV down to 390 mV (the lowest) with no emphasis.
- **LPM receiver (CTLE only, no DFE):** fails at every TX setting. With no emphasis, three lanes do not
  lock and the rest run at 2e-3 to 3e-2; the best point (7.84 dB post, 2.24 dB pre) still gives 4e-10
  to 1e-5.
- Full tables: [`data/sweep-25g-booster-dac.txt`](data/sweep-25g-booster-dac.txt).

2D statistical eyes at the defaults (dwell BER 1e-7), next to the same receiver in the FPGA's internal
near-end PMA loopback as a best case. Openings are Vivado's eye-scan statistics, in % of the scan range:

| Link | Through the board: horizontal | vertical | Internal loopback: horizontal | vertical |
|---|---|---|---|---|
| QSFP1_L0>QSFP2_L0 | 51.5 % | 40.9 % | 75.8 % (QSFP2_L0) | 72.4 % |
| QSFP1_L1>QSFP2_L1 | 42.4 % | 34.6 % | 75.8 % (QSFP2_L1) | 75.6 % |
| QSFP1_L2>QSFP2_L2 | 42.4 % | 36.2 % | 75.8 % (QSFP2_L2) | 71.7 % |
| QSFP1_L3>QSFP2_L3 | 45.5 % | 32.3 % | 78.8 % (QSFP2_L3) | 70.9 % |
| QSFP2_L0>QSFP1_L0 | 39.4 % | 33.9 % | 72.7 % (QSFP1_L0) | 64.6 % |
| QSFP2_L1>QSFP1_L1 | 45.5 % | 33.1 % | 75.8 % (QSFP1_L1) | 61.4 % |
| QSFP2_L2>QSFP1_L2 | 36.4 % | 34.6 % | 72.7 % (QSFP1_L2) | 62.2 % |
| QSFP2_L3>QSFP1_L3 | 45.5 % | 33.1 % | 72.7 % (QSFP1_L3) | 59.8 % |

Every eye is a clean, symmetric diamond, with no double edges or steps that would point to a strong
reflection, and no lane stands out. The eye is measured inside the receiver after its DFE, so it
shows the margin left after equalisation, not the signal on the wire.

## Why the optics need TX emphasis

Copper weakens fast signals more than slow ones, so each bit smears into the next. Receivers undo this with
two kinds of equaliser:

| | CTLE (continuous-time linear equaliser) | DFE (decision feedback equaliser) |
|---|---|---|
| How it works | an analog amplifier that boosts high frequencies, like a treble knob | subtracts what the bits already received smeared into the current one |
| Boosts noise | yes | no |
| Fixes connector reflections | no | yes, within its range |
| Cost | simple, low power | complex, more power |

With a DAC, the whole path from one FPGA transceiver to the other is passive. The receiver's
adaptive equaliser sees all of it and opens a closed eye on its own, so the defaults work. This is
also how 100GBASE-CR4 is built.

An optical module splits the path at its electrical input. That input (CAUI-4 chip-to-module) expects
an already-open eye after a short host trace, and has only a simple CTLE and a CDR, with no DFE. Here
it sits behind the host's traces, a DAC and the board, so the eye at the module is closed unless the
host pre-compensates with TX emphasis. Bits the module's CDR gets wrong are sent on as clean light;
the far-end receiver cannot repair them. The LPM results above show the same thing from the FPGA
side: on this path a CTLE-only receiver cannot get clean at any TX setting, a DFE receiver can at
every one.

The module→host direction matters less: the module's output driver sends a clean eye, and the host's
DFE handles the loss behind it.

At 10.3125 Gb/s the loss at the Nyquist frequency (5.16 GHz instead of 12.9 GHz) is much lower, so the
eye at the module input stays open without emphasis, which is why the 40G optics needed no tuning.

The signal at the module's input has not been measured, so this explanation is inferred from the tests.

## What this means in use

- The host NIC must drive the optical module with TX emphasis that covers its own traces, the DAC and
  the board. A NIC with copper link training turned off uses fixed TX settings, which may or may not be
  enough. The firmware's `port <port>` shows each lane's Tx CDR state: `LOL` on a lane means the
  module cannot recover what the host sends; try more host TX emphasis or a shorter DAC.
- Use RS-FEC on 100G links.
- Use the shortest DACs you can. A retimer between the DAC port and the module's input would be the proper
  fix in a later board revision.

## Data

| Path | Content |
|---|---|
| [`data/eye-25g-booster-dac/`](data/eye-25g-booster-dac/) | Vivado eye-scan CSVs through the board, one per link |
| [`data/eye-25g-pma-loopback/`](data/eye-25g-pma-loopback/) | the same receivers in internal near-end PMA loopback |
| [`data/sweep-25g-booster-dac.txt`](data/sweep-25g-booster-dac.txt) | TX emphasis × RX equaliser and TX swing sweeps, DAC-only path |
| [`plot_eyes.py`](plot_eyes.py) | draws [`../images/ibert-eye-25g.png`](../images/ibert-eye-25g.png) from the CSVs (`python3 plot_eyes.py`, needs numpy and matplotlib) |
