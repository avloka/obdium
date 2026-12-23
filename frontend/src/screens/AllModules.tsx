import { useEffect, useState } from "react";
import { emit, listen } from "../tauri";

interface Fault {
  code: string;
  status: string;
  description: string | null;
}

interface Found {
  name: string;
  address: string;
  part: string;
  faults: Fault[] | null;
  answered: boolean;
}

interface Update {
  done: number;
  total: number;
  found: Found | null;
  finished: boolean;
  problem: string | null;
}

interface Scan {
  running: boolean;
  done: number;
  total: number;
  found: Found[];
  problem: string | null;
}

// Kept outside the component, so leaving the screen doesn't lose a scan.
let scan: Scan = { running: false, done: 0, total: 0, found: [], problem: null };
let watching: () => void = () => {};

listen<Update>("module-scan-update", (update) => {
  scan = {
    running: !update.finished,
    done: update.finished ? scan.done : update.done,
    total: update.total,
    found: update.found ? [...scan.found, update.found] : scan.found,
    problem: update.problem,
  };
  watching();
});

/** The fault memory of every control unit, not only the emissions codes. */
export function AllModules({ canScan }: { canScan: boolean }) {
  const [, redraw] = useState(0);
  useEffect(() => {
    watching = () => redraw((n) => n + 1);
    return () => {
      watching = () => {};
    };
  }, []);

  const start = () => {
    scan = { running: true, done: 0, total: 0, found: [], problem: null };
    redraw((n) => n + 1);
    emit("module-scan");
  };

  const faulty = scan.found.filter((unit) => unit.faults?.length);
  const clean = scan.found.filter((unit) => unit.faults?.length === 0);
  const unread = scan.found.filter((unit) => unit.faults === null);
  const count = faulty.reduce((sum, unit) => sum + unit.faults!.length, 0);

  return (
    <div className="dtc-lookup-head">
      <div className="dtc-section-title">ALL CONTROL UNITS (W211)</div>
      <p>Reads only. Nothing is cleared or changed. Takes about half a minute.</p>
      <button className="btn" disabled={!canScan && !scan.running} onClick={scan.running ? () => emit("stop-module-scan") : start}>
        {scan.running ? `Stop (${scan.done}/${scan.total || "…"})` : "Scan all units"}
      </button>
      {scan.problem && <p>{scan.problem}</p>}
      {scan.found.length > 0 && !scan.running && (
        <p>
          {count} fault{count === 1 ? "" : "s"} in {faulty.length} unit{faulty.length === 1 ? "" : "s"}. {clean.length} without faults
          {unread.length > 0 && `, ${unread.length} not read`}.
        </p>
      )}
      {faulty.map((unit) => (
        <p key={unit.address}>
          <strong>{unit.name}</strong> · {unit.part}
          {unit.faults!.map((fault) => (
            <span key={fault.code} style={{ display: "block" }}>
              {fault.code} · {fault.status} · {fault.description ?? "No description yet"}
            </span>
          ))}
        </p>
      ))}
      {unread.length > 0 && <p>Not read: {unread.map((unit) => unit.name + (unit.answered ? " (refused)" : "")).join(", ")}</p>}
      {clean.length > 0 && <p>No faults: {clean.map((unit) => unit.name).join(", ")}</p>}
    </div>
  );
}
