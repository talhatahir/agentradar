use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use clap::builder::PossibleValuesParser;
use clap::{Parser, Subcommand};

use agentradar::config::{self, Settings, Theme};
use agentradar::poller::{unix_now, Collector, Poller, Schedule, TRIGGER_GAP};
use agentradar::sources::agents::Source;
use agentradar::sources::{ports, statusline};
use agentradar::{app, bench, capture, demo, doctor, setup, table};

/// A radar for your coding agents: a terminal dashboard of running agent
/// sessions.
#[derive(Parser)]
#[command(name = "agentradar", version, about, long_about = None)]
struct Cli {
    /// Print the sessions table once and exit (hidden: the tests use it)
    #[arg(long, conflicts_with = "json", hide = true)]
    once: bool,

    /// Print the merged session data as JSON and exit (hidden: the tests
    /// use it)
    #[arg(long, hide = true)]
    json: bool,

    /// Seconds between reads of the session list [default: 10, or the
    /// config file's `interval`]
    #[arg(long, value_name = "SECONDS",
          value_parser = clap::value_parser!(u64).range(2..=3600))]
    interval: Option<u64>,

    /// Colours of the dashboard [default: default, or the config file's
    /// `theme`]
    #[arg(long, value_name = "THEME",
          value_parser = PossibleValuesParser::new(Theme::NAMES))]
    theme: Option<String>,

    /// Show invented sessions instead of real ones. Reads nothing and
    /// starts no program
    #[arg(long, conflicts_with_all = ["agents_file", "ports_file", "status_dir"])]
    demo: bool,

    /// Also read the session list early when a session's files or activity
    /// change (experimental)
    #[arg(long, hide = true)]
    adaptive: bool,

    /// Read the session list from a file instead of running the agent CLI
    #[arg(long, value_name = "FILE", global = true)]
    agents_file: Option<PathBuf>,

    /// Folder of saved status line payloads [default: the state folder]
    #[arg(long, value_name = "DIR", global = true)]
    status_dir: Option<PathBuf>,

    /// Read listening ports from saved `lsof -F pcn` output instead of
    /// running `lsof`
    #[arg(long, value_name = "FILE", global = true, hide = true)]
    ports_file: Option<PathBuf>,

    /// The config file to read [default: ~/.config/agentradar/config.toml]
    #[arg(long, value_name = "FILE", global = true, hide = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Check every data source and report anything unexpected
    Doctor,
    /// Save the status line payload on standard input, and pass it on
    Statusline {
        /// Print a short status line instead of passing the payload on
        #[arg(long)]
        render: bool,
    },
    /// Turn on status line capture by changing one value in the agent CLI's
    /// settings
    Setup {
        /// Show the change without making it
        #[arg(long)]
        dry_run: bool,
        /// Make the change without asking
        #[arg(long)]
        yes: bool,
        /// The agentradar binary the status line should run [default: this one]
        #[arg(long, value_name = "PATH", hide = true)]
        binary: Option<PathBuf>,
    },
    /// Undo `setup`
    Uninstall {
        /// Show the change without making it
        #[arg(long)]
        dry_run: bool,
        /// Make the change without asking
        #[arg(long)]
        yes: bool,
    },
    /// Measure what the sources cost and how polling schedules compare
    #[command(hide = true)]
    Bench {
        #[command(subcommand)]
        what: Bench,
    },
}

#[derive(Subcommand)]
enum Bench {
    /// Time each source on its own
    Costs {
        #[arg(long, default_value_t = 30)]
        rounds: usize,
    },
    /// Read everything once a second and log what was seen
    Record {
        #[arg(long, default_value_t = 300)]
        seconds: u64,
        /// File to write. It will hold session ids: keep it out of git.
        #[arg(long, value_name = "FILE")]
        out: PathBuf,
    },
    /// Compare polling schedules against a recording
    Replay {
        #[arg(value_name = "FILE")]
        recording: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(Command::Statusline { render }) = cli.command {
        return statusline(cli.status_dir, render);
    }
    match run(cli) {
        Ok(code) => code,
        Err(error) => {
            let message = agentradar::format::printable(&format!("{error:#}"));
            eprintln!("agentradar: {message}");
            ExitCode::FAILURE
        }
    }
}

/// The status line filter. It runs on every status line update, so it does
/// only this, always exits 0 and never writes to standard error.
fn statusline(status_dir: Option<PathBuf>, render: bool) -> ExitCode {
    std::panic::set_hook(Box::new(|_| {}));
    let dir = status_dir.or_else(statusline::status_dir);
    let _ = std::panic::catch_unwind(|| {
        capture::run(
            dir.as_deref(),
            render,
            &mut io::stdin().lock(),
            &mut io::stdout().lock(),
        );
    });
    ExitCode::SUCCESS
}

/// The agent CLI's user settings file, from the environment.
fn settings_path() -> Option<PathBuf> {
    setup::settings_path(
        std::env::var_os("CLAUDE_CONFIG_DIR"),
        std::env::var_os("HOME"),
    )
}

fn setup_options(binary: Option<PathBuf>, dry_run: bool, yes: bool) -> Result<setup::Options> {
    let settings = settings_path()
        .context("cannot work out the agent CLI's settings file: set HOME or CLAUDE_CONFIG_DIR")?;
    let state_dir =
        statusline::state_dir().context("cannot work out the state folder: set HOME")?;
    let binary = match binary {
        Some(path) => {
            std::path::absolute(&path).with_context(|| format!("resolving {}", path.display()))?
        }
        None => std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .context("finding the agentradar binary")?,
    };
    Ok(setup::Options {
        settings,
        state_dir,
        binary,
        dry_run,
        yes,
        now: unix_now(),
    })
}

/// Where listening ports come from. A saved session list holds processes
/// of another machine or time, so live ports are not read against it
/// unless a saved ports list is given too.
fn ports_source(ports_file: Option<PathBuf>, saved_list: bool) -> Option<ports::Source> {
    match ports_file {
        Some(file) => Some(ports::Source::File(file)),
        None if saved_list => None,
        None => Some(ports::Source::Lsof(ports::locate(
            std::env::var_os("PATH").as_deref(),
        ))),
    }
}

/// The config file: the one given with `--config`, else the default place.
fn config_path(given: Option<PathBuf>) -> Option<PathBuf> {
    given.or_else(|| {
        config::path(
            std::env::var_os("XDG_CONFIG_HOME").as_deref(),
            std::env::var_os("HOME").as_deref(),
        )
    })
}

/// Combine flags, the config file and defaults. A config file that cannot
/// be used stops the program with one line naming it. Also gives a line to
/// show on the dashboard when the file names a theme this version does not
/// know.
fn settings(
    path: Option<&std::path::Path>,
    interval: Option<u64>,
    theme: Option<&str>,
) -> Result<(Settings, Option<String>)> {
    let file = match path {
        Some(path) => config::load(path)
            .map_err(|problem| anyhow!("config file {}: {problem}", doctor::tilde(path)))?,
        None => None,
    };
    let settings = config::resolve(file.as_ref(), interval, theme.and_then(Theme::parse));
    let warning = file
        .as_ref()
        .and_then(|file| file.unknown_theme.as_deref())
        .filter(|_| theme.is_none())
        .map(|name| {
            format!(
                "the config file's theme {name:?} is not known, so {} is used; press t to pick one",
                settings.theme
            )
        });
    Ok((settings, warning))
}

fn run(cli: Cli) -> Result<ExitCode> {
    if cli.demo && cli.command.is_some() {
        bail!("--demo works only with the dashboard");
    }
    if let Some(given) = &cli.config {
        if !given.is_file() {
            bail!("config file {} does not exist", given.display());
        }
    }
    let ports = ports_source(cli.ports_file, cli.agents_file.is_some());
    let saved_list = cli.agents_file.is_some();
    let config = config_path(cli.config);
    let agents = cli.agents_file.map_or(Source::Cli, Source::File);
    let default_status_dir = cli.status_dir.is_none();
    let status_dir = cli.status_dir.or_else(statusline::status_dir);

    match cli.command {
        Some(Command::Statusline { render }) => Ok(statusline(status_dir, render)),
        Some(Command::Setup {
            dry_run,
            yes,
            binary,
        }) => {
            let options = setup_options(binary, dry_run, yes)?;
            let done = setup::setup(&options, &mut io::stdin().lock(), &mut io::stdout().lock())?;
            Ok(if done {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Some(Command::Uninstall { dry_run, yes }) => {
            let options = setup_options(None, dry_run, yes)?;
            let done =
                setup::uninstall(&options, &mut io::stdin().lock(), &mut io::stdout().lock())?;
            Ok(if done {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Some(Command::Doctor) => {
            let extra = doctor::Extra {
                ports: match ports {
                    Some(source) => doctor::PortsCheck::Read(source),
                    None if saved_list => doctor::PortsCheck::SavedList,
                    None => doctor::PortsCheck::Skip,
                },
                config: config.map_or(doctor::ConfigCheck::NoHome, doctor::ConfigCheck::At),
            };
            let outcome = doctor::run_with(
                &doctor::Options {
                    agents,
                    status_dir,
                    settings: settings_path(),
                    binary: std::env::current_exe().ok(),
                },
                &extra,
            );
            emit(&outcome.text)?;
            Ok(if outcome.problems == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Some(Command::Bench { what }) => {
            let report = match what {
                Bench::Costs { rounds } => bench::costs(agents, status_dir, ports, rounds),
                Bench::Record { seconds, out } => bench::record(agents, status_dir, seconds, &out)
                    .with_context(|| format!("recording to {}", out.display()))?,
                Bench::Replay { recording } => bench::replay(&recording)
                    .with_context(|| format!("reading {}", recording.display()))?,
            };
            emit(&report)?;
            Ok(ExitCode::SUCCESS)
        }
        None if cli.once || cli.json => {
            let (settings, _) = settings(config.as_deref(), cli.interval, cli.theme.as_deref())?;
            let now = unix_now();
            let snapshot = if cli.demo {
                demo::snapshot(now)
            } else {
                let mut collector = Collector::new(agents, status_dir);
                // `panels.ports = false` turns the reads off, not only
                // what is drawn.
                if let Some(source) = ports.filter(|_| settings.panels.ports) {
                    collector.enable_ports(source);
                }
                collector.poll_agents()?;
                collector.enable_login();
                collector.poll_login();
                collector.sample_local();
                // Ports are optional: without them the column stays hidden.
                let _ = collector.poll_ports();
                collector.snapshot()
            };
            if cli.json {
                let mut text = serde_json::to_string_pretty(&snapshot)?;
                text.push('\n');
                emit(&text)?;
            } else {
                emit(&table::render_plain(&snapshot, now))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        None => {
            let (settings, warning) =
                settings(config.as_deref(), cli.interval, cli.theme.as_deref())?;
            let baseline = Duration::from_secs(settings.interval);
            let schedule = if cli.adaptive {
                Schedule::Adaptive {
                    baseline,
                    gap: TRIGGER_GAP.min(baseline),
                }
            } else {
                Schedule::Fixed { every: baseline }
            };
            // The same ports reader checks a port again before it is stopped.
            let ports = ports.filter(|_| settings.panels.ports && !cli.demo);
            let poller = if cli.demo {
                need_terminal()?;
                Poller::spawn_demo().context("starting the demo")?
            } else {
                // Find out whether the session list can be read at all
                // before taking over the screen, so a missing or too-old
                // agent CLI is reported in plain text.
                let mut collector = Collector::new(agents, status_dir);
                // Old payload files are cleared out only from the default
                // folder; one given on the command line may hold fixtures.
                if default_status_dir {
                    collector.enable_pruning();
                }
                if let Some(source) = ports.clone() {
                    collector.enable_ports(source);
                }
                collector.enable_login();
                collector.poll_agents()?;
                need_terminal()?;
                Poller::spawn(collector, schedule).context("starting the poller")?
            };
            let options = app::Options {
                schedule,
                settings,
                no_color: no_color(),
                ports,
                demo: cli.demo,
                config: config.clone(),
                truecolor: truecolor(),
                notice: warning,
            };
            app::run(poller, options).context("running the dashboard")?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// Whether the terminal says it shows 24-bit colour.
fn truecolor() -> bool {
    config::truecolor(std::env::var_os("COLORTERM").as_deref())
}

/// Whether the user asked for no colour with `NO_COLOR`.
fn no_color() -> bool {
    config::no_color(std::env::var_os("NO_COLOR").as_deref())
}

fn need_terminal() -> Result<()> {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        bail!("the dashboard needs a terminal");
    }
    Ok(())
}

/// Write to standard output. A reader that stops early, as `head` does, is
/// not an error.
fn emit(text: &str) -> Result<()> {
    let mut stdout = io::stdout().lock();
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(error.into()),
        _ => Ok(()),
    }
}
