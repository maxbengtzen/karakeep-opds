//! The HTTP/1.1 server. It runs hyper's connections itself instead of `axum::serve`, which sets no
//! timer and therefore no time limits: a client that opens connections and never finishes a
//! request (or never reads the response) could hold them, and the memory behind them, forever.

use std::future::Future;
use std::time::Duration;

use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinSet;

#[derive(Clone, Copy)]
pub struct Limits {
    /// The time a client gets to send a request's headers. It also applies while a kept-alive
    /// connection waits for its next request, so idle connections are closed after it.
    pub header_read: Duration,
    /// After this long a connection finishes the request in progress and is closed. Ten minutes
    /// is enough to download a large EPUB over a slow connection.
    pub connection: Duration,
    /// When a connection is to close (at shutdown or after `connection`), the request in progress
    /// gets this long to finish before the connection is dropped.
    pub grace: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            header_read: Duration::from_secs(30),
            connection: Duration::from_secs(10 * 60),
            grace: Duration::from_secs(10),
        }
    }
}

/// Serves `router` until `shutdown` completes, then stops accepting and gives open connections
/// `limits.grace` to finish.
pub async fn serve(listener: TcpListener, router: axum::Router, limits: Limits, shutdown: impl Future<Output = ()>) {
    let (stop_tx, stop_rx) = watch::channel(false);
    let mut connections = JoinSet::new();
    let mut shutdown = std::pin::pin!(shutdown);
    loop {
        tokio::select! {
            () = &mut shutdown => break,
            // Reaps finished connections, so the set doesn't grow.
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    connections.spawn(connection(stream, router.clone(), limits, stop_rx.clone()));
                }
                // For example "too many open files": wait instead of spinning.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
        }
    }
    drop(listener);
    let _ = stop_tx.send(true);
    let drained = async { while connections.join_next().await.is_some() {} };
    // A connection still open after the grace period is dropped with the set.
    let _ = tokio::time::timeout(limits.grace, drained).await;
}

async fn connection(stream: TcpStream, router: axum::Router, limits: Limits, mut stop: watch::Receiver<bool>) {
    let _ = stream.set_nodelay(true);
    let conn = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(limits.header_read)
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(router));
    let mut conn = std::pin::pin!(conn);
    // A client error (bad request, closed connection, header timeout) only ends this connection.
    tokio::select! {
        _ = conn.as_mut() => return,
        () = tokio::time::sleep(limits.connection) => {}
        _ = stop.wait_for(|stop| *stop) => {}
    }
    conn.as_mut().graceful_shutdown();
    let _ = tokio::time::timeout(limits.grace, conn).await;
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    async fn start(limits: Limits) -> (std::net::SocketAddr, watch::Sender<bool>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = axum::Router::new().fallback(|| async { "ok" });
        let (tx, mut rx) = watch::channel(false);
        let server = tokio::spawn(serve(listener, router, limits, async move {
            let _ = rx.wait_for(|s| *s).await;
        }));
        (addr, tx, server)
    }

    /// Reads until the server closes the connection, and returns what came and how long it took.
    async fn read_to_close(stream: &mut TcpStream) -> (String, Duration) {
        let start = Instant::now();
        let mut out = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut out)).await.expect("not closed");
        (String::from_utf8_lossy(&out).into_owned(), start.elapsed())
    }

    #[tokio::test]
    async fn closes_slow_and_idle_connections() {
        let limits = Limits { header_read: Duration::from_millis(200), ..Limits::default() };
        let (addr, _stop, _server) = start(limits).await;

        // Headers that never end.
        let mut slow = TcpStream::connect(addr).await.unwrap();
        slow.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n").await.unwrap();
        let (_, took) = read_to_close(&mut slow).await;
        assert!(took < Duration::from_secs(2), "{took:?}");

        // A kept-alive connection gets its answer and is then closed while idle.
        let mut idle = TcpStream::connect(addr).await.unwrap();
        idle.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
        let (got, took) = read_to_close(&mut idle).await;
        assert!(got.starts_with("HTTP/1.1 200 OK") && got.ends_with("ok"), "{got}");
        assert!(took < Duration::from_secs(2), "{took:?}");
    }

    #[tokio::test]
    async fn connection_limit_and_shutdown() {
        let limits = Limits { connection: Duration::from_millis(200), ..Limits::default() };
        let (addr, stop, server) = start(limits).await;

        let mut long = TcpStream::connect(addr).await.unwrap();
        long.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
        let (got, took) = read_to_close(&mut long).await;
        assert!(got.ends_with("ok") && took < Duration::from_secs(2), "{got} {took:?}");

        // At shutdown an idle connection is closed and the server returns.
        let mut open = TcpStream::connect(addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), server).await.expect("server did not stop").unwrap();
        assert_eq!(read_to_close(&mut open).await.0, "");
        assert!(TcpStream::connect(addr).await.is_err(), "still accepting");
    }
}
