#![forbid(unsafe_code)]
//! SigmaOS-fan-control CLI — hwmon fan control.
//!
//!   fanctl list                 Fans + temps across hwmon chips
//!   fanctl get FAN              RPM, pwm, mode for one fan
//!   fanctl set FAN PCT          Set duty cycle 0-100 (manual mode)
//!   fanctl mode FAN MODE        Set pwm mode (auto|manual|off|max|full-speed)
//!   fanctl temps                Temperature sensors
//!   fanctl watch [SEC]          Poll RPM/temps (default 2s)
//!
//! FAN spec: "chip:index", "chip:label", label, or bare index.
//! Env: SIGMAOS_SYSFS_ROOT (default /sys).

use std::process::ExitCode;
use std::time::Duration;

use fan_control::{fans, find_fan, temps, PwmMode};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-fan-control: {msg}");
    ExitCode::FAILURE
}

const USAGE: &str = "usage: sigmaos-fan-control <command>\n\
         \n\
         commands:\n\
         \x20 list\n\
         \x20 get FAN\n\
         \x20 set FAN PCT\n\
         \x20 mode FAN MODE\n\
         \x20 temps\n\
         \x20 watch [SEC]";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn fan_label(f: &fan_control::Fan) -> String {
    match &f.label {
        Some(l) => format!("{}:{} ({})", f.chip, f.index, l),
        None => format!("{}:{}", f.chip, f.index),
    }
}

fn mode_from(s: &str) -> Option<PwmMode> {
    Some(match s {
        "full-speed" | "full" | "0" => PwmMode::FullSpeed,
        "manual" | "1" => PwmMode::Manual,
        "auto" | "2" => PwmMode::Auto,
        "auto-temp" | "3" => PwmMode::AutoTemp,
        "off" | "4" => PwmMode::Off,
        "max" | "5" => PwmMode::Max,
        _ => return None,
    })
}

fn print_fan(f: &fan_control::Fan) {
    let rpm = f
        .rpm()
        .map(|r| r.to_string())
        .unwrap_or_else(|| "n/a".into());
    let pwm = f
        .pwm_value()
        .zip(f.pwm_mode())
        .map(|(v, m)| format!("{}/{} {}", v, f.pwm_max(), m.name()))
        .unwrap_or_else(|| "n/a".into());
    println!("{}\t{} rpm\tpwm {}", fan_label(f), rpm, pwm);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        help();
    }
    match args[0].as_str() {
        "list" => {
            let fs = fans();
            if fs.is_empty() {
                println!("no fans found");
                return ExitCode::from(1);
            }
            for f in &fs {
                print_fan(f);
            }
            ExitCode::SUCCESS
        }
        "get" => {
            let Some(spec) = args.get(1) else { usage() };
            match find_fan(spec) {
                Ok(f) => {
                    print_fan(&f);
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "set" => {
            if args.len() < 3 {
                usage();
            }
            let pct: u32 = match args[2].parse() {
                Ok(v) => v,
                Err(_) => return fail(format_args!("bad percent '{}'", args[2])),
            };
            match find_fan(&args[1]) {
                Ok(f) => match f.set_percent(pct) {
                    Ok(()) => {
                        println!("{} → {}%", fan_label(&f), pct);
                        ExitCode::SUCCESS
                    }
                    Err(e) => fail(e),
                },
                Err(e) => fail(e),
            }
        }
        "mode" => {
            if args.len() < 3 {
                usage();
            }
            let Some(m) = mode_from(&args[2]) else {
                return fail(format_args!("unknown mode '{}'", args[2]));
            };
            match find_fan(&args[1]) {
                Ok(f) => match f.set_mode(m) {
                    Ok(()) => {
                        println!("{} → {}", fan_label(&f), m.name());
                        ExitCode::SUCCESS
                    }
                    Err(e) => fail(e),
                },
                Err(e) => fail(e),
            }
        }
        "temps" => {
            let ts = temps();
            if ts.is_empty() {
                println!("no temperature sensors");
                return ExitCode::from(1);
            }
            for t in ts {
                let label = t
                    .label
                    .clone()
                    .unwrap_or_else(|| format!("temp{}", t.index));
                let temp = t
                    .temp_c()
                    .map(|c| format!("{c:.1}°C"))
                    .unwrap_or_else(|| "n/a".into());
                println!("{}:{}\t{}\t{}", t.chip, t.index, label, temp);
            }
            ExitCode::SUCCESS
        }
        "watch" => {
            let secs: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(2);
            loop {
                let fs = fans();
                for f in &fs {
                    let rpm = f
                        .rpm()
                        .map(|r| r.to_string())
                        .unwrap_or_else(|| "n/a".into());
                    println!("{}\t{} rpm", fan_label(f), rpm);
                }
                for t in temps() {
                    if let Some(c) = t.temp_c() {
                        println!("{}:{}\t{:.1}°C", t.chip, t.index, c);
                    }
                }
                std::thread::sleep(Duration::from_secs(secs));
            }
        }
        _ => usage(),
    }
}
