//! SFF-8024 code tables: module identifiers, connector types, extended
//! compliance codes, and the transmitter technology of SFF-8636 / CMIS.

/// The name of a module identifier (SFF-8024 table 4-1), byte 0 of the
/// management memory.
pub fn identifier_name(id: u8) -> &'static str {
    match id {
        0x00 => "Unknown",
        0x03 => "SFP/SFP+/SFP28",
        0x0C => "QSFP",
        0x0D => "QSFP+",
        0x0E => "CXP",
        0x11 => "QSFP28",
        0x12 => "CXP2",
        0x17 => "microQSFP",
        0x18 => "QSFP-DD",
        0x19 => "OSFP",
        0x1A => "SFP-DD",
        0x1B => "DSFP",
        0x1E => "QSFP+ (CMIS)",
        0x1F => "SFP-DD (CMIS)",
        0x20 => "SFP+ (CMIS)",
        0x21 => "OSFP-XD",
        _ => "Other",
    }
}

/// The name of a connector type (SFF-8024 table 4-3).
pub fn connector_name(code: u8) -> &'static str {
    match code {
        0x00 => "Unknown",
        0x01 => "SC",
        0x07 => "LC",
        0x08 => "MT-RJ",
        0x09 => "MU",
        0x0B => "Optical pigtail",
        0x0C => "MPO 1x12",
        0x0D => "MPO 2x16",
        0x21 => "Copper pigtail",
        0x22 => "RJ45",
        0x23 => "No separable connector",
        0x24 => "MXC 2x16",
        0x25 => "CS",
        0x26 => "SN",
        0x27 => "MPO 2x12",
        0x28 => "MPO 1x16",
        _ => "Other",
    }
}

/// The name of an extended specification compliance code (SFF-8024 table
/// 4-4), SFF-8636 byte 192 (used when byte 131 bit 7 is set).
pub fn extended_compliance_name(code: u8) -> Option<&'static str> {
    Some(match code {
        0x01 => "100G AOC (BER 5e-5)",
        0x02 => "100GBASE-SR4",
        0x03 => "100GBASE-LR4",
        0x04 => "100GBASE-ER4",
        0x05 => "100GBASE-SR10",
        0x06 => "100G CWDM4",
        0x07 => "100G PSM4",
        0x08 => "100G ACC (BER 5e-5)",
        0x0B => "100GBASE-CR4",
        0x0C => "25GBASE-CR CA-S",
        0x0D => "25GBASE-CR CA-N",
        0x10 => "40GBASE-ER4",
        0x11 => "4x10GBASE-SR",
        0x12 => "40G PSM4",
        0x17 => "100G CLR4",
        0x18 => "100G AOC (BER 1e-12)",
        0x19 => "100G ACC (BER 1e-12)",
        0x1A => "100GE-DWDM2",
        0x1B => "100G 1550nm WDM",
        0x1F => "40G SWDM4",
        0x20 => "100G SWDM4",
        0x21 => "100G PAM4 BiDi",
        0x25 => "100GBASE-DR",
        0x26 => "100G-FR",
        0x27 => "100G-LR",
        0x28 => "100GBASE-SR1",
        0x2A => "100GBASE-FR1",
        0x2B => "100GBASE-LR1",
        0x30 => "Active Copper Cable (BER 1e-6)",
        0x31 => "Active Optical Cable (BER 1e-6)",
        0x32 => "Active Copper Cable (BER 2.6e-4)",
        0x33 => "Active Optical Cable (BER 2.6e-4)",
        0x40 => "50GBASE-CR / 100GBASE-CR2 / 200GBASE-CR4",
        0x41 => "50GBASE-SR / 100GBASE-SR2 / 200GBASE-SR4",
        0x42 => "50GBASE-FR / 200GBASE-DR4",
        0x43 => "200GBASE-FR4",
        0x44 => "200G 1550 nm PSM4",
        0x45 => "50GBASE-LR",
        0x46 => "200GBASE-LR4",
        0x4A => "50GBASE-ER",
        _ => return None,
    })
}

/// The 10/40G/100G Ethernet compliance bits of SFF-8636 byte 131 (bits 0-6;
/// bit 7 means "see byte 192").
pub fn ethernet_compliance_names(bits: u8) -> Vec<&'static str> {
    const NAMES: [(u8, &str); 7] = [
        (0x01, "40G Active Cable (XLPPI)"),
        (0x02, "40GBASE-LR4"),
        (0x04, "40GBASE-SR4"),
        (0x08, "40GBASE-CR4"),
        (0x10, "10GBASE-SR"),
        (0x20, "10GBASE-LR"),
        (0x40, "10GBASE-LRM"),
    ];
    NAMES.iter().filter(|(bit, _)| bits & bit != 0).map(|&(_, name)| name).collect()
}

/// The transmitter technology of SFF-8636 byte 147 bits 7-4.
pub fn sff8636_technology_name(nibble: u8) -> &'static str {
    match nibble & 0x0F {
        0x0 => "850 nm VCSEL",
        0x1 => "1310 nm VCSEL",
        0x2 => "1550 nm VCSEL",
        0x3 => "1310 nm FP",
        0x4 => "1310 nm DFB",
        0x5 => "1550 nm DFB",
        0x6 => "1310 nm EML",
        0x7 => "1550 nm EML",
        0x8 => "Other",
        0x9 => "1490 nm DFB",
        0xA => "Copper, unequalized",
        0xB => "Copper, passive equalized",
        0xC => "Copper, near and far end limiting active equalizers",
        0xD => "Copper, far end limiting active equalizers",
        0xE => "Copper, near end limiting active equalizers",
        _ => "Copper, linear active equalizers",
    }
}

/// The media interface technology of CMIS page 00h byte 212.
pub fn cmis_technology_name(code: u8) -> &'static str {
    match code {
        0x00 => "850 nm VCSEL",
        0x01 => "1310 nm VCSEL",
        0x02 => "1550 nm VCSEL",
        0x03 => "1310 nm FP",
        0x04 => "1310 nm DFB",
        0x05 => "1550 nm DFB",
        0x06 => "1310 nm EML",
        0x07 => "1550 nm EML",
        0x08 => "Other",
        0x09 => "1490 nm DFB",
        0x0A => "Copper, unequalized",
        0x0B => "Copper, passive equalized",
        0x0C => "Copper, near and far end limiting active equalizers",
        0x0D => "Copper, far end limiting active equalizers",
        0x0E => "Copper, near end limiting active equalizers",
        0x0F => "Copper, linear active equalizers",
        0x10 => "C-band tunable laser",
        0x11 => "L-band tunable laser",
        _ => "Other",
    }
}

/// Copper technologies whose cable has no electronics (no temperature, no
/// monitors): SFF-8636 nibble / CMIS code 0xA and 0xB.
pub fn is_passive_copper(technology: u8) -> bool {
    matches!(technology, 0x0A | 0x0B)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(identifier_name(0x11), "QSFP28");
        assert_eq!(connector_name(0x23), "No separable connector");
        assert_eq!(extended_compliance_name(0x02), Some("100GBASE-SR4"));
        assert_eq!(extended_compliance_name(0xEE), None);
        assert_eq!(ethernet_compliance_names(0x0C), vec!["40GBASE-SR4", "40GBASE-CR4"]);
        assert!(is_passive_copper(0x0A));
        assert!(!is_passive_copper(0x0C));
    }
}
