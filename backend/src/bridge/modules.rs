//! The read-only scan of every control unit, for the Trouble codes screen.

use obdium::mercedes_modules::{Found, W211};
use obdium::polling::PausePolling;
use obdium::vin::VIN;
use obdium::OBD;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{Emitter, Listener, WebviewWindow};

use super::for_connection;

/// Goes up to end the one running.
static SCAN: AtomicU32 = AtomicU32::new(0);
static SCANNING: AtomicBool = AtomicBool::new(false);

#[derive(Serialize, Clone, Default)]
struct Update {
    done: usize,
    total: usize,
    found: Option<Arc<Found>>,
    finished: bool,
    problem: Option<&'static str>,
}

pub fn listen(window: &Arc<WebviewWindow>, obd: &Arc<Mutex<OBD>>) {
    for_connection(window.listen("stop-module-scan", move |_| {
        SCAN.fetch_add(1, Ordering::SeqCst);
    }));

    let client = Arc::clone(window);
    let connection = Arc::clone(obd);
    for_connection(window.listen("module-scan", move |_| {
        if SCANNING.swap(true, Ordering::SeqCst) {
            return;
        }
        let this = SCAN.load(Ordering::SeqCst);
        let window = Arc::clone(&client);
        let obd = Arc::clone(&connection);
        std::thread::spawn(move || {
            let problem = scan(&window, &obd, this);
            SCANNING.store(false, Ordering::SeqCst);
            let total = W211.len();
            let _ = window.emit("module-scan-update", Update { total, finished: true, problem, ..Default::default() });
        });
    }));
}

/// Why it couldn't finish, if it couldn't.
fn scan(window: &WebviewWindow, obd: &Mutex<OBD>, this: u32) -> Option<&'static str> {
    let _pause = PausePolling::new();
    let lock = || obd.lock().unwrap_or_else(|p| p.into_inner());
    let vin = lock().get_vin().and_then(|vin| VIN::new(vin.get_vin()).ok());
    if vin.and_then(|vin| vin.mercedes_baumuster()).is_none_or(|car| car.series != "211") {
        return Some("This scan only knows the Mercedes E-Class W211 so far.");
    }
    lock().wake_units();
    let problem = read_all(window, &lock, this);
    lock().release_units();
    problem
}

fn read_all<'a>(
    window: &WebviewWindow,
    lock: &impl Fn() -> MutexGuard<'a, OBD>,
    this: u32,
) -> Option<&'static str> {
    let mut answered = false;
    for (index, module) in W211.iter().enumerate() {
        if SCAN.load(Ordering::SeqCst) != this {
            return Some("Stopped.");
        }
        let found = {
            let mut obd = lock();
            if !obd.is_connected() {
                return Some("The connection was lost.");
            }
            obd.read_unit(module)
        };
        answered |= found.answered;
        let update = Update { done: index + 1, total: W211.len(), found: Some(Arc::new(found)), ..Default::default() };
        let _ = window.emit("module-scan-update", update);
        // Nothing at all from the first few: the rest won't either.
        if index == 3 && !answered {
            return Some("No control unit answered. Is the ignition on?");
        }
    }
    None
}
