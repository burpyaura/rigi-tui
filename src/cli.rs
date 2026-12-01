//! CLI argument parsing — testable, TUI se independent.

use crate::player::Backend;

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Normal TUI run.
    Run {
        player: Option<Backend>,
    },
    /// `--selftest` (+ optional `--json`).
    Selftest {
        json: bool,
    },
    /// `--version`
    Version,
    /// `--help`
    Help,
    /// Invalid input — message user ko dikhana hai.
    Error(String),
}

pub fn parse(args: &[String]) -> Command {
    let mut player: Option<Backend> = None;
    let mut selftest = false;
    let mut json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--version" | "-V" => return Command::Version,
            "--help" | "-h" => return Command::Help,
            "--selftest" => selftest = true,
            "--json" => json = true,
            "--player" => {
                i += 1;
                let v = args.get(i).cloned().unwrap_or_default();
                match Backend::from_str(&v) {
                    Some(b) => player = Some(b),
                    None => return Command::Error(format!("Unknown player backend: {}", v)),
                }
            }
            other => return Command::Error(format!("Unknown argument: {}", other)),
        }
        i += 1;
    }

    if selftest {
        Command::Selftest { json }
    } else {
        Command::Run { player }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_version_and_help() {
        assert_eq!(parse(&v(&["--version"])), Command::Version);
        assert_eq!(parse(&v(&["-V"])), Command::Version);
        assert_eq!(parse(&v(&["--help"])), Command::Help);
        assert_eq!(parse(&v(&["-h"])), Command::Help);
    }

    #[test]
    fn parses_player_override() {
        assert_eq!(
            parse(&v(&["--player", "x11"])),
            Command::Run {
                player: Some(Backend::X11)
            }
        );
        assert_eq!(parse(&v(&[])), Command::Run { player: None });
    }

    #[test]
    fn rejects_unknown_player_and_args() {
        assert!(matches!(parse(&v(&["--player", "nope"])), Command::Error(_)));
        assert!(matches!(parse(&v(&["--bogus"])), Command::Error(_)));
        // Missing value for --player
        assert!(matches!(parse(&v(&["--player"])), Command::Error(_)));
    }

    #[test]
    fn parses_selftest_with_json() {
        assert_eq!(parse(&v(&["--selftest"])), Command::Selftest { json: false });
        assert_eq!(
            parse(&v(&["--selftest", "--json"])),
            Command::Selftest { json: true }
        );
    }
}
