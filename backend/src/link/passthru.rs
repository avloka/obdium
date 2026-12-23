//! Built-in PassThru (SAE J2534) support, for the Tactrix Openport 2.0.
//!
//! Answers ELM327 commands, so everything above the link stays as it is, and
//! translates them into J2534 calls into openport-j2534
//! (https://github.com/bisak/openport-j2534, GPL-3.0-or-later).
//! CAN 11-bit at 500k and 250k, normal and extended (BMW) addressing.
//! No K-line, no 29-bit ids, no raw CAN frames.

use libloading::Library;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{c_char, c_void, CStr};
use std::io::{self, Read, Write};
use std::os::raw::{c_long, c_ulong};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{gone, Link};

/// Whether a link holds the cable open, so a scan leaves it alone.
static IN_USE: AtomicBool = AtomicBool::new(false);
const VERSION: &str = "ELM327 v1.5";

const ISO15765: c_ulong = 6;
const FLOW_CONTROL_FILTER: c_ulong = 3;
const FRAME_PAD: c_ulong = 0x40;
const ADDR_TYPE: c_ulong = 0x80; // extended addressing: a fifth address byte
const ERR_DEVICE_NOT_CONNECTED: c_long = 0x08;
const TX_MSG_TYPE: c_ulong = 0x01;
const START_OF_MESSAGE: c_ulong = 0x02;
const TX_DONE: c_ulong = 0x08;
const READ_VBATT: c_ulong = 0x03;
const CLEAR_RX_BUFFER: c_ulong = 0x08;
const ERR_TIMEOUT: c_long = 0x09;
const ERR_BUFFER_EMPTY: c_long = 0x10;
const ERR_NO_FLOW_CONTROL: c_long = 0x17;

#[repr(C)]
struct Msg {
    protocol_id: c_ulong,
    rx_status: c_ulong,
    tx_flags: c_ulong,
    timestamp: c_ulong,
    data_size: c_ulong,
    extra_data_index: c_ulong,
    data: [u8; 4128],
}

impl Msg {
    fn new(can_id: u32, payload: &[u8]) -> Box<Msg> {
        let mut msg = Box::new(Msg {
            protocol_id: ISO15765,
            rx_status: 0,
            tx_flags: FRAME_PAD,
            timestamp: 0,
            data_size: 4 + payload.len() as c_ulong,
            extra_data_index: 0,
            data: [0; 4128],
        });
        msg.data[..4].copy_from_slice(&can_id.to_be_bytes());
        msg.data[4..4 + payload.len()].copy_from_slice(payload);
        msg
    }
}

type Open = unsafe extern "system" fn(*const c_void, *mut c_ulong) -> c_long;
type Close = unsafe extern "system" fn(c_ulong) -> c_long;
type Connect = unsafe extern "system" fn(c_ulong, c_ulong, c_ulong, c_ulong, *mut c_ulong) -> c_long;
type ReadMsgs = unsafe extern "system" fn(c_ulong, *mut Msg, *mut c_ulong, c_ulong) -> c_long;
type StartFilter =
    unsafe extern "system" fn(c_ulong, c_ulong, *const Msg, *const Msg, *const Msg, *mut c_ulong) -> c_long;
type StopFilter = unsafe extern "system" fn(c_ulong, c_ulong) -> c_long;
type Ioctl = unsafe extern "system" fn(c_ulong, c_ulong, *const c_void, *mut c_void) -> c_long;
type LastError = unsafe extern "system" fn(*mut c_char) -> c_long;

#[derive(Debug)]
struct J2534Error {
    code: c_long,
    text: String,
}

/// The DLL's functions plus the open device and CAN channel.
struct Cable {
    open: Open,
    close: Close,
    connect: Connect,
    disconnect: Close,
    read: ReadMsgs,
    write: ReadMsgs,
    filter: StartFilter,
    stop_filter: StopFilter,
    ioctl: Ioctl,
    last_error: LastError,
    device: Option<c_ulong>,
    channel: Option<c_ulong>,
    /// The one filter beyond the standard eight: (to, from, address bytes).
    custom: Option<(Route, c_ulong)>,
    _library: Library, // keeps the function pointers valid
}

fn library_path() -> PathBuf {
    if let Some(path) = std::env::var_os("OBDIUM_J2534_DLL").filter(|p| !p.is_empty()) {
        return path.into();
    }
    let name = if cfg!(windows) {
        "openport-j2534-64.dll"
    } else if cfg!(target_os = "macos") {
        "libj2534.dylib"
    } else {
        "libj2534.so"
    };
    // Only ever load the copy shipped next to the program.
    let dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_default();
    dir.join("j2534").join(name)
}

impl Cable {
    fn load() -> Result<Self, J2534Error> {
        let path = library_path();
        let fail = |e: libloading::Error| J2534Error {
            code: -1,
            text: format!("cannot load {}: {e}", path.display()),
        };
        // SAFETY: the signatures below are the ones SAE J2534-1 04.04 defines.
        unsafe {
            let library = Library::new(&path).map_err(fail)?;
            macro_rules! symbol {
                ($name:literal) => {
                    *library.get($name).map_err(fail)?
                };
            }
            Ok(Self {
                open: symbol!(b"PassThruOpen\0"),
                close: symbol!(b"PassThruClose\0"),
                connect: symbol!(b"PassThruConnect\0"),
                disconnect: symbol!(b"PassThruDisconnect\0"),
                read: symbol!(b"PassThruReadMsgs\0"),
                write: symbol!(b"PassThruWriteMsgs\0"),
                filter: symbol!(b"PassThruStartMsgFilter\0"),
                stop_filter: symbol!(b"PassThruStopMsgFilter\0"),
                ioctl: symbol!(b"PassThruIoctl\0"),
                last_error: symbol!(b"PassThruGetLastError\0"),
                device: None,
                channel: None,
                custom: None,
                _library: library,
            })
        }
    }

    fn check(&self, code: c_long) -> Result<(), J2534Error> {
        if code == 0 {
            return Ok(());
        }
        let mut text = [0 as c_char; 256];
        // SAFETY: the spec asks for a buffer of at least 80 characters.
        let text = unsafe {
            (self.last_error)(text.as_mut_ptr());
            CStr::from_ptr(text.as_ptr()).to_string_lossy().into_owned()
        };
        Err(J2534Error { code, text })
    }

    fn device(&mut self) -> Result<c_ulong, J2534Error> {
        if let Some(device) = self.device {
            return Ok(device);
        }
        let mut device = 0;
        // SAFETY: null name means "the first cable found".
        self.check(unsafe { (self.open)(std::ptr::null(), &mut device) })?;
        self.device = Some(device);
        Ok(device)
    }

    fn connect(&mut self, baud: c_ulong) -> Result<(), J2534Error> {
        self.disconnect();
        let device = self.device()?;
        let mut channel = 0;
        // SAFETY: valid device id and out pointer.
        self.check(unsafe { (self.connect)(device, ISO15765, 0, baud, &mut channel) })?;
        self.channel = Some(channel);
        let mask = Msg::new(0xFFFF_FFFF, &[]);
        for n in 0..8 {
            let pattern = Msg::new(0x7E8 + n, &[]); // ECU -> us
            let flow = Msg::new(0x7E0 + n, &[]); // us -> ECU
            let mut id = 0;
            // SAFETY: all three messages live across the call.
            self.check(unsafe {
                (self.filter)(channel, FLOW_CONTROL_FILTER, &*mask, &*pattern, &*flow, &mut id)
            })?;
        }
        Ok(())
    }

    /// Makes sure replies from `route.from` are received and get flow control.
    fn route(&mut self, route: Route) -> Result<(), J2534Error> {
        if route.is_standard() || self.custom.is_some_and(|(r, _)| r == route) {
            return Ok(());
        }
        let channel = self.channel.unwrap_or_default();
        if let Some((_, id)) = self.custom.take() {
            // SAFETY: id came from PassThruStartMsgFilter on this channel.
            self.check(unsafe { (self.stop_filter)(channel, id) })?;
        }
        let message = |can_id: u32, address: &[u8]| {
            let mut msg = Msg::new(can_id, address);
            if route.extended.is_some() {
                msg.tx_flags |= ADDR_TYPE;
            }
            msg
        };
        let (mine, theirs) = match route.extended {
            Some(extended) => (vec![route.tester], vec![extended]),
            None => (vec![], vec![]),
        };
        let mask = message(0xFFFF_FFFF, &vec![0xFF; mine.len()]);
        let pattern = message(route.from, &mine);
        let flow = message(route.to, &theirs);
        let mut id = 0;
        // SAFETY: all three messages live across the call.
        self.check(unsafe {
            (self.filter)(channel, FLOW_CONTROL_FILTER, &*mask, &*pattern, &*flow, &mut id)
        })?;
        self.custom = Some((route, id));
        Ok(())
    }

    fn disconnect(&mut self) {
        self.custom = None;
        if let Some(channel) = self.channel.take() {
            // SAFETY: channel came from PassThruConnect.
            unsafe { (self.disconnect)(channel) };
        }
    }

    fn close(&mut self) {
        self.disconnect();
        if let Some(device) = self.device.take() {
            // SAFETY: device came from PassThruOpen.
            unsafe { (self.close)(device) };
        }
    }

    fn voltage(&mut self) -> Result<f32, J2534Error> {
        let device = self.device()?;
        let mut millivolts: c_ulong = 0;
        // SAFETY: READ_VBATT writes one unsigned long.
        self.check(unsafe {
            (self.ioctl)(device, READ_VBATT, std::ptr::null(), (&mut millivolts as *mut c_ulong).cast())
        })?;
        Ok(millivolts as f32 / 1000.0)
    }

    fn send(&mut self, can_id: u32, extended: Option<u8>, payload: &[u8]) -> Result<(), J2534Error> {
        let channel = self.channel.unwrap_or_default();
        // SAFETY: no in/out data for this ioctl.
        self.check(unsafe {
            (self.ioctl)(channel, CLEAR_RX_BUFFER, std::ptr::null(), std::ptr::null_mut())
        })?;
        let mut msg = match extended {
            Some(address) => {
                let mut msg = Msg::new(can_id, &[&[address], payload].concat());
                msg.tx_flags |= ADDR_TYPE;
                msg
            }
            None => Msg::new(can_id, payload),
        };
        let mut count = 1;
        // SAFETY: one message, count says one.
        self.check(unsafe { (self.write)(channel, &mut *msg, &mut count, 1000) })
    }

    /// One message as (CAN id, RxStatus, payload), or None if nothing came.
    fn read(&mut self, timeout_ms: c_ulong) -> Result<Option<(u32, c_ulong, Vec<u8>)>, J2534Error> {
        let mut msg = Msg::new(0, &[]);
        let mut count = 1;
        // SAFETY: room for one message, count says one.
        let code = unsafe {
            (self.read)(self.channel.unwrap_or_default(), &mut *msg, &mut count, timeout_ms)
        };
        if code != ERR_TIMEOUT && code != ERR_BUFFER_EMPTY {
            self.check(code)?;
        }
        let size = (msg.data_size as usize).min(msg.data.len());
        if count == 0 || size < 4 {
            return Ok(None);
        }
        let id = u32::from_be_bytes([msg.data[0], msg.data[1], msg.data[2], msg.data[3]]);
        Ok(Some((id, msg.rx_status, msg.data[4..size].to_vec())))
    }
}

impl Drop for Cable {
    fn drop(&mut self) {
        self.close();
    }
}

/// The CAN frames an ELM327 would print for one ECU reply.
fn elm_lines(can_id: u32, address: Option<u8>, payload: &[u8], headers: bool, spaces: bool) -> Vec<String> {
    let sep = if spaces { " " } else { "" };
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(sep);
    let frames: Vec<Vec<u8>> = if payload.len() <= 7 {
        vec![[&[payload.len() as u8], payload].concat()]
    } else {
        let first = [&[0x10 | (payload.len() >> 8) as u8, payload.len() as u8], &payload[..6]].concat();
        let rest = payload[6..]
            .chunks(7)
            .enumerate()
            .map(|(i, chunk)| [&[0x20 | ((i + 1) & 0x0F) as u8], chunk].concat());
        std::iter::once(first).chain(rest).collect()
    };
    if headers {
        let address = address.map(|a| format!("{a:02X}{sep}")).unwrap_or_default();
        return frames.iter().map(|f| format!("{can_id:03X}{sep}{address}{}", hex(f))).collect();
    }
    if payload.len() <= 7 {
        return vec![hex(payload)];
    }
    let mut lines = vec![format!("{:03X}", payload.len())];
    for (i, frame) in frames.iter().enumerate() {
        let data = if i == 0 { &frame[2..] } else { &frame[1..] };
        lines.push(format!("{:X}:{sep}{}", i & 0x0F, hex(data)));
    }
    lines
}

/// Where a request goes and whose reply is wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Route {
    to: u32,
    from: u32,
    extended: Option<u8>,
    tester: u8,
}

/// The id of a request to every computer.
const EVERYONE: u32 = 0x7DF;

impl Route {
    fn everyone() -> Self {
        Self { to: EVERYONE, from: 0, extended: None, tester: 0xF1 }
    }

    /// Covered by the eight filters every connection starts with.
    fn is_standard(&self) -> bool {
        self.extended.is_none()
            && (self.to == EVERYONE
                || ((0x7E0..=0x7E7).contains(&self.to) && self.from == self.to + 8))
    }

    fn accepts(&self, id: u32) -> bool {
        if self.to == EVERYONE && self.from == 0 {
            (0x7E8..=0x7EF).contains(&id)
        } else {
            id == self.from
        }
    }
}

/// The ELM327 side: takes one command line, returns the reply.
struct Elm {
    cable: Option<Cable>,
    echo: bool,
    linefeeds: bool,
    headers: bool,
    spaces: bool,
    protocol: u8,
    active: Option<u8>,
    masks: HashMap<u8, u32>, // service 01 "supported PIDs" bitmaps
    ecus: HashSet<u32>,      // who answered 0100
    header: u32,             // ATSH
    receive: Option<u32>,    // ATCRA
    filter: Option<u32>,     // ATCF
    extended: Option<u8>,    // ATCEA
    tester: u8,              // ATTA
    gone: bool,              // the cable was unplugged
}

type Replies = Vec<(u32, Vec<u8>)>;

impl Elm {
    fn new() -> Self {
        Self {
            cable: None,
            echo: true,
            linefeeds: true,
            headers: false,
            spaces: true,
            protocol: 0,
            active: None,
            masks: HashMap::new(),
            ecus: HashSet::new(),
            header: EVERYONE,
            receive: None,
            filter: None,
            extended: None,
            tester: 0xF1,
            gone: false,
        }
    }

    fn cable(&mut self) -> Result<&mut Cable, J2534Error> {
        if self.cable.is_none() {
            self.cable = Some(Cable::load()?);
        }
        Ok(self.cable.as_mut().expect("just loaded"))
    }

    fn forget_car(&mut self) {
        self.active = None;
        self.masks.clear();
        self.ecus.clear();
    }

    fn handle(&mut self, line: &str) -> String {
        let command = line.replace(' ', "").to_ascii_uppercase();
        let echo = self.echo;
        let result = match command.strip_prefix("AT") {
            Some(argument) => self.at(argument),
            None => self.obd(&command),
        };
        let lines = result.unwrap_or_else(|error| {
            self.gone |= error.code == ERR_DEVICE_NOT_CONNECTED;
            log(&format!("J2534 error {}: {}", error.code, error.text));
            self.forget_car();
            if let Some(cable) = self.cable.as_mut() {
                cable.close();
            }
            vec!["CAN ERROR".into()]
        });
        let eol = if self.linefeeds { "\r\n" } else { "\r" };
        let echoed = if echo { format!("{line}{eol}") } else { String::new() };
        format!("{echoed}{}{eol}{eol}>", lines.join(eol))
    }

    fn at(&mut self, argument: &str) -> Result<Vec<String>, J2534Error> {
        let ok = || Ok(vec!["OK".to_string()]);
        match argument {
            "Z" | "WS" | "D" => {
                self.echo = true;
                self.linefeeds = true;
                self.headers = false;
                self.spaces = true;
                self.protocol = 0;
                self.header = EVERYONE;
                self.receive = None;
                self.filter = None;
                self.extended = None;
                self.tester = 0xF1;
                self.forget_car();
                Ok(vec![if argument == "D" { "OK" } else { VERSION }.into()])
            }
            "I" => Ok(vec![VERSION.into()]),
            "RV" => Ok(vec![format!("{:.1}V", self.cable()?.voltage()?)]),
            "DPN" => Ok(vec![self.active.unwrap_or(self.protocol).to_string()]),
            "DP" => Ok(vec![match self.active.unwrap_or(self.protocol) {
                6 => "ISO 15765-4 (CAN 11/500)",
                8 => "ISO 15765-4 (CAN 11/250)",
                _ => "AUTO",
            }
            .into()]),
            "E0" | "E1" => { self.echo = argument == "E1"; ok() }
            "L0" | "L1" => { self.linefeeds = argument == "L1"; ok() }
            "H0" | "H1" => { self.headers = argument == "H1"; ok() }
            "S0" | "S1" => { self.spaces = argument == "S1"; ok() }
            _ if argument.starts_with("SP") || argument.starts_with("TP") => {
                match argument[2..].trim_start_matches('A') {
                    "" => self.protocol = 0,
                    digit => match digit.parse::<u8>() {
                        // "Try protocol" is how the app asks for 29-bit ids.
                        Ok(7 | 9) if argument.starts_with("TP") => return Ok(vec!["?".into()]),
                        Ok(number) if number <= 9 => self.protocol = number,
                        _ => return Ok(vec!["?".into()]),
                    },
                }
                self.forget_car();
                ok()
            }
            "AR" => {
                self.receive = None;
                self.filter = None;
                ok()
            }
            "CEA" => {
                self.extended = None;
                ok()
            }
            "CRA" => {
                self.receive = None;
                ok()
            }
            // Raw frames aren't supported: the app must hear no.
            "CAF0" => Ok(vec!["?".into()]),
            "CAF1" | "AL" | "M0" | "AT0" | "AT1" | "AT2" | "FCSM0" | "FCSM1" => ok(),
            // The J2534 library does its own flow control.
            _ if argument.starts_with("FCSH") || argument.starts_with("FCSD") => ok(),
            _ if argument.starts_with("ST") => ok(),
            // The mask that goes with ATCF. Only exact filters are used.
            _ if argument.starts_with("CM") && argument.len() == 5 => ok(),
            _ => Ok(vec![if self.address(argument) { "OK" } else { "?" }.into()]),
        }
    }

    /// The commands that choose a computer. False if not understood.
    fn address(&mut self, argument: &str) -> bool {
        let id = |text: &str| {
            u32::from_str_radix(text, 16).ok().filter(|id| text.len() == 3 && *id <= 0x7FF)
        };
        let byte = |text: &str| u8::from_str_radix(text, 16).ok().filter(|_| text.len() == 2);
        if let Some(header) = argument.strip_prefix("SH").and_then(id) {
            self.header = header;
        } else if let Some(receive) = argument.strip_prefix("CRA").and_then(id) {
            self.receive = Some(receive);
        } else if let Some(filter) = argument.strip_prefix("CF").and_then(id) {
            self.filter = Some(filter);
        } else if let Some(extended) = argument.strip_prefix("CEA").and_then(byte) {
            self.extended = Some(extended);
        } else if let Some(tester) = argument.strip_prefix("TA").and_then(byte) {
            self.tester = tester;
        } else {
            return false;
        }
        true
    }

    /// The route the settings add up to. None if it isn't known who answers.
    fn route(&self) -> Option<Route> {
        let from = match self.receive.or(self.filter) {
            Some(from) => from,
            None if self.header == EVERYONE => 0,
            None if (0x7E0..=0x7E7).contains(&self.header) => self.header + 8,
            None => return None,
        };
        Some(Route { to: self.header, from, extended: self.extended, tester: self.tester })
    }

    /// True only if the car's own bitmaps say it does not have this PID.
    fn unsupported(&self, pid: u8) -> bool {
        if pid == 0 {
            return false;
        }
        let base = (pid - 1) / 32 * 32;
        // The last bit of each bitmap says whether the next one exists.
        let cut_off = (0..base)
            .step_by(32)
            .any(|b| self.masks.get(&b).is_some_and(|mask| mask & 1 == 0));
        cut_off
            || self
                .masks
                .get(&base)
                .is_some_and(|mask| (mask >> (31 - (pid - 1 - base))) & 1 == 0)
    }

    fn obd(&mut self, command: &str) -> Result<Vec<String>, J2534Error> {
        let question = || Ok(vec!["?".to_string()]);
        if !command.is_ascii() {
            return question();
        }
        // A trailing single digit ("010C1") is the "expected replies" hint.
        let command = &command[..command.len() & !1];
        let request: Option<Vec<u8>> = (0..command.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&command[i..i + 2], 16).ok())
            .collect();
        let request = match request {
            Some(r) if (1..=7).contains(&r.len()) => r,
            _ => return question(),
        };

        if self.active.is_none() {
            let candidates: &[u8] = match self.protocol {
                0 => &[6, 8],
                6 => &[6],
                8 => &[8],
                _ => &[],
            };
            for &number in candidates {
                let baud = if number == 6 { 500_000 } else { 250_000 };
                self.cable()?.connect(baud)?;
                // Probe with the harmless 0100, never with the user's request.
                match self.request(&[0x01, 0x00], Route::everyone()) {
                    Ok(replies) if !replies.is_empty() => {
                        self.active = Some(number);
                        break;
                    }
                    Ok(_) => {}
                    Err(error) => log(&format!("protocol {number}: {}", error.text)),
                }
            }
            if self.active.is_none() {
                if let Some(cable) = self.cable.as_mut() {
                    cable.disconnect();
                }
                return Ok(vec!["UNABLE TO CONNECT".into()]);
            }
        }

        let Some(route) = self.route() else {
            return Ok(vec!["NO DATA".into()]);
        };
        // The bitmaps speak for the OBD-II computers only.
        let mode01 = request.len() == 2 && request[0] == 0x01 && route.is_standard();
        if mode01 && self.unsupported(request[1]) {
            return Ok(vec!["NO DATA".into()]);
        }

        let mut replies = self.request(&request, route)?;
        if mode01 && route.to == EVERYONE && !replies.is_empty() && request[1] % 32 == 0 {
            let mask = replies.iter().fold(0u32, |mask, (_, payload)| {
                let mut bytes = [0u8; 4];
                for (to, from) in bytes.iter_mut().zip(payload.iter().skip(2)) {
                    *to = *from;
                }
                mask | u32::from_be_bytes(bytes)
            });
            self.masks.insert(request[1], mask);
            if request[1] == 0 {
                self.ecus = replies.iter().map(|(id, _)| *id).collect();
            }
        }
        if replies.is_empty() {
            return Ok(vec!["NO DATA".into()]);
        }
        replies.sort_by_key(|(id, _)| *id);
        Ok(replies
            .iter()
            .flat_map(|(id, payload)| {
                let address = route.extended.map(|_| route.tester);
                elm_lines(*id, address, payload, self.headers, self.spaces)
            })
            .collect())
    }

    fn request(&mut self, request: &[u8], route: Route) -> Result<Replies, J2534Error> {
        let sid = request[0];
        // Replies repeat the PID (two bytes in service 22): match on it too.
        let end = if sid == 0x22 { 3 } else { 2 };
        // KWP2000's fault list (18) answers with a count, not the request.
        let end = if sid == 0x18 { 1 } else { end };
        let pid = &request[1..end.min(request.len())];
        let ecus = self.ecus.clone();
        let cable = self.cable()?;
        cable.route(route)?;
        if let Err(error) = cable.send(route.to, route.extended, request) {
            if error.code != ERR_NO_FLOW_CONTROL || route.to != EVERYONE {
                return Err(error);
            }
            cable.send(0x7E0, None, request)?; // engine ECU only
        }

        let mut replies: Replies = Vec::new();
        let start = Instant::now();
        let hard_stop = start + Duration::from_secs(8);
        let mut deadline = start + Duration::from_millis(300);
        while Instant::now() < deadline.min(hard_stop) {
            let Some((id, status, mut payload)) = cable.read(20)? else {
                continue;
            };
            if status & (TX_MSG_TYPE | TX_DONE) != 0 || !route.accepts(id) {
                continue;
            }
            if status & START_OF_MESSAGE != 0 {
                deadline = Instant::now() + Duration::from_secs(2); // long reply coming
                continue;
            }
            if route.extended.is_some() {
                if payload.first() != Some(&route.tester) {
                    continue;
                }
                payload.remove(0);
            }
            if payload.len() >= 3 && payload[0] == 0x7F && payload[1] == sid {
                if payload[2] == 0x78 {
                    deadline = Instant::now() + Duration::from_secs(5); // "busy, wait"
                    continue;
                }
            } else if payload.first() != Some(&sid.wrapping_add(0x40))
                || !payload[1..].starts_with(pid)
            {
                continue; // late reply to an older request
            }
            replies.push((id, payload));
            deadline = Instant::now() + Duration::from_millis(100);
            if sid == 0x01 && route.to == EVERYONE && !ecus.is_empty() && ecus.iter().all(|e| replies.iter().any(|r| r.0 == *e)) {
                break; // everyone has answered
            }
        }
        Ok(replies)
    }
}

/// Appends to obdium-openport.log in the temp folder. Never fails the caller.
fn log(message: &str) {
    let path = std::env::temp_dir().join("obdium-openport.log");
    // Live readings fill it quickly; start over past a few megabytes.
    let full = std::fs::metadata(&path).is_ok_and(|m| m.len() > 5_000_000);
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true).append(!full).truncate(full);
    if let Ok(mut file) = options.open(path) {
        let now = chrono::Local::now().format("%H:%M:%S%.3f");
        let _ = writeln!(file, "{now} {message}");
    }
}

/// Whether the cable is there: None if this build has no driver library,
/// Some(false) if the library found no cable.
pub fn detect() -> Option<bool> {
    if !library_path().is_file() {
        return None;
    }
    if IN_USE.load(Ordering::SeqCst) {
        return Some(true);
    }
    Some(Cable::load().and_then(|mut cable| cable.device()).is_ok())
}

pub(super) struct PassthruLink {
    elm: Elm,
    input: Vec<u8>,
    output: VecDeque<u8>,
    timeout: Duration,
}

impl PassthruLink {
    pub(super) fn open() -> io::Result<Self> {
        let fail = |e: J2534Error| {
            log(&format!("could not open the cable: {}", e.text));
            io::Error::new(io::ErrorKind::NotFound, e.text)
        };
        let mut elm = Elm::new();
        elm.cable().map_err(fail)?.device().map_err(fail)?;
        IN_USE.store(true, Ordering::SeqCst);
        Ok(Self {
            elm,
            input: Vec::new(),
            output: VecDeque::new(),
            timeout: Duration::from_secs(1),
        })
    }
}

impl Drop for PassthruLink {
    fn drop(&mut self) {
        IN_USE.store(false, Ordering::SeqCst);
    }
}

impl Read for PassthruLink {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.output.is_empty() {
            if self.elm.gone {
                return Err(gone());
            }
            std::thread::sleep(self.timeout.min(Duration::from_millis(10)));
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.output.read(buffer)
    }
}

impl Write for PassthruLink {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.input.is_empty() {
            self.output.clear(); // unread leftovers of an older reply
        }
        for &byte in data {
            match byte {
                b'\r' => {
                    let line = String::from_utf8_lossy(&self.input).trim().to_string();
                    self.input.clear();
                    if !line.is_empty() {
                        let reply = self.elm.handle(&line);
                        log(&format!("{line:<8} -> {reply:?}"));
                        self.output.extend(reply.bytes());
                    }
                }
                0 | b'\n' => {}
                _ if self.input.len() < 64 => self.input.push(byte),
                _ => {}
            }
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Link for PassthruLink {
    fn name(&self) -> Option<String> {
        Some(super::Address::Passthru.to_string())
    }
    fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }
    fn clear(&mut self) {
        self.output.clear();
    }
}
