//! Reads the fault memory of every control unit in a Mercedes W211.
//!
//! These cars speak KWP2000 on CAN, each unit at its own pair of ids. Only
//! requests that read are ever sent: ask who the unit is (1A 86 or 1A 87) and
//! ask for its faults (18 02 FF 00). Some units first need a diagnostic
//! session (10 92, closed with 10 81). Before the first unit the car is woken
//! the way the factory tool does it: 10 92 to the id every unit hears.
//! Nothing is cleared, written or actuated.

use serde::Serialize;

use crate::computers::payloads;
use crate::maker::Request;
use crate::OBD;

pub struct Module {
    pub name: &'static str,
    pub to: &'static str,
    pub from: &'static str,
    /// Which identification this unit answers.
    ident: &'static str,
    /// Whether to open a session first: only where the factory tool did.
    session: bool,
}

const fn unit(name: &'static str, to: &'static str, from: &'static str, ident: &'static str) -> Module {
    Module { name, to, from, ident, session: false }
}

const fn in_session(name: &'static str, to: &'static str, from: &'static str, ident: &'static str) -> Module {
    Module { name, to, from, ident, session: true }
}

/// Addresses as seen on a 2007 W211, through the central gateway.
pub const W211: &[Module] = &[
    in_session("Engine (CDI)", "7E0", "7E8", "1A87"),
    in_session("Transmission (ETC)", "7E1", "7E9", "1A86"),
    in_session("Selector module (ESM)", "788", "789", "1A86"),
    in_session("Adaptive brake (ABR)", "784", "785", "1A87"),
    unit("Airbag (AB)", "6BC", "4FC", "1A86"),
    unit("Ignition switch (EZS)", "4E0", "5FF", "1A86"),
    in_session("Central gateway (CGW)", "4E4", "5FE", "1A86"),
    in_session("System diagnosis", "798", "799", "1A86"),
    unit("Instrument cluster (IC)", "5B4", "4F4", "1A86"),
    unit("Driver-side SAM", "662", "4E2", "1A86"),
    unit("Passenger-side SAM", "661", "4E1", "1A86"),
    unit("Rear SAM", "563", "4E3", "1A86"),
    unit("Upper control panel (UCP)", "6A5", "4E5", "1A86"),
    unit("Overhead control panel (OCP)", "667", "4E7", "1A86"),
    unit("Steering column (SCM)", "6D5", "4F5", "1A86"),
    unit("Door front left", "6C8", "4E8", "1A86"),
    unit("Door front right", "6CA", "4EA", "1A86"),
    unit("Door rear left", "749", "4E9", "1A86"),
    unit("Door rear right", "74B", "4EB", "1A86"),
    unit("Air conditioning (AAC)", "791", "4F1", "1A86"),
    in_session("Belt tensioner front left", "7B2", "7B3", "1A87"),
    in_session("Belt tensioner front right", "7B4", "7B5", "1A87"),
    in_session("Xenon headlamp 1", "76A", "4AD", "1A87"),
    in_session("Xenon headlamp 2", "772", "4AE", "1A87"),
    in_session("ASSYST service system", "7A0", "7A1", "1A86"),
    in_session("ASSYST PLUS service system", "79C", "79D", "1A86"),
];

/// Whether the addresses above are this car's.
pub fn knows_car(vin: &str) -> bool {
    crate::vin::VIN::new(vin)
        .ok()
        .and_then(|vin| vin.mercedes_baumuster())
        .is_some_and(|car| car.series.ends_with("W211"))
}

/// The id every unit listens on, and one for the reply that never comes.
const EVERYONE: &str = "01C";
const NOBODY: &str = "01D";

/// Bits 5 and 6 say whether the fault is there now, bit 7 that it asks for a
/// warning light (KWP2000, DaimlerChrysler requirements).
fn status(byte: u8) -> String {
    let state = match byte & 0x60 {
        0x20 => "Stored",
        0x60 => "Current and stored",
        _ => return format!("Status {byte:02X}"),
    };
    if byte & 0x80 == 0 {
        state.to_string()
    } else {
        format!("{state}, warning light requested")
    }
}

/// Own wording, for codes that have been checked on a car.
fn description(to: &str, code: &str) -> Option<&'static str> {
    Some(match (to, code) {
        ("563", "9054") => "Left stop lamp or its wiring: short or open circuit",
        ("563", "9078") => "No communication with the alarm horn",
        ("798", "930E") => "Fault memory synchronisation not ensured",
        ("6CA", "9211") => "Mirror heater or its wiring: open circuit or defective",
        ("667", "90E1") => "Sporadic CAN fault with the instrument cluster",
        _ => return None,
    })
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Fault {
    pub code: String,
    pub status: String,
    pub description: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Found {
    pub name: &'static str,
    pub address: &'static str,
    /// Empty if the unit didn't say.
    pub part: String,
    /// None if the faults couldn't be read.
    pub faults: Option<Vec<Fault>>,
    pub answered: bool,
}

/// `58 n`, then n times code (two bytes) and status.
fn faults(to: &str, payload: &[u8]) -> Option<Vec<Fault>> {
    let [0x58, count, rest @ ..] = payload else { return None };
    let records = rest.get(..usize::from(*count) * 3)?;
    Some(
        records
            .chunks(3)
            .map(|record| {
                let code = format!("{:02X}{:02X}", record[0], record[1]);
                Fault { description: description(to, &code), code, status: status(record[2]) }
            })
            .collect(),
    )
}

/// The Mercedes part number: ten digits, packed in 1A 86 and as text at the
/// end of 1A 87.
fn part_number(payload: &[u8]) -> String {
    let digits = match payload {
        [0x5A, 0x86, rest @ ..] if rest.len() >= 5 => {
            rest[..5].iter().map(|byte| format!("{byte:02X}")).collect()
        }
        [0x5A, 0x87, rest @ ..] if rest.len() >= 10 => {
            String::from_utf8_lossy(&rest[rest.len() - 10..]).into_owned()
        }
        _ => String::new(),
    };
    if digits.bytes().all(|b| b.is_ascii_digit()) { digits } else { String::new() }
}

impl OBD {
    fn ask_unit(&mut self, module: &Module, code: &str) -> Option<Vec<u8>> {
        let request = Request {
            to: module.to.into(),
            from: module.from.into(),
            extended: String::new(),
            tester: String::new(),
            code: code.into(),
        };
        let (_, raw) = self.ask_computer_raw(&request);
        let service = u8::from_str_radix(&code[..2], 16).ok()?;
        payloads(&raw, &request)
            .into_iter()
            .find(|payload| payload.first() == Some(&(service + 0x40)))
    }

    fn tell_everyone(&mut self, code: &str) {
        let request = Request {
            to: EVERYONE.into(),
            from: NOBODY.into(),
            extended: String::new(),
            tester: String::new(),
            code: code.into(),
        };
        self.ask_computer_raw(&request);
    }

    /// Wakes the units that sleep. Nobody answers; the factory tool sends it
    /// twice.
    pub fn wake_units(&mut self) {
        self.tell_everyone("1092");
        self.tell_everyone("1092");
    }

    /// Ends what `wake_units` started.
    pub fn release_units(&mut self) {
        self.tell_everyone("1081");
    }

    pub fn read_unit(&mut self, module: &Module) -> Found {
        let session = module.session && self.ask_unit(module, "1092").is_some();
        let ident = self.ask_unit(module, module.ident);
        let codes = self.ask_unit(module, "1802FF00");
        if session {
            self.ask_unit(module, "1081");
        }
        Found {
            name: module.name,
            address: module.to,
            part: ident.as_deref().map(part_number).unwrap_or_default(),
            answered: session || ident.is_some() || codes.is_some(),
            faults: codes.as_deref().and_then(|payload| faults(module.to, payload)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_faults() {
        let found = faults("563", &[0x58, 2, 0x90, 0x54, 0x20, 0x90, 0x78, 0x60]).unwrap();
        assert_eq!((found[0].code.as_str(), found[0].status.as_str()), ("9054", "Stored"));
        assert_eq!((found[1].code.as_str(), found[1].status.as_str()), ("9078", "Current and stored"));
        assert_eq!(faults("563", &[0x58, 0]).unwrap(), []);
        assert_eq!(faults("563", &[0x58, 1, 0x90]), None);
        assert_eq!(faults("563", &[0x7F, 0x18, 0x11]), None);
    }

    // Made-up serial numbers.
    #[test]
    fn scans_only_the_w211() {
        assert!(knows_car("WDB2110071A000001"));
        assert!(knows_car("WDB2112061A000001"));
        assert!(!knows_car("WDB2030071A000001"));
        assert!(!knows_car("WVWZZZ1KZ6W000001"));
    }

    #[test]
    fn reads_status_bits() {
        assert_eq!(status(0x20), "Stored");
        assert_eq!(status(0x60), "Current and stored");
        assert_eq!(status(0xE0), "Current and stored, warning light requested");
        assert_eq!(status(0x30), "Stored");
        assert_eq!(status(0x40), "Status 40");
    }

    #[test]
    fn reads_part_numbers_both_ways() {
        assert_eq!(part_number(&[0x5A, 0x86, 0x21, 0x10, 0x00, 0x00, 0x01, 0x07]), "2110000001");
        assert_eq!(part_number(b"\x5A\x87\x01\x02\x032110000002"), "2110000002");
        assert_eq!(part_number(&[0x7F, 0x1A, 0x12]), "");
    }

    #[test]
    fn only_reads() {
        for module in W211 {
            assert!(matches!(module.ident, "1A86" | "1A87"), "{}", module.name);
        }
    }
}
