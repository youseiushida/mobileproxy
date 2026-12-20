//! 待ち受け。上限に達している間は受け付けず、相手を待たせる。

use crate::clock;
use crate::log;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

/// `retry` は、受け付けに失敗したとき(開けるファイルの数の上限など)に、再試行するまでの間隔。
pub async fn serve<F>(listener: TcpListener, max_connections: usize, retry: Duration, handle: impl Fn(TcpStream) -> F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let slots = Arc::new(Semaphore::new(max_connections));
    while let Ok(slot) = slots.clone().acquire_owned().await {
        match listener.accept().await {
            Ok((client, _)) => {
                let _ = client.set_nodelay(true);
                let work = handle(client);
                tokio::spawn(async move {
                    work.await;
                    drop(slot);
                });
            }
            Err(e) => {
                log(&format!("accept: {e}"));
                clock::sleep(retry).await;
            }
        }
    }
}
