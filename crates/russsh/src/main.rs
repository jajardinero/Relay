//! RusSSH: an SSH client with a vault of hosts and keys, built on GPUI Kit.

use clap::Parser;
use russsh::{APP_ID, APP_NAME, app, store, ui};
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{EnvFilter, fmt};

#[derive(Parser, Debug)]
#[command(version, about = "An SSH client with a vault of hosts and keys")]
struct Cli {
    /// Connect right away, e.g. `deploy@web-1`, `10.0.0.5:2222` or `[::1]:22`.
    target: Option<String>,
    /// Port, like `ssh -p`.
    #[arg(short, long)]
    port: Option<u16>,
    /// User name, like `ssh -l`.
    #[arg(short = 'l', long = "login")]
    user: Option<String>,
}

fn init_logging() -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new("info,russsh=debug,russh=warn,wgpu_core=warn,wgpu_hal=warn,naga=warn")
    });
    let stderr = fmt::layer().with_writer(std::io::stderr);

    let dir = store::paths::log_dir();
    let (file, guard) = match std::fs::create_dir_all(&dir) {
        Ok(()) => {
            let (writer, guard) =
                tracing_appender::non_blocking(tracing_appender::rolling::daily(dir, "russsh.log"));
            (
                Some(fmt::layer().with_writer(writer).with_ansi(false)),
                Some(guard),
            )
        }
        Err(_) => (None, None),
    };
    tracing_subscriber::registry()
        .with(filter)
        .with(stderr)
        .with(file)
        .init();
    guard
}

fn main() {
    let cli = Cli::parse();
    let _guard = init_logging();

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info.location().map(|l| l.to_string()).unwrap_or_default();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        tracing::error!(%location, %message, "panic");
        default_hook(info);
    }));

    let launch = match cli.target.as_deref() {
        None => None,
        Some(text) => match store::hosts::parse_target(text) {
            Some(mut target) => {
                target.user = cli.user.or(target.user);
                target.port = cli.port.or(target.port);
                Some(ui::LaunchRequest { target })
            }
            None => {
                eprintln!("{APP_ID}: can't parse \"{text}\" as [user@]host[:port]");
                std::process::exit(2);
            }
        },
    };

    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting {APP_NAME}");
    app::run(launch);
}
