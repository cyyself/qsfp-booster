# QSFP Booster firmware

Rust firmware for the board's plug-in ESP32-S3 (ESP-IDF 6.1, `esp-idf-svc`):

- **Module monitoring** on all four ports: presence, identity, live monitors (temperature, supply,
  per-lane Rx/Tx power and bias, LOS/fault flags), alarm and warning thresholds, and the CDRs: whether
  the module has a Tx / Rx CDR, can bypass it and flags loss of lock (SFF-8636 bytes 129 and 194,
  CMIS page 01h), and per lane whether each one is bypassed, locked or lost lock since the last
  read (SFF-8636 bytes 98 and 5, CMIS page 11h). SFF-8636 (QSFP+/QSFP28) is decoded in full; CMIS
  modules get identity, temperature, supply, module state, lane monitors, CDRs and thresholds.
- **Power policy:** a module within the power limit (5 W by default, the board's design) gets its
  high power class enabled when it has one (classes 5-8, SFF-8636 byte 93); a module that needs more,
  whatever its class, is held in low power (SFF-8636 Power_override + Power_set, CMIS
  LowPwrRequestSW), and the status shows whether the module confirmed it.
- **Smart fan control** from the hottest module, with a hard override near each module's own
  temperature warning threshold and a failsafe for unreadable modules (both also in manual mode),
  kick-start, stall detection, full speed from boot until the controller runs, and a task watchdog.
- **Serial console** on both USB ports of the dev board (UART0 and the native USB port).
- **Web interface** over Wi-Fi, behind a password that is set and reset from the serial console, with
  firmware updates over HTTP.
- **Port LEDs:** off = empty, on = working, slow blink = starting up or a warning (no light, low Rx
  power, a warning flag), fast blink = error, alarm, or power limited.

> **Status:** compiled, unit-tested on the host, run in QEMU (console, settings, web interface,
> firmware update), and reviewed independently (gpt-6.2-astra, all firmware findings addressed). It has
> not run on a real board yet: see [the first-board checklist](#first-board-checklist).

## Layout

| Path | What it is |
|---|---|
| `core/` | `qsfp-core`: the hardware-independent logic, tested on the host: SFF-8636/CMIS decoding, the port state machine (against a simulated module), fan control, password hashing and sessions, the console's command language, text reports |
| `esp32/` | The ESP32-S3 application: pin map, I2C, fan PWM/tachometer, LEDs, settings in NVS, Wi-Fi, web server, consoles |
| `esp32/web/index.html` | The web page (one file, no external assets, built into the firmware) |
| `esp32/qemu/` | The QEMU build of the same sources (Ethernet instead of Wi-Fi), for testing |

## Building

Same toolchain as other ESP32-S3 Rust projects with ESP-IDF 6.1: ESP-IDF **v6.1** in `~/esp-idf-v6.1`
(`QSFP_IDF_PATH` names another checkout) and the Xtensa Rust toolchain from
[espup](https://github.com/esp-rs/espup).

```sh
cd firmware/esp32
. ./env.sh                  # ESP-IDF's environment, LIBCLANG_PATH, the partition table
cargo build --release
./flash.sh                  # images: target/xtensa-esp32s3-espidf/release/qsfp-booster-fw.bin (web update),
                            #   flash.bin (the whole 8 MB, for QEMU: writing it erases the settings)
./flash.sh /dev/ttyUSB0     # ... and flash them (keeps the settings)
```

Flash through either USB port of the dev board. `flash.sh` writes the bootloader, the partition table,
a blank `otadata` (so the first app slot boots even after a web update chose the other one) and the app.
To start from factory settings, also run `python -m esptool --chip esp32s3 erase-flash` once before.

The release profile uses fat LTO and is the tested build; debug builds (`cargo build`) compile too.

**Partition table** (`esp32/partitions.csv`, 8 MB flash): `nvs` 20 KB (settings, Wi-Fi calibration),
`otadata` 8 KB, and two app slots of 4032 KB each for updates over HTTP (the app is about 1.4 MB). There
is no `phy_init` partition: the PHY init data is built into the app.

## First set-up

Connect a terminal to either USB port (115200 baud, e.g. `python -m serial.tools.miniterm /dev/ttyUSB0
115200` or `/dev/ttyACM0` for the native port) and type:

```text
> wifi set "My Network" my-wifi-password      (or: wifi set "My Network" and type the password hidden)
> web passwd                                  (asks twice, hidden)
> status
```

The log shows the address once Wi-Fi is up: `Wi-Fi: connected to 'My Network', web interface at
http://192.168.1.50/`. The board's DHCP host name is `qsfp-booster`.

Until a web password is set, the web interface is locked: it only tells you to set one on the console.

## Serial console

Both ports carry the log; commands work on either, and the answer goes to the port the command came
from. Backspace, Ctrl-U (erase line) and Ctrl-C (cancel) work; passwords typed at a prompt are hidden.
`help` lists everything. Ports are `DAC1`, `DAC2`, `OPT1`, `OPT2` or `1`-`4`.

| Command | |
|---|---|
| `status` | all ports, the fan, Wi-Fi and the web console at a glance |
| `port <port>` | identity, monitors per lane, flags, thresholds, power class |
| `port <port> reset` / `identify` | pulse ResetL and start the module again / blink its LED for 10 s |
| `dump <port> [page]` | hex dump of the lower page (as of the last poll: latched flags are read once) and an upper page (hex page number) |
| `power [<W>]` | the most a module may draw (default 5 W; 1.5-8 W): within it, high power classes are enabled; above it, a module is held in low power |
| `fan`, `fan auto`, `fan <0-100>`, `fan off` | fan status and settings; automatic, or a fixed duty |
| `fan curve <start> <full>` | fan starts at `<start>` °C (minimum duty), full speed at `<full>` °C |
| `fan start\|full\|hyst\|margin <°C>`, `fan min\|failsafe <%>`, `fan delay <s>`, `fan kick <ms>`, `fan ppr <n>`, `fan stall on\|off`, `fan defaults` | the other fan settings |
| `wifi`, `wifi set <ssid> [<password>]`, `wifi scan`, `wifi on\|off`, `wifi forget` | Wi-Fi |
| `web` | web address, whether a password is set, sessions |
| `web passwd [<password>]` | set or **reset** the web password (no argument: asks, hidden); ends every web session |
| `web reset` | remove the web password: the web interface is locked until a new one is set |
| `web logout` | end every web session |
| `info`, `log <level>`, `reboot`, `factory-reset` | firmware, memory, least free stack of the tasks; log level; restart; erase the whole NVS partition (settings, Wi-Fi) |

## Web interface

`http://<board address>/`, after logging in:

- **Ports:** one card per port with the module's identity, power class and whether its high power
  class is enabled, temperature and supply, and a lane table (Rx/Tx power in dBm, bias, flags). Values
  are coloured against the module's own warning (amber) and alarm (red) thresholds. *Identify* blinks
  the port LED; *Reset module* pulses ResetL.
- **Fan:** duty, speed, the hottest module, why the fan runs as it does, and the curve with the current
  operating point. Switch auto/manual, set the manual duty, and edit the curve and protection settings.
- **System:** firmware, uptime, memory, Wi-Fi, password change, firmware update (upload
  `qsfp-booster-fw.bin`), reboot.

Security: the password is stored as PBKDF2-HMAC-SHA256 (10 000 iterations, random salt). A login gives a
random 128-bit session token in an `HttpOnly; SameSite=Strict` cookie (sessions end after 8 h idle or
7 days, and at reboot). Requests that change something (logout included) must also carry
`X-Requested-With: qsfp-booster`, which a cross-site form cannot send. After 3 failed logins, each
further failure doubles the wait (up to 5 minutes). Changing the password from the web needs the current
one; the serial console can always set a new one (`web passwd`) or lock the web interface (`web reset`),
so physical access is the recovery path. Every password change ends every session, and a login that was
being checked while the password changed gets no session. The interface is plain HTTP and updates are
not signed: use it on a trusted (management) network.

### Firmware update over HTTP

Upload `target/xtensa-esp32s3-espidf/release/qsfp-booster-fw.bin` (the `.bin` from `./flash.sh`, not
the ELF) on the System card. Its header is checked first (an ESP32-S3 application image), before
anything is erased; then it is written to the app slot that is not running (erasing only what it
needs), verified by ESP-IDF, and boots next. Settings are kept.

The new firmware confirms itself only once fan control has run a few cycles and the web server is up
(so the next update can be made). If that has not happened within a minute, it rolls back to the
previous firmware; if it hangs, the task watchdog restarts it, and the bootloader rolls back
(`CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`).

## Fan control

In auto mode the fan follows the **hottest module that reports a temperature** (passive DAC cables
have none). Defaults in brackets; all are settings.

1. **Off** with no module reporting a temperature, and while the hottest module is below
   `start - hyst` (37 °C). Once running, it keeps running at the minimum duty until the temperature has
   stayed below that point for `delay` (60 s). Between 37 and 40 °C it keeps its state (hysteresis).
2. **Curve:** from `start` (40 °C) at `min` duty (25 %) rising linearly to 100 % at `full` (60 °C).
3. **Hot:** full speed at once when a module comes within `margin` (3 °C) of **its own** high
   temperature warning threshold (SFF-8636 page 03h / CMIS page 02h), or flags a high temperature itself.
4. **Failsafe:** at least `failsafe` duty (70 %) while a module that may heat up cannot be read: an
   optic still starting up after 3 s, one in error, one whose last temperature is older than 3 s, one
   whose data is not ready, and a module above 1.5 W without a thermometer.
5. **Smoothing:** the temperature is filtered (fast when rising, slow when falling), and the duty rises
   at most 10 %/s and falls at most 2 %/s, so the fan does not hunt.
6. **Kick-start:** each start runs at full speed for `kick` (1500 ms).
7. **Stall detection:** a fan driven at least at the minimum duty whose tachometer reads 0 rpm for 5 s
   is reported (console log, web) and kicked again every 15 s. `ppr` is the tachometer's pulses per
   revolution (2).

Manual mode runs a fixed duty (0 = off), but **3 and 4 still apply**: a module near its warning runs
the fan at full speed, an unreadable one at least at the failsafe duty. Without 12 V (the module rail is
off) the fan is off and the ports show "no power".

Failure modes: from boot until the controller runs, the fan runs at full speed (so a board that fails
to start, or restarts in a loop, still cools). The monitor task feeds the task watchdog: if it ever
stops, the chip restarts (10 s). Should the PWM fail (at start-up or later), the PWM pin is held low and
the fan runs at full speed whenever it is on; that, a missing tachometer or a missing power switch is
shown as a fan fault on the console and the web page.

Hardware notes: the fan's 12 V is switched by Q6/Q2 (IO46), so "off" really is off. The PWM (IO45, 25 kHz)
drives the open-drain MOSFET Q3, which inverts it; the firmware accounts for that. R46 holds the fan off
while the ESP32 is in reset or being flashed (see the checklist).

## How the board is driven

- **I2C:** each port has its own SDA/SCL pair, and the ESP32-S3 has two I2C controllers. The monitor task
  opens the `i2c_master` driver on one port's pins, talks to that module at 100 kHz (reads in aligned
  32-byte blocks) and closes it again, one port after the other, once a second.
- **Page selects** are read back until they show the page, for up to 12 ms (CMIS allows a 10 ms page
  change); CMIS banked pages (11h) are selected with bank 0 in the same write.
- **Module start-up:** 500 ms after insertion (or reset) the port reads the module, waits for
  SFF-8636 Data_Not_Ready to clear (up to 10 s; a module still not ready then is shown without a
  temperature, and the fan treats it as unknown), reads the identity (page 00h) and thresholds, applies
  the power policy, and then reads the monitors every second. The monitors of the first poll come from
  the same read as the identity (latched flags are read once).
- **Errors:** a module that does not answer within 10 s, or for 3 polls in a row (an I2C bus that cannot
  be opened counts the same), is shown as an error and retried every 5 s; when it answers again it is
  identified from scratch (it may have been reset or swapped). The power policy is checked against the
  module's control byte (SFF-8636) or state (CMIS) at every poll, so a module that resets itself gets it
  applied again.
- **Temperatures:** SFF-8636 byte 220 (from revision 2.8) and CMIS page 01h byte 159 tell whether a
  module has a thermometer; one without it never reads as 0 °C.
- **No 12 V:** with the module rail off every pulled-up line reads low; the firmware recognises that
  from the SCL lines (high whenever the rail is up) instead of reporting four phantom modules. This is
  not a voltage measurement: it shows that the 3.3 V rail is up, not that each port's fuse conducts (a
  module behind a tripped fuse shows as "does not answer").
- **Tasks:** the monitor (ports, fan) and the LED task run on core 1 at a higher priority than the
  consoles and the web server; Wi-Fi runs on core 0. Fan control keeps its pace whatever the network
  does; settings writes to flash never hold up its settings reads.
- **Settings** are validated when loaded (out-of-range values fall back to their defaults). The Wi-Fi
  driver runs without NVS: it never loads a configuration an earlier firmware left in flash (such as an
  access point) and never stores one, so the firmware's settings are the one stored copy of the
  credentials, and the driver always runs as a station.
- **Wi-Fi scans** (`wifi scan` and the scan before each connection) listen 550-600 ms on each channel,
  and 1.1 s on channels 12 and 13, which the driver only listens on until an access point tells it the
  country: about 9 s in all. Some access points beacon only every 0.5-1 s and ignore broadcast probe
  requests; with the driver's defaults (120 ms, 360 ms on 12 and 13) the board missed them, reported
  "network not found", or joined a distant mesh node of the same network instead of the nearest one. A failed connection reports the
  driver's reason (not found, no answer, wrong password, ...) with the access point's signal.

## Testing

```sh
cd firmware/core && cargo test            # host (51 tests): memory maps, port state machine, fan, auth, console
cd firmware/esp32 && . ./env.sh && ./qemu.sh
```

`qemu.sh` builds `esp32/qemu/` (the same sources with the `qemu` feature: Ethernet on QEMU's NIC
instead of Wi-Fi, no native USB console) and runs it in Espressif's QEMU (`python
~/esp-idf-v6.1/tools/idf_tools.py install qemu-xtensa`) with the console on stdio and the web interface
on <http://127.0.0.1:8080/>. QEMU has no module hardware, so the ports show "no power". These were run
in QEMU: start-up, every console command, settings surviving a reboot, factory reset, the whole web API
(login, throttling, CSRF guard, status, fan settings, port actions, password change, `web reset` from the
console) and a firmware update over HTTP that boots the second slot and confirms itself after its
start-up check.

QEMU notes: QEMU hangs in ESP-IDF 6.1's USB-Serial-JTAG connection monitor (the QEMU build leaves the
native USB console out) and in the ADC calibration that unused esp-idf-hal code pulls in without LTO
(the QEMU build uses fat LTO, as the board build does). esp-idf-svc's QEMU Ethernet driver needs a DP83848
PHY driver that ESP-IDF 6 no longer ships: `esp32/qemu/components/espressif__dp83848` maps it to the
generic PHY driver.

## First-board checklist

Things only the hardware can show (some from the independent review):

1. **Fan:** `fan 30`, `fan 100`, `fan off`: the fan follows (PWM polarity through Q3), `fan` shows a
   plausible rpm (tachometer, `ppr`), and the fan really stops with `off`. Find the lowest duty at which
   the fan keeps turning and set `fan min` at or above it (stall detection starts there).
2. **Modules:** `status`, `port <port>` and `dump <port>` with a passive DAC, a class 4 optic and a class
   5-7 optic: identity, temperature, Rx/Tx power, and "high power class enabled".
3. **I2C timing:** scope SDA/SCL of one port during a read. The modules' specifications ask for 20 us of
   bus free time between a STOP and the next START; the firmware uses ESP-IDF's combined write-read
   (repeated START, no STOP) at 100 kHz.
4. **USB only (no 12 V):** `status` shows "no power" on every port and the module rail stays at 0 V.
   The ESP32-S3 datasheet notes a short high glitch on GPIO18 (DAC1 SCL) at power-up: check what it does
   to the unpowered rail.
5. **12 V removal and a tripped port fuse:** the port shows an error ("does not answer ... tripped port
   fuse?") and the fan goes to the failsafe duty.
6. **Cooling during service:** R46 keeps the fan off while the ESP32 is held in reset or being flashed,
   while the modules stay powered. Remove 5 W optics (or cool them otherwise) for long flashing sessions;
   a board revision could default the fan on, or interlock module power with cooling.
7. **Memory:** after a while with all ports populated, Wi-Fi up and the web page open, `info` shows the
   lowest free heap and each task's least free stack.

## Known limitations

- Not yet run on the board (see the checklist above).
- CMIS support covers monitoring and the power policy only (no data path or application control); CMIS
  lane flags and monitors are read from page 11h bank 0 (lanes 1-4). A CMIS module above the power
  limit is asked into low power; the status shows "not confirmed" until it reports LowPwr.
- Modules with Tx disable or rate select controls are monitored, not configured (LPMode and ModSelL are
  tied low on the board, so the power policy can only act after a module has powered up).
- The power limit is per module; the board's supported configuration (two 5 W optics plus two passive
  DAC cables, 10.5 W) is not enforced as a total.
- The web interface is plain HTTP and firmware updates are not signed (ESP-IDF's secure boot / signed
  app images would add that, with a signing key to manage).
