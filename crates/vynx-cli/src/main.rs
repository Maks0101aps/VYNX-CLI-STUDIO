mod cli;
mod commands;
mod render;

use clap::Parser;

#[tokio::main]
async fn main() {
    let cli = cli::Cli::parse();
    match commands::dispatch(cli).await {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("Ошибка: {error}");
            std::process::exit(1);
        }
    }
}
