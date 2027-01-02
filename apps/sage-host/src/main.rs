//! `sage-host`: headless Sage host daemon, stdio proxy, and pairing CLI.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use sage_host::control::{make_way, query_status, request_stop};
use sage_host::daemon::{DaemonConfig, run_daemon};
use sage_host::pair::create_pairing_code;
use sage_host::resolve_profile_dir;
use sage_host::stdio_proxy::{DEFAULT_ON_DEMAND_IDLE_EXIT_SECS, run_stdio_proxy};
use sage_host_protocol::frame::PROTOCOL_VERSION;
use sage_host_protocol::id::RemoteServerKind;

enum Command {
    Daemon {
        profile_dir: Option<PathBuf>,
        idle_exit_secs: u64,
        started_by_us: bool,
        tailscale_loopback: Option<SocketAddr>,
    },
    StdioProxy {
        profile_dir: Option<PathBuf>,
        idle_exit_secs: u64,
    },
    Pair {
        profile_dir: Option<PathBuf>,
    },
    Status {
        profile_dir: Option<PathBuf>,
    },
    Stop {
        profile_dir: Option<PathBuf>,
        force: bool,
    },
    MakeWay {
        profile_dir: Option<PathBuf>,
        new_build: bool,
    },
    Version,
    Help,
}

fn usage_text() -> &'static str {
    "Usage: sage-host <--daemon|--stdio-proxy|--pair|--status|--stop|--make-way|--version|--help> [OPTIONS]\n\
     \n\
     Modes:\n\
       --daemon                 Run headless host daemon\n\
       --stdio-proxy            Bridge stdio frames to local daemon (starts on demand)\n\
       --pair                   Create a short-lived pairing code\n\
       --status                 Query daemon status JSON\n\
       --stop                   Request daemon shutdown\n\
       --make-way               Stop an idle daemon of an older version that Sage started\n\
       -V, --version            Print version and exit\n\
       -h, --help               Print this help and exit\n\
     \n\
     Options:\n\
       --profile-dir <DIR>      Override profile directory\n\
       --idle-exit-secs <SECS>  Auto-exit daemon after N idle seconds (0 = stay alive)\n\
       --started-by-proxy       Mark daemon as proxy-launched\n\
       --tailscale-loopback <ADDR>  Bind extra 127.0.0.1:<port> listener\n\
       --force                  Force stop with active clients or turns\n\
       --new-build              With --make-way: also stop one of this version"
}

fn parse_args() -> Result<Command, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return Err(
            "missing mode flag (--daemon, --stdio-proxy, --pair, --status, --stop, --make-way)"
                .into(),
        );
    }
    let mut mode: Option<&str> = None;
    let mut profile_dir: Option<PathBuf> = None;
    let mut idle_exit_secs: Option<u64> = None;
    let mut started_by_us = false;
    let mut force = false;
    let mut new_build = false;
    let mut tailscale_loopback: Option<SocketAddr> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--version" | "-V" => return Ok(Command::Version),
            "--help" | "-h" => return Ok(Command::Help),
            "--daemon" | "--stdio-proxy" | "--pair" | "--status" | "--stop" | "--make-way" => {
                if mode.is_some() {
                    return Err("multiple mode flags provided".into());
                }
                mode = Some(args[i].as_str());
            }
            "--profile-dir" => {
                i += 1;
                let val = args.get(i).ok_or("--profile-dir requires a value")?;
                profile_dir = Some(PathBuf::from(val));
            }
            "--idle-exit-secs" => {
                i += 1;
                let val = args.get(i).ok_or("--idle-exit-secs requires a value")?;
                let secs = val
                    .parse::<u64>()
                    .map_err(|_| "--idle-exit-secs must be a non-negative integer")?;
                idle_exit_secs = Some(secs);
            }
            "--started-by-proxy" => {
                started_by_us = true;
            }
            "--force" => {
                force = true;
            }
            "--new-build" => {
                new_build = true;
            }
            "--tailscale-loopback" => {
                i += 1;
                let val = args.get(i).ok_or("--tailscale-loopback requires a value")?;
                let addr: SocketAddr = val
                    .parse()
                    .map_err(|_| "--tailscale-loopback must be 127.0.0.1:<port>")?;
                if addr.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) {
                    return Err("--tailscale-loopback must bind strictly to 127.0.0.1".into());
                }
                tailscale_loopback = Some(addr);
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
        i += 1;
    }

    match mode {
        Some("--daemon") => Ok(Command::Daemon {
            profile_dir,
            idle_exit_secs: idle_exit_secs.unwrap_or(0),
            started_by_us,
            tailscale_loopback,
        }),
        Some("--stdio-proxy") => Ok(Command::StdioProxy {
            profile_dir,
            idle_exit_secs: idle_exit_secs.unwrap_or(DEFAULT_ON_DEMAND_IDLE_EXIT_SECS),
        }),
        Some("--pair") => Ok(Command::Pair { profile_dir }),
        Some("--status") => Ok(Command::Status { profile_dir }),
        Some("--stop") => Ok(Command::Stop { profile_dir, force }),
        Some("--make-way") => Ok(Command::MakeWay {
            profile_dir,
            new_build,
        }),
        _ => Err("missing mode flag".into()),
    }
}

#[cfg(windows)]
fn let_terminals_receive_ctrl_c() {
    // SAFETY: passes no callback. It only clears the inherited wish to ignore Ctrl+C, which every
    // program that the daemon starts would inherit too.
    unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0) };
}

#[expect(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "CLI entrypoint reports pairing codes, status JSON, and fatal errors to stdio"
)]
fn main() {
    if std::env::var_os("SAGE_HOST_DEBUG").is_some() {
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(std::io::stderr)
            .try_init();
    }
    let _ = sage_core::perf_trace::init_from_env();
    sage_browser::run_stdio_helper_if_requested();
    sage_acp_service::run_agents_mcp_bridge_if_requested();
    sage_acp_service::run_artifacts_mcp_bridge_if_requested();

    let cmd = match parse_args() {
        Ok(Command::Version) => {
            println!(
                "sage-host {} (protocol {PROTOCOL_VERSION})",
                env!("CARGO_PKG_VERSION")
            );
            return;
        }
        Ok(Command::Help) => {
            println!("{}", usage_text());
            return;
        }
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("sage-host: {err}");
            std::process::exit(2);
        }
    };

    if matches!(cmd, Command::Daemon { .. } | Command::StdioProxy { .. }) {
        sage_acp_core::look_for_installed_harnesses();
        // SAFETY: runs single-threaded at process startup before spawning worker threads.
        unsafe { sage_acp_core::complete_search_path() };
    }
    if matches!(cmd, Command::Daemon { .. }) && !sage_process::desktop::runs_on_the_desktop() {
        let (name, value) = sage_acp_core::ANTIGRAVITY_SIGN_IN_AS_FILE;
        // SAFETY: runs single-threaded at process startup before spawning worker threads.
        unsafe { std::env::set_var(name, value) };
    }

    #[cfg(windows)]
    if matches!(cmd, Command::Daemon { .. }) {
        let_terminals_receive_ctrl_c();
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("sage-host-main")
        .build()
        .unwrap_or_else(|err| {
            eprintln!("sage-host: failed to initialize async runtime: {err}");
            std::process::exit(1);
        });

    let exit_code = rt.block_on(async move {
        match cmd {
            Command::Daemon {
                profile_dir,
                idle_exit_secs,
                started_by_us,
                tailscale_loopback,
            } => {
                let dir = match resolve_profile_dir(profile_dir) {
                    Ok(dir) => dir,
                    Err(err) => {
                        eprintln!("sage-host: {}", err.public_message());
                        return 1;
                    }
                };
                let server_kind = if tailscale_loopback.is_some() {
                    RemoteServerKind::TailscaleServe
                } else if started_by_us {
                    RemoteServerKind::StdioProxy
                } else {
                    RemoteServerKind::Daemon
                };
                if let Err(err) = run_daemon(DaemonConfig {
                    profile_dir: dir,
                    idle_exit_secs,
                    started_by_us,
                    server_kind,
                    tailscale_loopback,
                })
                .await
                {
                    eprintln!("sage-host: {err}");
                    return 1;
                }
                0
            }
            Command::StdioProxy {
                profile_dir,
                idle_exit_secs,
            } => {
                let dir = match resolve_profile_dir(profile_dir) {
                    Ok(dir) => dir,
                    Err(err) => {
                        eprintln!("sage-host: {}", err.public_message());
                        return 1;
                    }
                };
                if let Err(err) = run_stdio_proxy(&dir, idle_exit_secs).await {
                    eprintln!("sage-host: {err}");
                    return 1;
                }
                0
            }
            Command::Pair { profile_dir } => {
                let dir = match resolve_profile_dir(profile_dir) {
                    Ok(dir) => dir,
                    Err(err) => {
                        eprintln!("sage-host: {}", err.public_message());
                        return 1;
                    }
                };
                match create_pairing_code(&dir) {
                    Ok(entry) => {
                        println!(
                            "{}",
                            serde_json::json!({
                                "code": entry.code,
                                "expiresAtMs": entry.expires_at_ms
                            })
                        );
                        0
                    }
                    Err(err) => {
                        eprintln!("sage-host: {err}");
                        1
                    }
                }
            }
            Command::Status { profile_dir } => {
                let dir = match resolve_profile_dir(profile_dir) {
                    Ok(dir) => dir,
                    Err(err) => {
                        eprintln!("sage-host: {}", err.public_message());
                        return 1;
                    }
                };
                match query_status(&dir).await {
                    Ok(status) => {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&status).unwrap_or_default()
                        );
                        0
                    }
                    Err(err) => {
                        eprintln!("sage-host: {err}");
                        1
                    }
                }
            }
            Command::Stop { profile_dir, force } => {
                let dir = match resolve_profile_dir(profile_dir) {
                    Ok(dir) => dir,
                    Err(err) => {
                        eprintln!("sage-host: {}", err.public_message());
                        return 1;
                    }
                };
                match request_stop(&dir, force).await {
                    Ok(()) => 0,
                    Err(err) => {
                        eprintln!("sage-host: {err}");
                        1
                    }
                }
            }
            Command::MakeWay {
                profile_dir,
                new_build,
            } => {
                let dir = match resolve_profile_dir(profile_dir) {
                    Ok(dir) => dir,
                    Err(err) => {
                        eprintln!("sage-host: {}", err.public_message());
                        return 1;
                    }
                };
                match make_way(&dir, new_build).await {
                    Ok(()) => 0,
                    Err(in_the_way) => {
                        eprintln!("sage-host: {in_the_way}");
                        in_the_way as i32
                    }
                }
            }
            Command::Version | Command::Help => unreachable!("handled before runtime init"),
        }
    });
    if sage_core::perf_trace::is_enabled() {
        let _ = sage_core::perf_trace::flush_global_report();
    }
    rt.shutdown_timeout(std::time::Duration::from_millis(500));
    std::process::exit(exit_code);
}
