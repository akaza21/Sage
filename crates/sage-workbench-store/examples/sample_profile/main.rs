mod profile;
mod scale;
mod turn;

use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = match arguments.as_slice() {
        [command, folder] if command == "create" => profile::create(Path::new(folder)),
        [command, folder] if command == "ask" => profile::ask(Path::new(folder)),
        [command, rest @ ..] if command == "scale" => scale::parse_and_run(rest),
        _ => Err("usage: sample_profile <create|ask|scale> <folder> [options]".into()),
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
