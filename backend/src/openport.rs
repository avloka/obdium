//! Built-in Tactrix Openport 2.0 support.
//!
//! Looks like a serial port with an ELM327 on it, so the rest of OBDium needs
//! no changes. Commands are translated to J2534 calls into openport-j2534
//! (https://github.com/bisak/openport-j2534, GPL-3.0-or-later).
//! CAN 11-bit at 500k and 250k. No K-line, no 29-bit IDs.

use libloading::Library;
use serialport::{ClearBuffer, DataBits, FlowControl, Parity, SerialPort, StopBits};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{c_char, c_void, CStr};
use std::io::{self, Read, Write};
use std::os::raw::{c_long, c_ulong};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const OPENPORT_PORT_NAME: &str = "OPENPORT";
const VERSION: &str = "ELM327 v1.5";

const ISO15765: c_ulong = 6;
const FLOW_CONTROL_FILTER: c_ulong = 3;
const FRAME_PAD: c_ulong = 0x40;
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
    ioctl: Ioctl,
    last_error: LastError,
    device: Option<c_ulong>,
    channel: Option<c_ulong>,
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
                ioctl: symbol!(b"PassThruIoctl\0"),
                last_error: symbol!(b"PassThruGetLastError\0"),
                device: None,
                channel: None,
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

    fn disconnect(&mut self) {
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

    fn send(&mut self, can_id: u32, payload: &[u8]) -> Result<(), J2534Error> {
        let channel = self.channel.unwrap_or_default();
        // SAFETY: no in/out data for this ioctl.
        self.check(unsafe {
            (self.ioctl)(channel, CLEAR_RX_BUFFER, std::ptr::null(), std::ptr::null_mut())
        })?;
        let mut msg = Msg::new(can_id, payload);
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
fn elm_lines(can_id: u32, payload: &[u8], headers: bool, spaces: bool) -> Vec<String> {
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
        return frames.iter().map(|f| format!("{can_id:03X}{sep}{}", hex(f))).collect();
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
                        Ok(number) if number <= 9 => self.protocol = number,
                        _ => return Ok(vec!["?".into()]),
                    },
                }
                self.forget_car();
                ok()
            }
            // Timing settings and the like are harmless to accept.
            _ if ["AT", "ST", "AL", "CAF", "M"].iter().any(|p| argument.starts_with(p)) => ok(),
            _ => Ok(vec!["?".into()]),
        }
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
                match self.request(&[0x01, 0x00]) {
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

        let mode01 = request.len() == 2 && request[0] == 0x01;
        if mode01 && self.unsupported(request[1]) {
            return Ok(vec!["NO DATA".into()]);
        }

        let mut replies = self.request(&request)?;
        if mode01 && !replies.is_empty() && request[1] % 32 == 0 {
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
            .flat_map(|(id, payload)| elm_lines(*id, payload, self.headers, self.spaces))
            .collect())
    }

    fn request(&mut self, request: &[u8]) -> Result<Replies, J2534Error> {
        let sid = request[0];
        // Replies repeat the PID (two bytes in service 22): match on it too.
        let end = if sid == 0x22 { 3 } else { 2 };
        let pid = &request[1..end.min(request.len())];
        let ecus = self.ecus.clone();
        let cable = self.cable()?;
        if let Err(error) = cable.send(0x7DF, request) {
            if error.code != ERR_NO_FLOW_CONTROL {
                return Err(error);
            }
            cable.send(0x7E0, request)?; // engine ECU only
        }

        let mut replies: Replies = Vec::new();
        let start = Instant::now();
        let hard_stop = start + Duration::from_secs(8);
        let mut deadline = start + Duration::from_millis(300);
        while Instant::now() < deadline.min(hard_stop) {
            let Some((id, status, payload)) = cable.read(20)? else {
                continue;
            };
            if status & (TX_MSG_TYPE | TX_DONE) != 0 || !(0x7E8..=0x7EF).contains(&id) {
                continue;
            }
            if status & START_OF_MESSAGE != 0 {
                deadline = Instant::now() + Duration::from_secs(2); // long reply coming
                continue;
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
            if sid == 0x01 && !ecus.is_empty() && ecus.iter().all(|e| replies.iter().any(|r| r.0 == *e)) {
                break; // everyone has answered
            }
        }
        Ok(replies)
    }
}

/// Appends to obdium-openport.log in the temp folder. Never fails the caller.
fn log(message: &str) {
    let path = std::env::temp_dir().join("obdium-openport.log");
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let now = chrono::Local::now().format("%H:%M:%S%.3f");
        let _ = writeln!(file, "{now} {message}");
    }
}

pub(crate) struct OpenportPort {
    elm: Elm,
    input: Vec<u8>,
    output: VecDeque<u8>,
    baud_rate: u32,
    timeout: Duration,
}

impl OpenportPort {
    pub(crate) fn new(baud_rate: u32, timeout: Duration) -> Self {
        Self {
            elm: Elm::new(),
            input: Vec::new(),
            output: VecDeque::new(),
            baud_rate,
            timeout,
        }
    }
}

impl Read for OpenportPort {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.output.is_empty() {
            std::thread::sleep(self.timeout.min(Duration::from_millis(10)));
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.output.read(buffer)
    }
}

impl Write for OpenportPort {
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

impl SerialPort for OpenportPort {
    fn name(&self) -> Option<String> {
        Some(OPENPORT_PORT_NAME.to_string())
    }
    fn baud_rate(&self) -> serialport::Result<u32> {
        Ok(self.baud_rate)
    }
    fn set_baud_rate(&mut self, baud_rate: u32) -> serialport::Result<()> {
        self.baud_rate = baud_rate;
        Ok(())
    }
    fn timeout(&self) -> Duration {
        self.timeout
    }
    fn set_timeout(&mut self, timeout: Duration) -> serialport::Result<()> {
        self.timeout = timeout;
        Ok(())
    }
    fn bytes_to_read(&self) -> serialport::Result<u32> {
        Ok(self.output.len() as u32)
    }
    fn bytes_to_write(&self) -> serialport::Result<u32> {
        Ok(0)
    }
    fn clear(&self, _: ClearBuffer) -> serialport::Result<()> {
        // `clear` gets `&self`; leftovers are dropped on the next write.
        Ok(())
    }
    fn data_bits(&self) -> serialport::Result<DataBits> {
        Ok(DataBits::Eight)
    }
    fn flow_control(&self) -> serialport::Result<FlowControl> {
        Ok(FlowControl::None)
    }
    fn parity(&self) -> serialport::Result<Parity> {
        Ok(Parity::None)
    }
    fn stop_bits(&self) -> serialport::Result<StopBits> {
        Ok(StopBits::One)
    }
    fn set_data_bits(&mut self, _: DataBits) -> serialport::Result<()> {
        Ok(())
    }
    fn set_flow_control(&mut self, _: FlowControl) -> serialport::Result<()> {
        Ok(())
    }
    fn set_parity(&mut self, _: Parity) -> serialport::Result<()> {
        Ok(())
    }
    fn set_stop_bits(&mut self, _: StopBits) -> serialport::Result<()> {
        Ok(())
    }
    fn write_request_to_send(&mut self, _: bool) -> serialport::Result<()> {
        Ok(())
    }
    fn write_data_terminal_ready(&mut self, _: bool) -> serialport::Result<()> {
        Ok(())
    }
    fn read_clear_to_send(&mut self) -> serialport::Result<bool> {
        Ok(true)
    }
    fn read_data_set_ready(&mut self) -> serialport::Result<bool> {
        Ok(true)
    }
    fn read_ring_indicator(&mut self) -> serialport::Result<bool> {
        Ok(false)
    }
    fn read_carrier_detect(&mut self) -> serialport::Result<bool> {
        Ok(false)
    }
    fn set_break(&self) -> serialport::Result<()> {
        Ok(())
    }
    fn clear_break(&self) -> serialport::Result<()> {
        Ok(())
    }
    fn try_clone(&self) -> serialport::Result<Box<dyn SerialPort>> {
        Err(serialport::Error::new(
            serialport::ErrorKind::Unknown,
            "the Openport link cannot be cloned",
        ))
    }
}
