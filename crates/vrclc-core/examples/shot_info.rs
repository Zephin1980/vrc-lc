//! Prints VRC-LC's metadata in a PNG, or with `--add-sample` adds sample metadata to it.
//! cargo run -p vrclc-core --example shot_info -- <file.png> [--add-sample]
use vrclc_core::screenshots::{ScreenshotInfo, ScreenshotPlayer, annotate_file, read_info};
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = std::path::Path::new(args.first().expect("a PNG path"));
    if args.iter().any(|a| a == "--add-sample") {
        let info = ScreenshotInfo {
            application: "VRC-LC".into(),
            world_name: "Sample".into(),
            players: vec![ScreenshotPlayer { id: "usr_sample".into(), name: "Sample Person".into() }],
            ..Default::default()
        };
        println!("added: {}", annotate_file(path, &info).expect("annotate"));
    }
    println!("{:?}", read_info(&std::fs::read(path).expect("read")));
}
