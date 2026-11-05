//! Brings the history database up to date with the logs on disk and prints the newest
//! instances. The same import the app does at startup, without opening a window.
//! cargo run -p vrclc-core --example whereami
use vrclc_core::{History, Recorder, find_vrchat};
fn main() {
    let path = History::default_path().expect("home folder");
    let history = History::open(&path).expect("open history");
    let mut rec = match find_vrchat().into_iter().next() {
        Some(install) => Recorder::new(history, install),
        None => panic!("VRChat not found"),
    };
    println!("imported {} events", rec.sync().expect("import"));
    let key = rec.current_log_key().unwrap_or_default();
    match rec.history.current_instance(&key).unwrap() {
        Some(v) => println!("current: {} ({}), {} players here", v.world_name.unwrap_or_default(), v.location.access, rec.history.players(v.id, true).unwrap().len()),
        None => println!("current: none"),
    }
    for v in rec.history.recent_instances(6).unwrap() {
        println!("{}  left={:?}  {}  {}", v.joined_at, v.left_at, v.world_name.unwrap_or_default(), v.location.access);
    }
}
