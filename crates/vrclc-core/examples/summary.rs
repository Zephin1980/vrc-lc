//! Prints what VRC-LC reads from your VRChat logs, without touching the history database.
//!
//! cargo run -p vrclc-core --example summary

use vrclc_core::{History, Recorder, find_vrchat};

fn main() {
    let Some(install) = find_vrchat().into_iter().next() else {
        eprintln!("No VRChat Proton prefix found.");
        std::process::exit(1);
    };
    println!("Prefix: {}", install.prefix.display());
    println!("Logs:   {}", install.log_files().len());

    let mut rec = Recorder::new(History::open_in_memory().expect("in-memory database"), install);
    let events = rec.sync().expect("import logs");
    println!("Tracked events: {events}\n");

    for inst in rec.history.recent_instances(50).expect("read history") {
        println!(
            "{}  {}  ({}, region {})",
            inst.joined_at.format("%Y-%m-%d %H:%M"),
            inst.world_name.as_deref().unwrap_or("<unknown world>"),
            inst.location.access,
            inst.location.region.as_deref().unwrap_or("?"),
        );
        for p in rec.history.players(inst.id, false).expect("read players") {
            println!("    {}  {}", p.joined_at.format("%H:%M:%S"), p.name);
        }
    }
}
