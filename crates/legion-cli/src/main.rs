mod cli;
mod client;
mod commands;
mod format;

use std::process::ExitCode;

use clap::Parser;

use crate::cli::Cli;
use crate::client::{resolve_socket_target, IpcClient};

fn main() -> ExitCode {
    let cli = Cli::parse();
    let target = resolve_socket_target(cli.socket.as_deref());
    let mut client = IpcClient::new(target);

    match commands::execute(cli.command, &mut client) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("legion-cli: {err}");
            ExitCode::from(1)
        }
    }
}
