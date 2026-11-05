//! Checks that backing up and restoring VRChat's settings round-trips on a user.reg file.
//! Reads the given file only; writes nothing.
//! cargo run -p vrclc-core --example prefs_check -- <copy of user.reg>
fn main() {
    let path = std::env::args().nth(1).expect("path to a user.reg copy");
    let text = std::fs::read_to_string(&path).expect("read");
    let b = vrclc_core::playerprefs::backup(&text, "check").expect("VRChat section");
    println!("settings in backup: {}", b.entries.len());
    let restored = vrclc_core::playerprefs::restore(&text, &b).expect("restore");
    println!("restore of an unchanged file gives the same file: {}", restored == text);
}
