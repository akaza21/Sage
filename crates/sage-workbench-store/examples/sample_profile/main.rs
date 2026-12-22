mod profile;
mod turn;

use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = match arguments.as_slice() {
        [command, folder] if command == "create" => profile::create(Path::new(folder)),
        [command, folder] if command == "ask" => profile::ask(Path::new(folder)),
        _ => Err("usage: sample_profile <create|ask> <folder>".into()),
    };
    match result {
        Ok(done) => {
            let _ = writeln!(std::io::stdout(), "{done}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "{error}");
            ExitCode::FAILURE
        }
    }
}
