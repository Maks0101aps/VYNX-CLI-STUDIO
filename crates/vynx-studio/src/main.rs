#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

fn main() {
    let project_arg = parse_project_arg();
    if let Err(err) = vynx_studio::run(project_arg) {
        eprintln!("Failed to launch VYNX Studio: {err}");
        std::process::exit(1);
    }
}

/// Optional argument: `vynx-studio [project-path]` or `--project <path>`.
fn parse_project_arg() -> Option<PathBuf> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--project" || arg == "-p" {
            if let Some(path) = args.next() {
                return Some(PathBuf::from(path));
            }
        } else if let Some(path) = arg.strip_prefix("--project=") {
            return Some(PathBuf::from(path));
        } else if !arg.starts_with('-') {
            return Some(PathBuf::from(arg));
        }
    }
    None
}
