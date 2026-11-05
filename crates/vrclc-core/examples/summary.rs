//! Prints what VRC-LC reads from your newest VRChat log.
//!
//! cargo run -p vrclc-core --example summary

use vrclc_core::{LogTail, Session, find_vrchat, parse_line};

fn main() {
    let installs = find_vrchat();
    let Some(install) = installs.first() else {
        eprintln!("No VRChat Proton prefix found.");
        std::process::exit(1);
    };
    println!("Prefix: {}", install.prefix.display());
    let Some(log) = install.latest_log() else {
        eprintln!("No VRChat logs in {}", install.log_dir().display());
        std::process::exit(1);
    };
    println!("Log:    {}", log.display());

    let mut session = Session::new();
    let lines = LogTail::new(&log).poll().expect("read log");
    let mut events = 0;
    for ev in lines.iter().filter_map(|l| parse_line(l)) {
        events += 1;
        session.apply(&ev);
    }
    println!("Lines:  {}, tracked events: {events}\n", lines.len());

    for inst in &session.instances {
        println!(
            "{}  {}  ({}, region {})",
            inst.joined_at.format("%Y-%m-%d %H:%M"),
            inst.world_name.as_deref().unwrap_or("<unknown world>"),
            inst.location.access,
            inst.location.region.as_deref().unwrap_or("?"),
        );
        for p in &inst.players {
            println!("    {}  {}", p.joined_at.format("%H:%M:%S"), p.name);
        }
    }
}
