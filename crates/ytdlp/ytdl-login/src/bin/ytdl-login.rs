//! Dedicated login helper.
//!
//! Opens the WebView login window, writes the resulting session cookies to a
//! Netscape `cookies.txt` file, and exits. Running this as a separate process
//! keeps GTK/WebKitGTK out of the main application and prevents closing the
//! login window from terminating the host application.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut output = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" | "--output" => {
                let Some(path) = args.next() else {
                    eprintln!("erreur : --output attend un chemin de fichier");
                    return ExitCode::from(2);
                };
                output = Some(PathBuf::from(path));
            }
            "-h" | "--help" => {
                println!("Usage : ytdl-login <cookies.txt>");
                println!("        ytdl-login --output <cookies.txt>");
                return ExitCode::SUCCESS;
            }
            _ if output.is_none() => output = Some(PathBuf::from(arg)),
            _ => {
                eprintln!("erreur : argument inattendu {arg:?}");
                return ExitCode::from(2);
            }
        }
    }

    let Some(output) = output else {
        eprintln!("Usage : ytdl-login <cookies.txt>");
        eprintln!("        ytdl-login --output <cookies.txt>");
        return ExitCode::from(2);
    };

    match ytdl_login::login_youtube() {
        Ok(auth) => match auth.save_to_file(&output) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Impossible d'écrire {} : {error}", output.display());
                ExitCode::from(1)
            }
        },
        Err(error) => {
            eprintln!("Connexion échouée : {error}");
            ExitCode::from(1)
        }
    }
}
