//! Text reports for the serial console.

use std::fmt::Write;

use crate::fan::{FanConfig, FanMode, FanStatus};
use crate::module::{Level, Limits};
use crate::port::{Led, PortState, PortStatus};
use crate::units::{fmt_dbm, fmt_opt};

fn led_label(led: Led) -> &'static str {
    match led {
        Led::Off => "off",
        Led::On => "on",
        Led::SlowBlink => "slow blink",
        Led::FastBlink => "fast blink",
    }
}

fn flagged(text: String, level: Level) -> String {
    if level == Level::Ok {
        text
    } else {
        format!("{text} ({})", level.label())
    }
}

/// One line per port.
pub fn port_line(p: &PortStatus) -> String {
    let mut line = format!("{:<5} {:<12}", p.name, p.state.label());
    match (&p.identity, p.state) {
        (_, PortState::NoPower | PortState::Empty) => {}
        (Some(id), _) => {
            let _ = write!(line, " {} {} {}", id.kind, id.vendor, id.part_number);
            if let Some(m) = &p.monitors {
                if let Some(t) = m.temperature_c {
                    let _ = write!(line, "  {t:.1} C");
                }
                let rx: Vec<String> =
                    m.lanes.iter().map(|l| l.rx_power_dbm.map_or("-inf".to_owned(), |d| format!("{d:.1}"))).collect();
                if !rx.is_empty() {
                    let _ = write!(line, "  Rx {} dBm", rx.join("/"));
                }
            }
            if id.passive_copper {
                let _ = write!(line, "  passive{}", id.length.as_ref().map(|l| format!(" {l}")).unwrap_or_default());
            }
        }
        (None, _) => {}
    }
    if let Some(e) = &p.error {
        let _ = write!(line, "  ! {e}");
    }
    if p.stale {
        line.push_str("  (stale)");
    }
    line
}

fn limits_line(name: &str, l: &Option<Limits>, decimals: usize, unit: &str) -> Option<String> {
    let l = l.as_ref()?;
    Some(format!(
        "  {name:<12} alarm {:.d$} .. {:.d$}{unit}   warning {:.d$} .. {:.d$}{unit}",
        l.low_alarm,
        l.high_alarm,
        l.low_warn,
        l.high_warn,
        d = decimals
    ))
}

/// Everything known about a port's module.
pub fn port_details(p: &PortStatus) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "{} ({}): {}, LED {}", p.name, if p.kind == crate::port::PortKind::Dac { "DAC side" } else { "optical side" }, p.state.label(), led_label(p.led));
    if let Some(e) = &p.error {
        let _ = writeln!(s, "  error: {e}");
    }
    let Some(id) = &p.identity else {
        if p.present {
            let _ = writeln!(s, "  module present, identity not read yet");
        }
        return s;
    };
    let _ = writeln!(s, "  type        {} ({:?}, rev 0x{:02X}{})", id.kind, id.mem_map, id.revision, if id.paged { "" } else { ", flat memory" });
    let _ = writeln!(s, "  vendor      {} (OUI {})", id.vendor, id.vendor_oui);
    let _ = writeln!(s, "  part        {} rev {}", id.part_number, id.vendor_rev);
    let _ = writeln!(s, "  serial      {}   date {}", id.serial, id.date_code);
    let _ = writeln!(s, "  media       {}", if id.media.is_empty() { "-".to_owned() } else { id.media.join(", ") });
    let _ = writeln!(s, "  technology  {}   connector {}", id.technology, id.connector);
    let mut extra = Vec::new();
    if let Some(wl) = id.wavelength_nm {
        extra.push(format!("{wl:.1} nm"));
    }
    if let Some(len) = &id.length {
        extra.push(len.clone());
    }
    if let Some(r) = id.nominal_rate_gbd {
        extra.push(format!("{r:.2} GBd/lane"));
    }
    if let Some(t) = id.max_case_temp_c {
        extra.push(format!("max case {t} C"));
    }
    if !extra.is_empty() {
        let _ = writeln!(s, "  spec        {}", extra.join(", "));
    }
    if id.tx_cdr.present || id.rx_cdr.present {
        let _ = writeln!(s, "  CDR         Tx {}; Rx {}", id.tx_cdr.describe(), id.rx_cdr.describe());
    }
    if let Some(pw) = &p.power {
        let state = if pw.limited {
            "LIMITED (kept in low power)"
        } else if pw.high_power_needed && pw.high_power_enabled {
            "high power class enabled"
        } else if pw.high_power_needed {
            "high power class NOT enabled"
        } else {
            "no enable needed"
        };
        let _ = writeln!(s, "  power       class {} (max {:.1} W), {state}", pw.class, pw.max_power_w);
    }
    if let Some(m) = &p.monitors {
        if let Some(state) = m.module_state {
            let _ = writeln!(s, "  state       {state}");
        }
        if m.data_not_ready {
            let _ = writeln!(s, "  status      data not ready");
        }
        if m.temperature_c.is_some() || m.vcc_v.is_some() {
            let _ = writeln!(
                s,
                "  monitors    {}   {}{}",
                flagged(fmt_opt(m.temperature_c, 1, " C"), m.temperature_level),
                flagged(fmt_opt(m.vcc_v, 3, " V"), m.vcc_level),
                if p.stale { "   (stale)" } else { "" }
            );
        }
        if !m.lanes.is_empty() {
            let _ = writeln!(s, "  lane  Rx power            Tx power            Tx bias      CDR Tx/Rx    flags");
            for (i, l) in m.lanes.iter().enumerate() {
                let mut flags = Vec::new();
                for (on, name) in [
                    (l.rx_los, "RxLOS"),
                    (l.tx_los, "TxLOS"),
                    (l.tx_fault, "TxFAULT"),
                    (l.tx_disabled, "TxDIS"),
                ] {
                    if on {
                        flags.push(name.to_owned());
                    }
                }
                for (level, name) in [(l.rx_power_level, "Rx"), (l.tx_power_level, "Tx"), (l.tx_bias_level, "bias")] {
                    if level != Level::Ok {
                        flags.push(format!("{name} {}", level.label()));
                    }
                }
                let row = format!(
                    "  {}     {:<19} {:<19} {:<12} {:<12} {}",
                    i + 1,
                    fmt_dbm(l.rx_power_dbm),
                    if l.tx_power_mw.is_some() { fmt_dbm(l.tx_power_dbm) } else { "-".to_owned() },
                    fmt_opt(l.tx_bias_ma, 2, " mA"),
                    format!("{}/{}", l.tx_cdr.label(), l.rx_cdr.label()),
                    flags.join(" ")
                );
                let _ = writeln!(s, "{}", row.trim_end());
            }
        }
    }
    if let Some(t) = &p.thresholds {
        let rows: Vec<String> = [
            limits_line("temperature", &t.temperature_c, 1, " C"),
            limits_line("supply", &t.vcc_v, 3, " V"),
            limits_line("Rx power", &t.rx_power_mw, 4, " mW"),
            limits_line("Tx power", &t.tx_power_mw, 4, " mW"),
            limits_line("Tx bias", &t.tx_bias_ma, 2, " mA"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !rows.is_empty() {
            let _ = writeln!(s, "  thresholds");
            for r in rows {
                let _ = writeln!(s, "{r}");
            }
        }
    }
    if let Some(secs) = p.inserted_s {
        let _ = writeln!(s, "  inserted    {} ago, {} I2C errors, IntL {}", crate::units::fmt_duration(secs), p.i2c_errors, if p.interrupt { "asserted" } else { "clear" });
    }
    s
}

pub fn fan_config_text(c: &FanConfig) -> String {
    format!(
        "  mode {}{}, curve {:.1} C (min {} %) .. {:.1} C (100 %), stops below {:.1} C after {} s\n  \
         full speed within {:.1} C of a module's warning, failsafe {} %, kick {} ms, {} pulses/rev, stall detection {}",
        match c.mode {
            FanMode::Auto => "auto",
            FanMode::Manual => "manual",
        },
        if c.mode == FanMode::Manual { format!(" {} %", c.manual_duty) } else { String::new() },
        c.start_c,
        c.min_duty,
        c.full_c,
        c.start_c - c.hysteresis_c,
        c.off_delay_s,
        c.warn_margin_c,
        c.failsafe_duty,
        c.kick_ms,
        c.pulses_per_rev,
        if c.stall_detect { "on" } else { "off" }
    )
}

pub fn fan_text(f: &FanStatus) -> String {
    let o = &f.output;
    let mut s = format!(
        "fan: {}, duty {} % (target {} %), {} - {}",
        if o.power { "on" } else { "off" },
        o.duty,
        o.target,
        f.rpm.map_or("no tach".to_owned(), |r| format!("{r} rpm")),
        o.reason.label()
    );
    if o.stalled {
        s.push_str("  ! STALLED (0 rpm)");
    }
    if let Some(fault) = &f.fault {
        let _ = write!(s, "\n  ! {fault}");
    }
    if let (Some(port), Some(t)) = (o.hottest_port, o.hottest_c) {
        let name = crate::cmdline::PORT_NAMES.get(port).copied().unwrap_or("?");
        let _ = write!(s, "\n  hottest module {name} {t:.1} C (control {:.1} C)", o.control_c.unwrap_or(t));
    }
    s
}

/// A hex dump of 128 bytes starting at `base`.
pub fn hexdump(base: usize, bytes: &[u8]) -> String {
    let mut s = String::new();
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let _ = write!(s, "{:3}: ", base + row * 16);
        for b in chunk {
            let _ = write!(s, "{b:02x} ");
        }
        s.push(' ');
        for &b in chunk {
            s.push(if (0x20..0x7F).contains(&b) { b as char } else { '.' });
        }
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::tests::SimModule;
    use crate::port::{Port, PortKind, PowerPolicy};

    #[test]
    fn reports_render() {
        let mut sim = SimModule::from_image(&crate::module::tests::lr4_image());
        let mut port = Port::new(2, "OPT1", PortKind::Optical);
        port.sample_presence(true, 0);
        port.sample_presence(true, 100);
        port.poll(&mut sim, 1000, &PowerPolicy::default());
        let status = port.status(5000);
        let line = port_line(&status);
        assert!(line.contains("QSFP28 ACME OPTICS QSFP-100G-LR4"), "{line}");
        assert!(line.contains("41.5 C"), "{line}");
        let details = port_details(&status);
        assert!(details.contains("100GBASE-LR4"), "{details}");
        assert!(details.contains("1310.0 nm"), "{details}");
        assert!(details.contains("temperature  alarm -5.0 .. 75.0 C"), "{details}");
        assert!(details.contains("-3.01 dBm"), "{details}");
        assert!(details.contains("-/-"), "{details}");
        assert!(!details.contains("CDR         Tx"), "{details}");
        let dump = hexdump(0, &sim.lower[..32]);
        assert!(dump.starts_with("  0: 11 07 00"), "{dump}");
        let fan = FanStatus {
            output: crate::fan::FanController::new().step(&FanConfig::default(), 0, &[], None),
            rpm: Some(0),
            fault: None,
            config: FanConfig::default(),
        };
        assert!(fan_text(&fan).starts_with("fan: off"));
        assert!(fan_config_text(&FanConfig::default()).contains("mode auto"));
    }
}
