//! Konsolen-Variante für Skripte: Ausgaben erscheinen in der Konsole, der Rückgabewert wird
//! gesetzt. Fragt nie „Behalten?“ (Skripte sollen nicht hängen).

use displayswitch::{commands, profile};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match commands::parse(&args) {
        Ok(None) => {
            println!("{}", commands::USAGE);
            return ExitCode::from(2);
        }
        Ok(Some(cmd)) => commands::execute(&cmd, &profile::default_config_path()),
        Err(e) => Err(e),
    };
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}", e.message());
            ExitCode::from(e.exit_code() as u8)
        }
    }
}
