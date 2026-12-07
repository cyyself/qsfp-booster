# Ordering and assembly

## Production files

Production files are attached to each [GitHub release](../../../releases):

| File | What it is |
|---|---|
| `Gerber_qsfp-booster.zip` | Gerber and drill files |
| `BOM_qsfp-booster.xlsx` | Bill of materials with LCSC part numbers (JLCPCB assembly) |
| `CPL_qsfp-booster.xlsx` | Component placement (pick-and-place) file, top side |

## Ordering at JLCPCB

1. Download the production files from the latest release and upload `Gerber_qsfp-booster.zip`.
2. PCB options:
   - **Layers:** 4.
   - **Thickness:** 1.6 mm.
   - **Impedance control:** yes, stack-up **JLC04161H-3313**.
   - **Min via hole size:** **0.3 mm** (the free option).
3. Enable PCB assembly (standard PCBA, top side), then upload `BOM_qsfp-booster.xlsx` and
   `CPL_qsfp-booster.xlsx`.
   In the assembly preview, check the parts by their LCSC number rather than the CPL "Device" name: the LED
   resistors R1, R2, R45, R53 and R54 are **C25104** (330 Ω), the series resistors R3–R17 and R39–R43
   **C25076** (100 Ω), and the output-voltage resistors R51/R52 **C25104** (330 Ω) / **C25118** (47 Ω).
4. Hand-solder the parts that are not in the BOM:

   | Ref | Part | LCSC |
   |---|---|---|
   | J5 | DC-005 barrel jack (XKB DC-005-5A-2.0) | C381116 |
   | J7 | 4-pin fan header (Molex 47053-1000) | C240840 |
   | J6, J8 | 22-pin 2.54 mm female headers for the ESP32-S3 board | — |
   | U1 | ZXDN10 (ZXDN10S1205SAW) 12 V → 3.3 V module, upright, label facing the board edge | salvaged |
   | C32, C33 | 470 µF 25 V radial electrolytic, 8 × 15 mm, 3.5 mm hole pitch (C32 on 12 V, C33 on 3.3 V; mind the polarity). LCSC supplies this part with leads kinked out to 5 mm for tape: straighten them so the can sits flat, or use a straight-lead 3.5 mm-pitch equivalent | C2835696 |
   | J11–J14 | QSFP28 1×1 cages, press-fit (CND-tek QSFP28 2170703-2 1X1H), all four ports | C52677971 |

   Use this cage on every port. Heatsink cages such as TE 1888631-1 have their two rear press-fit
   pins 10.6 mm behind the connector alignment holes, while this board drills them at 12.79 mm, so
   they will not fit. The optical modules are cooled by the fan through the cage's top window; a
   clip-on QSFP heatsink can be added if needed.

To change the design, open `hardware/qsfp-booster.epro` in JLCEDA Pro (File → Open Project) and
regenerate the production files from there (File → Export).

Before plugging anything in, follow the [power-up rules](hardware.md#power-up-and-service-rules).
