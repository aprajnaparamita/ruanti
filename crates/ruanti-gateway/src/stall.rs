//! Ends connections whose other side has stopped reading.
//!
//! Whoever opens a download and never reads it costs a socket, an open file and a few hundred
//! kilobytes, for as long as they like. Hyper has no limit for that.

use axum::serve::Listener;
use std::io::{self, IoSlice};
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Sleep, sleep};

/// How long nothing at all may be taken from us. A slow line always takes something.
const PATIENCE: Duration = Duration::from_secs(30);

/// Accepts connections that end by themselves when they are stuck.
#[derive(Debug)]
pub struct Watching {
    listener: TcpListener,
    patience: Duration,
}

impl Watching {
    pub fn new(listener: TcpListener) -> Self {
        Self::with_patience(listener, PATIENCE)
    }

    pub fn with_patience(listener: TcpListener, patience: Duration) -> Self {
        Self { listener, patience }
    }
}

impl Listener for Watching {
    type Io = Watched;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (tcp, addr) = Listener::accept(&mut self.listener).await;
        // Otherwise small datagrams wait for the acknowledgement of the ones before them.
        let _ = tcp.set_nodelay(true);
        let io = Watched {
            tcp,
            patience: self.patience,
            stuck: None,
        };
        (io, addr)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

#[derive(Debug)]
pub struct Watched {
    tcp: TcpStream,
    patience: Duration,
    /// Runs while something waits to be written.
    stuck: Option<Pin<Box<Sleep>>>,
}

impl Watched {
    fn watch(
        &mut self,
        cx: &mut Context<'_>,
        written: Poll<io::Result<usize>>,
    ) -> Poll<io::Result<usize>> {
        if written.is_ready() {
            self.stuck = None;
            return written;
        }
        let patience = self.patience;
        let stuck = self.stuck.get_or_insert_with(|| Box::pin(sleep(patience)));
        stuck
            .as_mut()
            .poll(cx)
            .map(|()| Err(io::ErrorKind::TimedOut.into()))
    }
}

impl AsyncRead for Watched {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_read(cx, buf)
    }
}

impl AsyncWrite for Watched {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.tcp).poll_write(cx, buf);
        self.watch(cx, written)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.tcp).poll_write_vectored(cx, bufs);
        self.watch(cx, written)
    }

    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn only_a_reader_that_stands_still_is_given_up() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut listener = Watching::with_patience(listener, Duration::from_millis(300));
        for slow in [true, false] {
            let mut reader = TcpStream::connect(addr).await.unwrap();
            let (mut writer, _) = listener.accept().await;
            let started = Instant::now();
            let written = tokio::spawn(async move { writer.write_all(&vec![0; 40 << 20]).await });
            if !slow {
                let written = written.await.unwrap();
                assert_eq!(written.unwrap_err().kind(), io::ErrorKind::TimedOut);
                assert!(started.elapsed() < Duration::from_secs(5));
                continue;
            }
            // Stops again and again, but never for so long.
            let mut buf = vec![0; 2 << 20];
            let mut got = 0;
            while got < 40 << 20 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                got += reader.read(&mut buf).await.unwrap();
            }
            written.await.unwrap().unwrap();
            assert!(started.elapsed() > Duration::from_millis(300));
        }
    }
}
