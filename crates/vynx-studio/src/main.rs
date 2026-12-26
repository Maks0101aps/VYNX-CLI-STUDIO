use std::path::PathBuf;

fn main() {
    let project_arg = parse_project_arg();
    if let Err(err) = vynx_studio::run(project_arg) {
        eprintln!("Ошибка запуска VYNX Studio: {err}");
        std::process::exit(1);
    }
}

/// Необязательный аргумент: `vynx-studio [путь-к-проекту]` или `--project <путь>`.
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
