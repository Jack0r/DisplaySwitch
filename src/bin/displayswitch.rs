//! Tray-App ohne Konsolenfenster. Mit einem Profilnamen als Argument wird still umgeschaltet
//! (für Verknüpfungen, Stream Deck usw.); nur Fehler erscheinen als Meldung.
#![windows_subsystem = "windows"]

use displayswitch::commands::{self, Command};
use displayswitch::{profile, tray, ui};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let config_path = profile::default_config_path();
    let code = match commands::parse(&args) {
        Ok(None) => tray::run(),
        Ok(Some(Command::Apply(name))) => match commands::apply_by_name(&config_path, &name) {
            Ok((_, previous)) => {
                let seconds = profile::load(&config_path).map(|c| c.confirm_revert_seconds).unwrap_or(0);
                match ui::confirm_or_revert(previous.as_ref(), seconds) {
                    Some(Err(e)) => {
                        ui::message_box(&e, true);
                        1
                    }
                    _ => 0,
                }
            }
            Err(e) => {
                ui::message_box(e.message(), true);
                e.exit_code()
            }
        },
        // Ausgabe-Befehle: Ergebnis als Meldung zeigen (in Skripten besser displayswitch-cli).
        Ok(Some(cmd)) => match commands::execute(&cmd, &config_path) {
            Ok(text) => {
                ui::message_box(&text, false);
                0
            }
            Err(e) => {
                ui::message_box(e.message(), true);
                e.exit_code()
            }
        },
        Err(e) => {
            ui::message_box(e.message(), true);
            e.exit_code()
        }
    };
    std::process::exit(code);
}
