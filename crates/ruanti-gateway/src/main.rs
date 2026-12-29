use axum::serve::ListenerExt;
use ruanti_gateway::config::{Config, USAGE};
use ruanti_gateway::http::{Gateway, router};
use ruanti_gateway::stall::Watching;
use std::error::Error;
use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::watch;

/// Time for open connections to tell their pages that the gateway goes away.
const GOODBYE: Duration = Duration::from_secs(4);

/// Threads that read files, for all page loads together. Nothing else may keep them busy.
const FILE_THREADS: usize = 16;

fn main() -> ExitCode {
    // To standard error, where a service manager adds the time and limits the size.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let config = match Config::from_args(args) {
        Ok(config) => config,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .max_blocking_threads(FILE_THREADS)
        .build();
    match runtime
        .map_err(Into::into)
        .and_then(|runtime| runtime.block_on(serve(config)))
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

async fn serve(config: Config) -> Result<(), Box<dyn Error + Send + Sync>> {
    let listener = TcpListener::bind(config.listen).await?;
    log::info!("listening on http://{}", listener.local_addr()?);
    // Only through this do requests come with the address of who asks.
    let listener = Watching::new(listener).tap_io(|_| {});
    if config.allow_private {
        log::warn!("--allow-private: this gateway reaches into private networks");
    }
    let (stop, stopped) = watch::channel(false);
    let gateway = Gateway::new(config, stopped)?;
    let clients = gateway.clients.clone();
    let app = router(gateway).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            asked_to_stop().await;
            log::info!("stopping");
            stop.send_replace(true);
            let gone = async {
                while clients.open() > 0 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            };
            let _ = tokio::time::timeout(GOODBYE, gone).await;
        })
        .await?;
    Ok(())
}

async fn asked_to_stop() {
    let interrupt = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = interrupt => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = interrupt.await;
}
