//! mozi-engine entry point.
//!
//! `ibus-daemon` spawns this process (see `data/mozi.xml`), it owns a
//! well-known name on the IBus bus and exports the factory. Everything else
//! happens over D-Bus; there is no socket and no separate daemon.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use clap::Parser;
use mozi_engine::ibus::{MoziFactory, ServiceIface, FACTORY_INTERFACES};
use mozi_engine::{bus, dict, BUS_NAME, FACTORY_PATH, VERSION};

#[derive(Parser, Debug)]
#[command(name = "mozi-engine", about = "Mozi IBus engine", version = VERSION)]
struct Args {
    /// Accepted for compatibility with the way ibus-daemon spawns engines.
    #[arg(long)]
    ibus: bool,

    /// Override the data directory that holds the compiled dictionary.
    #[arg(long, env = "MOZI_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Print the IBus bus address that would be used, then exit.
    #[arg(long)]
    print_bus_address: bool,

    /// Announce this component to the running ibus-daemon (development aid).
    ///
    /// The standard installation path is data/mozi.xml in
    /// /usr/share/ibus/component, which requires root.
    #[arg(long)]
    register: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .without_time()
        .init();

    let args = Args::parse();

    if args.print_bus_address {
        println!("{}", bus::find_address()?);
        return Ok(());
    }

    // Upgrade path: move `~/.config/yunshu` and `~/.local/share/yunshu`.
    mozi_config::paths::migrate_legacy_dirs();

    let data_dir = args.data_dir.unwrap_or_else(dict::data_dir);
    let config_snapshot = mozi_config::Config::load();
    let dictionaries = dict::load_set(&data_dir, &config_snapshot);

    // The learned dictionary is process-wide: one in-memory copy, one writer.
    let user_dict = if config_snapshot.user_dict.enabled {
        let userdb_dir = mozi_config::paths::userdb_dir();
        let primary = dictionaries.as_ref().and_then(|set| set.primary());
        dict::load_user_dict(primary.as_deref(), &userdb_dir)
    } else {
        None
    };
    if let Some(user_dict) = &user_dict {
        dict::spawn_user_dict_flusher(Arc::clone(user_dict));
    }
    let user_dict_for_shutdown = user_dict.clone();

    // Personal bigram model: what this user actually types, shared by every
    // input context and flushed in the background like the user dictionary.
    let personal_grammar = if config_snapshot.user_dict.enabled {
        Some(dict::load_personal_grammar(&data_dir))
    } else {
        None
    };
    if let Some(model) = &personal_grammar {
        dict::spawn_personal_grammar_flusher(Arc::clone(model));
    }

    let config = Arc::new(Mutex::new(config_snapshot));
    let factory = MoziFactory::new(dictionaries, user_dict, personal_grammar, config);
    let address = bus::find_address()?;
    tracing::debug!(%address, "connecting to IBus bus");

    // Register the object and the name in one step so no method call can
    // arrive before the factory is exported.
    let connection = zbus::connection::Builder::address(address.as_str())?
        .name(BUS_NAME)?
        .serve_at(FACTORY_PATH, factory)?
        .serve_at(
            FACTORY_PATH,
            ServiceIface::new(FACTORY_PATH, FACTORY_INTERFACES),
        )?
        .build()
        .await?;

    tracing::info!(
        name = BUS_NAME,
        path = FACTORY_PATH,
        version = VERSION,
        "engine ready"
    );

    if args.register {
        let exec = std::env::current_exe()
            .map(|p| format!("{} --ibus", p.display()))
            .unwrap_or_else(|_| "mozi-engine --ibus".to_string());
        mozi_engine::ibus::register_component(&connection, &exec).await?;
        tracing::info!(%exec, "component registered with ibus-daemon");
    }

    wait_for_shutdown(&connection).await;
    // Don't lose the last second of learning to a shutdown.
    if let Some(user_dict) = &user_dict_for_shutdown {
        if let Ok(mut dict) = user_dict.write() {
            if dict.is_dirty() {
                let _ = dict.flush_if_dirty();
            }
        }
    }
    tracing::info!("mozi-engine exiting");
    Ok(())
}

async fn wait_for_shutdown(connection: &zbus::Connection) {
    use tokio::signal::unix::{signal, SignalKind};

    let mut term = match signal(SignalKind::terminate()) {
        Ok(s) => Some(s),
        Err(err) => {
            tracing::warn!(error = %err, "cannot install SIGTERM handler");
            None
        }
    };
    let mut int = match signal(SignalKind::interrupt()) {
        Ok(s) => Some(s),
        Err(err) => {
            tracing::warn!(error = %err, "cannot install SIGINT handler");
            None
        }
    };

    // ibus-daemon owns this process: when it (or its private bus) goes away we
    // must exit too, otherwise every `ibus restart` leaves an orphan engine
    // behind holding the well-known name and ~25 MB of RSS.
    let closed = connection.closed();
    tokio::pin!(closed);

    tokio::select! {
        _ = closed => tracing::info!("IBus bus closed, exiting"),
        _ = async {
            match term.as_mut() {
                Some(term) => { term.recv().await; }
                None => std::future::pending::<()>().await,
            }
        } => tracing::info!("SIGTERM received"),
        _ = async {
            match int.as_mut() {
                Some(int) => { int.recv().await; }
                None => std::future::pending::<()>().await,
            }
        } => tracing::info!("SIGINT received"),
    }
}
