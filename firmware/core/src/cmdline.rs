//! The serial console's command language: words separated by spaces, double
//! quotes around a word with spaces (`wifi set "My Network" "pass word"`),
//! backslash escapes inside quotes.

/// The ports in console order (numbers 1-4).
pub const PORT_NAMES: [&str; 4] = ["DAC1", "DAC2", "OPT1", "OPT2"];

/// Split a line into words.
pub fn tokenize(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let Some(&first) = chars.peek() else { break };
        let mut word = String::new();
        if first == '"' {
            chars.next();
            loop {
                match chars.next() {
                    None => return Err("unterminated quote".into()),
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some(c) => word.push(c),
                        None => return Err("unterminated quote".into()),
                    },
                    Some(c) => word.push(c),
                }
            }
            if chars.peek().is_some_and(|c| !c.is_whitespace()) {
                return Err("a quoted word must be followed by a space".into());
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                word.push(c);
                chars.next();
            }
        }
        words.push(word);
    }
    Ok(words)
}

/// A fan setting that takes one number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FanSetting {
    Start,
    Full,
    Hysteresis,
    MinDuty,
    FailsafeDuty,
    WarnMargin,
    OffDelay,
    Kick,
    PulsesPerRev,
}

impl FanSetting {
    fn parse(word: &str) -> Option<FanSetting> {
        Some(match word {
            "start" => FanSetting::Start,
            "full" => FanSetting::Full,
            "hyst" | "hysteresis" => FanSetting::Hysteresis,
            "min" => FanSetting::MinDuty,
            "failsafe" => FanSetting::FailsafeDuty,
            "margin" => FanSetting::WarnMargin,
            "delay" => FanSetting::OffDelay,
            "kick" => FanSetting::Kick,
            "ppr" => FanSetting::PulsesPerRev,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Help,
    Status,
    Info,
    Port(usize),
    PortReset(usize),
    PortIdentify(usize),
    Dump { port: usize, page: u8 },
    Fan,
    FanAuto,
    FanManual(u8),
    FanSet(FanSetting, f64),
    /// Start and full speed temperatures together.
    FanCurve(f64, f64),
    FanStall(bool),
    FanDefaults,
    PowerLimit(Option<f64>),
    Wifi,
    WifiSet { ssid: String, password: Option<String> },
    WifiScan,
    WifiEnable(bool),
    WifiForget,
    Web,
    /// Set the web password (None: ask for it, hidden).
    WebPassword(Option<String>),
    /// Remove the web password: the web console is locked until a new one is set.
    WebReset,
    WebLogoutAll,
    Log(String),
    Reboot,
    FactoryReset,
}

/// A port by name ("opt1") or number (1-4).
pub fn parse_port(word: &str) -> Result<usize, String> {
    if let Ok(n) = word.parse::<usize>() {
        if (1..=PORT_NAMES.len()).contains(&n) {
            return Ok(n - 1);
        }
    }
    PORT_NAMES
        .iter()
        .position(|name| name.eq_ignore_ascii_case(word))
        .ok_or_else(|| format!("unknown port '{word}' (DAC1, DAC2, OPT1, OPT2 or 1-4)"))
}

fn number<T: std::str::FromStr>(word: &str, what: &str) -> Result<T, String> {
    word.parse().map_err(|_| format!("'{word}' is not a valid {what}"))
}

fn usage(text: &str) -> String {
    format!("usage: {text}")
}

/// Parse a console line; None for an empty one.
pub fn parse(line: &str) -> Result<Option<Command>, String> {
    let words = tokenize(line)?;
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    let Some(&first) = w.first() else { return Ok(None) };
    let cmd = match (first.to_ascii_lowercase().as_str(), &w[1..]) {
        ("help" | "?", _) => Command::Help,
        ("status" | "st", []) => Command::Status,
        ("info" | "version", []) => Command::Info,
        ("port", [p]) => Command::Port(parse_port(p)?),
        ("port", [p, "reset"]) => Command::PortReset(parse_port(p)?),
        ("port", [p, "identify" | "id"]) => Command::PortIdentify(parse_port(p)?),
        ("port", _) => return Err(usage("port <DAC1|DAC2|OPT1|OPT2|1-4> [reset|identify]")),
        ("dump", [p]) => Command::Dump { port: parse_port(p)?, page: 0 },
        ("dump", [p, page]) => {
            let page = page.trim_start_matches("0x");
            let page = u8::from_str_radix(page, 16).map_err(|_| "the page is a hex number (00-FF)".to_owned())?;
            Command::Dump { port: parse_port(p)?, page }
        }
        ("dump", _) => return Err(usage("dump <port> [page (hex)]")),
        ("fan", []) => Command::Fan,
        ("fan", ["auto"]) => Command::FanAuto,
        ("fan", ["off"]) => Command::FanManual(0),
        ("fan", ["manual" | "set", d] | [d]) if d.parse::<u8>().is_ok() => {
            let duty: u8 = number(d, "duty")?;
            if duty > 100 {
                return Err("the duty is 0-100 %".into());
            }
            Command::FanManual(duty)
        }
        ("fan", ["curve", start, full]) => Command::FanCurve(number(start, "temperature")?, number(full, "temperature")?),
        ("fan", ["stall", "on"]) => Command::FanStall(true),
        ("fan", ["stall", "off"]) => Command::FanStall(false),
        ("fan", ["defaults"]) => Command::FanDefaults,
        ("fan", [key, value]) if FanSetting::parse(key).is_some() => {
            Command::FanSet(FanSetting::parse(key).unwrap_or(FanSetting::Start), number(value, "number")?)
        }
        ("fan", _) => {
            return Err(usage(
                "fan [auto | off | <0-100> | curve <start C> <full C> | start|full|hyst|margin <C> | \
                 min|failsafe <%> | delay <s> | kick <ms> | ppr <n> | stall on|off | defaults]",
            ))
        }
        ("power", []) => Command::PowerLimit(None),
        ("power", [watts]) => Command::PowerLimit(Some(number(watts, "power")?)),
        ("power", _) => return Err(usage("power [<max W per module>]")),
        ("wifi", []) => Command::Wifi,
        ("wifi", ["set", ssid]) => Command::WifiSet { ssid: (*ssid).to_owned(), password: None },
        ("wifi", ["set", ssid, password]) => {
            Command::WifiSet { ssid: (*ssid).to_owned(), password: Some((*password).to_owned()) }
        }
        ("wifi", ["scan"]) => Command::WifiScan,
        ("wifi", ["on"]) => Command::WifiEnable(true),
        ("wifi", ["off"]) => Command::WifiEnable(false),
        ("wifi", ["forget"]) => Command::WifiForget,
        ("wifi", _) => return Err(usage("wifi [set <ssid> [<password>] | scan | on | off | forget]")),
        ("web", []) => Command::Web,
        ("web", ["passwd" | "password"]) => Command::WebPassword(None),
        ("web", ["passwd" | "password", pw]) => Command::WebPassword(Some((*pw).to_owned())),
        ("web", ["reset"]) => Command::WebReset,
        ("web", ["logout"]) => Command::WebLogoutAll,
        ("web", _) => return Err(usage("web [passwd [<password>] | reset | logout]")),
        ("log", [level]) => Command::Log(level.to_ascii_lowercase()),
        ("log", _) => return Err(usage("log <off|error|warn|info|debug>")),
        ("reboot" | "restart", []) => Command::Reboot,
        ("factory-reset", []) => Command::FactoryReset,
        _ => return Err(format!("unknown command '{line}' (type 'help')")),
    };
    Ok(Some(cmd))
}

pub const HELP: &str = "\
Ports are DAC1, DAC2, OPT1, OPT2 (or 1-4).
  status                     ports, fan, Wi-Fi at a glance
  port <port>                module details: identity, monitors, thresholds
  port <port> reset          pulse the module's ResetL and start it again
  port <port> identify       blink the port LED for 10 s
  dump <port> [page]         hex dump of the lower page and an upper page (hex)
  power [<W>]                show / set the most power a module may be enabled for
  fan                        fan status and settings
  fan auto                   follow the hottest module (default)
  fan <0-100> | fan off      fixed duty in %, or off
  fan curve <start> <full>   start at <start> C (min duty), full speed at <full> C
  fan start|full|hyst|margin <C>   fan min|failsafe <%>   fan delay <s>
  fan kick <ms>  fan ppr <n>  fan stall on|off  fan defaults
  wifi                       Wi-Fi status
  wifi set <ssid> [<pass>]   join a network (quote names with spaces; no password: asks)
  wifi scan | on | off | forget
  web                        web console status
  web passwd [<password>]    set the web password (no argument: asks, hidden)
  web reset                  remove the web password (web console locked)
  web logout                 end every web session
  info                       firmware, chip, memory, uptime
  log <off|error|warn|info|debug>
  reboot | factory-reset";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        assert_eq!(tokenize("  wifi set  net  pw ").unwrap(), vec!["wifi", "set", "net", "pw"]);
        assert_eq!(tokenize(r#"wifi set "My Net" "a \"b\" c""#).unwrap(), vec!["wifi", "set", "My Net", "a \"b\" c"]);
        assert_eq!(tokenize(r#"x """#).unwrap(), vec!["x", ""]);
        assert!(tokenize(r#"wifi set "open"#).is_err());
        assert!(tokenize(r#""a"b"#).is_err());
        assert!(tokenize("").unwrap().is_empty());
    }

    #[test]
    fn ports() {
        assert_eq!(parse_port("opt2"), Ok(3));
        assert_eq!(parse_port("1"), Ok(0));
        assert!(parse_port("5").is_err());
        assert!(parse_port("sfp").is_err());
    }

    #[test]
    fn commands() {
        assert_eq!(parse("").unwrap(), None);
        assert_eq!(parse("status").unwrap(), Some(Command::Status));
        assert_eq!(parse("port OPT1").unwrap(), Some(Command::Port(2)));
        assert_eq!(parse("port 4 reset").unwrap(), Some(Command::PortReset(3)));
        assert_eq!(parse("dump opt1 3").unwrap(), Some(Command::Dump { port: 2, page: 3 }));
        assert_eq!(parse("dump opt1 0x11").unwrap(), Some(Command::Dump { port: 2, page: 0x11 }));
        assert_eq!(parse("fan 40").unwrap(), Some(Command::FanManual(40)));
        assert_eq!(parse("fan manual 40").unwrap(), Some(Command::FanManual(40)));
        assert_eq!(parse("fan off").unwrap(), Some(Command::FanManual(0)));
        assert!(parse("fan 140").is_err());
        assert_eq!(parse("fan curve 35 55").unwrap(), Some(Command::FanCurve(35.0, 55.0)));
        assert_eq!(parse("fan min 30").unwrap(), Some(Command::FanSet(FanSetting::MinDuty, 30.0)));
        assert!(parse("fan bogus 1").is_err());
        assert_eq!(
            parse(r#"wifi set "Home Net" secret123"#).unwrap(),
            Some(Command::WifiSet { ssid: "Home Net".into(), password: Some("secret123".into()) })
        );
        assert_eq!(parse("wifi set open").unwrap(), Some(Command::WifiSet { ssid: "open".into(), password: None }));
        assert_eq!(parse("web passwd").unwrap(), Some(Command::WebPassword(None)));
        assert_eq!(parse("web passwd \"a b c d e\"").unwrap(), Some(Command::WebPassword(Some("a b c d e".into()))));
        assert_eq!(parse("web reset").unwrap(), Some(Command::WebReset));
        assert_eq!(parse("power 4.5").unwrap(), Some(Command::PowerLimit(Some(4.5))));
        assert!(parse("frobnicate").is_err());
    }
}
