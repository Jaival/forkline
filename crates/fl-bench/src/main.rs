//! Budget checker.
//!
//! - `fl-bench gpui [--app <exe>] [--data-dir <dir>] [--partial]`: start the
//!   GPUI app in bench mode, time process start to Inbox painted (`launch_ms`)
//!   and GPUI-ready to Inbox painted (`app_startup_ms`), and check the
//!   report against `bench/budgets-gpui.json`. `--partial` reports budgets no
//!   scenario measures yet instead of failing on them. The `gpui` word is
//!   optional.
//!
//! Each run also prints its conditions, which have no budget: the CPU speed
//! Windows gives a new background process against full speed (several times
//! slower: it runs on the efficiency cores), and whether the app window had
//! the foreground (GPUI caps an inactive window at 30 fps).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use serde::Deserialize;

#[derive(Deserialize)]
struct Report {
    marks: BTreeMap<String, f64>,
    durations: BTreeMap<String, Vec<f64>>,
}

/// Checked by `fl-sync`'s queue tests (enqueue never waits on the network),
/// not by the UI scenario.
const RUST_TESTED: &[&str] = &["optimistic_action_network_wait_ms"];

/// How often to look at which window has the foreground.
const FOREGROUND_SAMPLE: Duration = Duration::from_millis(20);

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args = args.strip_prefix(&["gpui".to_owned()]).unwrap_or(&args);
    gpui(args)
}

fn gpui(args: &[String]) -> anyhow::Result<()> {
    let mut app = PathBuf::from("target/release/forkline.exe");
    let mut data_dir = PathBuf::from("fake-data");
    let mut partial = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--app" => app = it.next().context("--app needs a path")?.into(),
            "--data-dir" => data_dir = it.next().context("--data-dir needs a path")?.into(),
            "--partial" => partial = true,
            other => bail!("unknown argument: {other} (usage: fl-bench [gpui] [--app <exe>] [--data-dir <dir>] [--partial])"),
        }
    }
    let out = std::env::temp_dir().join(format!("forkline-bench-{}.json", std::process::id()));
    let _ = fs::remove_file(&out);

    let default = cpu_probe_ms();
    fl_win::set_full_speed(true);
    let full = cpu_probe_ms();
    fl_win::set_full_speed(false);
    println!("cpu before launch: probe {default:.1} ms, at full speed {full:.1} ms");

    let started = epoch_ms();
    let mut child = Command::new(&app)
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--bench")
        .arg(&out)
        .spawn()
        .with_context(|| format!("start {} (build it with cargo build --release -p fl-app)", app.display()))?;
    // (when, app in front), until the report is written: the window closes
    // a little before the process ends.
    let mut front = Vec::new();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if !out.exists() {
            front.push((epoch_ms(), fl_win::foreground_pid() == Some(child.id())));
        }
        std::thread::sleep(FOREGROUND_SAMPLE);
    };
    if !status.success() {
        bail!("{} exited with {status}", app.display());
    }
    let mut report: Report = read_json(&out)?;
    let painted = *report.marks.get("inbox_painted").context("report is missing inbox_painted")?;
    let mut phases: Vec<_> = report.marks.iter().filter(|(_, t)| **t <= painted).collect();
    phases.sort_by(|a, b| a.1.total_cmp(b.1));
    let line: Vec<String> = phases.iter().map(|(k, t)| format!("{k} +{:.0}", *t - started)).collect();
    println!("launch phases (ms from spawn): {}", line.join(", "));
    println!("{}", foreground_line(&front, started, painted));
    report.durations.insert("launch_ms".into(), vec![painted - started]);
    // Forkline's own part: from GPUI calling our run callback to Inbox painted.
    let run = *report.marks.get("run_callback").context("report is missing run_callback")?;
    report.durations.insert("app_startup_ms".into(), vec![painted - run]);
    check(&report, &read_json(Path::new("bench/budgets-gpui.json"))?, partial)
}

/// Whether the app was in front from the first paint to the end of the run.
/// The window comes to the front up to about 100 ms after that paint.
fn foreground_line(samples: &[(f64, bool)], started: f64, painted: f64) -> String {
    let first = samples.iter().find(|(_, front)| *front);
    let Some((first, _)) = first else { return "foreground: never  NOT IN FRONT".into() };
    let run: Vec<bool> = samples.iter().filter(|(at, _)| *at >= painted).map(|(_, front)| *front).collect();
    let share = 100.0 * run.iter().filter(|front| **front).count() as f64 / run.len().max(1) as f64;
    let warn = if share < 95.0 { "  NOT IN FRONT" } else { "" };
    format!("foreground: from +{:.0} ms, {share:.0}% of the run after inbox_painted{warn}", first - started)
}

/// Time a fixed single-thread loop: how fast this process runs right now.
fn cpu_probe_ms() -> f64 {
    let start = Instant::now();
    let mut x = 0x9e37_79b9_7f4a_7c15_u64;
    for _ in 0..4_000_000 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    std::hint::black_box(x);
    start.elapsed().as_secs_f64() * 1000.0
}

/// Print every budget; fail on a miss, or on a missing value unless `partial`.
fn check(report: &Report, budgets: &BTreeMap<String, f64>, partial: bool) -> anyhow::Result<()> {
    let mut missed = Vec::new();
    for (key, &budget) in budgets {
        if RUST_TESTED.contains(&key.as_str()) {
            println!("{key}: checked by cargo tests");
            continue;
        }
        // `*_fps` budgets are minimums, the rest maximums.
        let is_min = key.ends_with("_fps");
        let rel = if is_min { "min" } else { "max" };
        let Some(&value) = report.durations.get(key).and_then(|v| v.first()) else {
            println!("{key}: not measured ({rel} {budget:.1})");
            if !partial {
                missed.push(key.as_str());
            }
            continue;
        };
        let ok = if is_min { value >= budget } else { value <= budget };
        println!("{key}: {value:.1} ({rel} {budget:.1}){}", if ok { "" } else { "  MISSED" });
        if !ok {
            missed.push(key.as_str());
        }
    }
    for (key, values) in &report.durations {
        if !budgets.contains_key(key)
            && let Some(value) = values.first()
        {
            println!("{key}: {value:.1} (no budget)");
        }
    }
    if !missed.is_empty() {
        bail!("missed budgets: {}", missed.join(", "));
    }
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> anyhow::Result<T> {
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))
}

fn epoch_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

#[cfg(test)]
mod tests {
    use super::foreground_line;

    #[test]
    fn a_run_that_lost_the_foreground_is_flagged() {
        let before_paint = [(10., false), (200., true)];
        let line = |run: &[(f64, bool)]| foreground_line(&[&before_paint[..], run].concat(), 0., 300.);
        assert_eq!(line(&[(310., true), (330., true)]), "foreground: from +200 ms, 100% of the run after inbox_painted");
        assert!(line(&[(310., true), (330., false)]).ends_with("50% of the run after inbox_painted  NOT IN FRONT"));
        assert_eq!(foreground_line(&[(10., false)], 0., 300.), "foreground: never  NOT IN FRONT");
    }
}
