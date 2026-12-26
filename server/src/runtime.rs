//! Process lifecycle. Liveness remains available during a database outage,
//! while readiness and mutations fail closed. Background jobs never overlap.
use super::*;
use std::{future::IntoFuture, time::Duration as StdDuration};
use tokio::sync::watch;

async fn shutdown_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result=tokio::signal::ctrl_c()=>result,
            _=terminate.recv()=>Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

async fn maintenance(state: AppState, mut stop: watch::Receiver<bool>) {
    let mut interval = tokio::time::interval(StdDuration::from_secs(5));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _=stop.changed()=>break,
            _=interval.tick()=>{
                let state=state.clone();
                if tokio::task::spawn_blocking(move||{
                    state.sessions.write().expect("session registry poisoned")
                        .retain(|_,session|session.expires_at>Utc::now());
                    if expire_client_leases(&state,Utc::now()).is_err(){
                        eprintln!("{}",serde_json::json!({"event":"client_lease_cleanup_failed"}));
                    }
                    if user_deletion::retry_legacy_cleanup(&state).is_err(){
                        eprintln!("{}",serde_json::json!({"event":"gateway_cleanup_failed"}));
                    }
                }).await.is_err(){
                    eprintln!("{}",serde_json::json!({"event":"maintenance_worker_failed"}));
                }
            }
        }
    }
}

pub(super) async fn serve(listener: std::net::TcpListener, state: AppState) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let (stop, mut receiver) = watch::channel(false);
    let jobs = tokio::spawn(maintenance(state.clone(), receiver.clone()));
    let app = app(state);
    eprintln!(
        "{}",
        serde_json::json!({"event":"master_ready","schema":db::SCHEMA_VERSION})
    );
    let mut server = std::pin::pin!(axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>()
    )
    .with_graceful_shutdown(async move {
        drop(receiver.changed().await);
    })
    .into_future());
    let result = tokio::select! {
        serving=&mut server=>serving,
        signal=shutdown_signal()=>{
            signal?;
            eprintln!("{}",serde_json::json!({"event":"master_draining"}));
            stop.send_replace(true);
            tokio::time::timeout(StdDuration::from_secs(20),&mut server).await
                .map_err(|_|std::io::Error::new(std::io::ErrorKind::TimedOut,"HTTP drain timed out"))?
        }
    };
    stop.send_replace(true);
    jobs.await
        .map_err(|_| std::io::Error::other("maintenance job failed"))?;
    eprintln!("{}", serde_json::json!({"event":"master_stopped"}));
    result
}
