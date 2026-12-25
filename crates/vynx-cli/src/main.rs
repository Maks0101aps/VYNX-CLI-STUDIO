mod cli;
mod commands;
mod render;

use clap::Parser;
use std::io::IsTerminal;

#[tokio::main]
async fn main() {
    let cli = if std::env::args_os().len() == 1 && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
    {
        cli::Cli { command: cli::Command::Menu }
    } else {
        cli::Cli::parse()
    };
    match commands::dispatch(cli).await {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("Ошибка: {error}");
            std::process::exit(1);
        }
    }
}
