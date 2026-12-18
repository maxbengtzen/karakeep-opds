//! karakeep-opds serves Karakeep bookmarks as OPDS catalogs (1.2 and 2) and builds an EPUB per
//! bookmark, so they can be read on an e-reader.
//!
//! A port of https://github.com/yazdipour/karakeep-opds (GPL-3.0-or-later).

mod config;
mod dashboard;
mod dom;
mod epub;
mod fold;
#[cfg(test)]
mod golden_tests;
mod images;
mod json;
mod karakeep;
mod log;
mod mime;
mod opds;
mod sanitize;
mod server;
mod text;
mod time;
mod urlenc;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use crate::karakeep::Karakeep;
use crate::log::{Level, Logger, V};
use crate::server::App;

/// The version, from the file VERSION.
pub fn version() -> &'static str {
    include_str!("../VERSION").trim()
}

fn main() {
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "healthcheck" => std::process::exit(healthcheck()),
            "version" | "-version" | "--version" => {
                println!("{}", version());
                return;
            }
            _ => {
                eprintln!("unknown command {arg:?} (known: healthcheck, version)");
                std::process::exit(2);
            }
        }
    }
    let log = Logger { enabled: true };
    let cfg = match config::load(&|k| std::env::var(k).ok()) {
        Ok(cfg) => cfg,
        Err(e) => {
            log.log(Level::Error, "invalid configuration", &[("err", V::S(&e))]);
            std::process::exit(1);
        }
    };
    // One thread for the requests; parsing and building EPUBs run on blocking threads that only
    // exist while there is work.
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    std::process::exit(runtime.block_on(serve(cfg, log)));
}

async fn serve(cfg: config::Config, log: Logger) -> i32 {
    let images = Arc::new(images::ImageClient::new(Duration::from_secs(15), version()));
    let app = Arc::new(App {
        karakeep: Karakeep {
            origin: cfg.karakeep_origin.clone(),
            token: cfg.token.clone(),
            page_size: cfg.page_size,
            http: karakeep::http_client(Duration::from_secs(20)),
        },
        fetch_image: Arc::new(move |url| {
            let images = images.clone();
            Box::pin(async move { images.fetch(&url).await })
        }),
        now: Box::new(time::now),
        log,
        stats: dashboard::Stats { started: time::now(), ..Default::default() },
        version: version(),
        epub_slots: tokio::sync::Semaphore::new(server::MAX_EPUB_BUILDS),
        cfg,
    });

    let listener = match bind(&app.cfg.listen_addr).await {
        Ok(l) => l,
        Err(e) => {
            log.log(Level::Error, "server stopped", &[("err", V::S(&e.to_string()))]);
            return 1;
        }
    };
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    if !app.cfg.dashboard_token.is_empty() {
        // Checks Karakeep now and then every minute, so the card can answer immediately.
        let app = app.clone();
        let mut stop = stop_rx.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            loop {
                tokio::select! {
                    _ = tick.tick() => server::check_karakeep(&app, Duration::from_secs(10)).await,
                    _ = stop.changed() => return,
                }
            }
        });
    }
    let handler_app = app.clone();
    let router =
        axum::Router::new().fallback(move |req: axum::extract::Request| server::handle(handler_app.clone(), req));
    log.log(
        Level::Info,
        "karakeep-opds starting",
        &[("version", V::S(version())), ("addr", V::S(&app.cfg.listen_addr))],
    );

    let mut stopped = stop_rx.clone();
    let server = axum::serve(listener, router).with_graceful_shutdown(async move {
        let _ = stopped.wait_for(|s| *s).await;
    });
    let signal = async move {
        shutdown_signal().await;
        let _ = stop_tx.send(true);
        // Open connections get ten seconds to finish.
        tokio::time::sleep(Duration::from_secs(10)).await;
    };
    tokio::select! {
        r = server.into_future() => {
            if let Err(e) = r {
                log.log(Level::Error, "server stopped", &[("err", V::S(&e.to_string()))]);
                return 1;
            }
        }
        _ = signal => {}
    }
    0
}

async fn shutdown_signal() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}

/// ":8000" listens on every address (IPv6 and IPv4 if the host has IPv6, otherwise IPv4).
async fn bind(addr: &str) -> std::io::Result<tokio::net::TcpListener> {
    if let Some(port) = addr.strip_prefix(':') {
        return match tokio::net::TcpListener::bind(format!("[::]:{port}")).await {
            Ok(l) => Ok(l),
            Err(_) => tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await,
        };
    }
    tokio::net::TcpListener::bind(addr).await
}

/// Docker's health check (the scratch image has neither curl nor wget).
fn healthcheck() -> i32 {
    let mut addr = std::env::var("LISTEN_ADDR").unwrap_or_default();
    if addr.is_empty() {
        addr = ":8000".into();
    }
    if addr.starts_with(':') {
        addr = format!("127.0.0.1{addr}");
    }
    match get_healthz(&addr) {
        Ok(status) if status == "200" => 0,
        Ok(status) => {
            eprintln!("status {status}");
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn get_healthz(addr: &str) -> std::io::Result<String> {
    let timeout = Duration::from_secs(3);
    let target: SocketAddr =
        addr.to_socket_addrs()?.next().ok_or_else(|| std::io::Error::other(format!("no address for {addr}")))?;
    let mut conn = TcpStream::connect_timeout(&target, timeout)?;
    conn.set_read_timeout(Some(timeout))?;
    conn.set_write_timeout(Some(timeout))?;
    conn.write_all(format!("GET /healthz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes())?;
    let mut head = [0u8; 64];
    let n = conn.read(&mut head)?;
    let line = String::from_utf8_lossy(&head[..n]);
    Ok(line.split(' ').nth(1).unwrap_or("").to_string())
}
