//! Minimal Sway IPC client (i3-ipc wire protocol) bound to an explicit socket path.
//!
//! swayipc-async only finds the socket through the process-wide SWAYSOCK variable,
//! which doesn't fit a program that may talk to a session other than its own.

use std::path::Path;

use anyhow::{Context, bail};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

const MAGIC: &[u8; 6] = b"i3-ipc";

pub const RUN_COMMAND: u32 = 0;
pub const GET_WORKSPACES: u32 = 1;
pub const SUBSCRIBE: u32 = 2;
pub const GET_OUTPUTS: u32 = 3;
pub const GET_TREE: u32 = 4;
pub const GET_VERSION: u32 = 7;
pub const GET_SEATS: u32 = 101;

pub struct Ipc {
    stream: UnixStream,
}

impl Ipc {
    pub async fn connect(socket: &Path) -> anyhow::Result<Ipc> {
        let stream = UnixStream::connect(socket)
            .await
            .with_context(|| format!("connecting to sway IPC at {}", socket.display()))?;
        Ok(Ipc { stream })
    }

    pub async fn send(&mut self, kind: u32, payload: &[u8]) -> anyhow::Result<()> {
        let mut msg = Vec::with_capacity(14 + payload.len());
        msg.extend_from_slice(MAGIC);
        msg.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
        msg.extend_from_slice(&kind.to_ne_bytes());
        msg.extend_from_slice(payload);
        self.stream.write_all(&msg).await?;
        Ok(())
    }

    /// Reads one message: (type, payload). Event messages have the high bit set.
    pub async fn recv(&mut self) -> anyhow::Result<(u32, Vec<u8>)> {
        let mut head = [0u8; 14];
        self.stream.read_exact(&mut head).await?;
        if &head[..6] != MAGIC {
            bail!("bad sway IPC magic");
        }
        let len = u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize;
        let kind = u32::from_ne_bytes(head[10..14].try_into().unwrap());
        let mut body = vec![0u8; len];
        self.stream.read_exact(&mut body).await?;
        Ok((kind, body))
    }

    /// Sends a request and decodes its reply as JSON.
    pub async fn request<T: DeserializeOwned>(
        &mut self,
        kind: u32,
        payload: &str,
    ) -> anyhow::Result<T> {
        self.send(kind, payload.as_bytes()).await?;
        loop {
            let (k, body) = self.recv().await?;
            if k & 0x8000_0000 == 0 {
                return serde_json::from_slice(&body).context("decoding sway IPC reply");
            }
        }
    }
}
