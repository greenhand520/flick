//! 一条插件连接 = socket 上的双向帧流。
//!
//! 帧格式复用 [`flick_ipc::codec`] 的 `encode` / `decode`（长度前缀、上限、
//! 错误分类都在那里），读写的异步搬运用 tokio 的 `AsyncReadExt` / `AsyncWriteExt`
//! ——与 [`flick_ipc::unix`] 对守护进程的连接是同一套做法。

use std::path::Path;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::{HostMessage, PluginMessage, WireError};

/// 已建立的插件连接。
///
/// 拆成 `read_*` / `write_*` 两组而不是一个泛型 `recv`：插件与宿主的消息类型
/// 不同，两侧各读各的类型，搞混了在编译期就发现。
pub struct Connection {
    stream: UnixStream,
}

impl Connection {
    /// 作为客户端连到宿主的 socket。
    pub async fn connect(path: &Path) -> Result<Self, WireError> {
        let stream = UnixStream::connect(path).await?;
        Ok(Self { stream })
    }

    /// 宿主侧：把一条已接受的连接包起来。
    pub fn from_stream(stream: UnixStream) -> Self {
        Self { stream }
    }

    /// 宿主导向插件写一条消息。
    pub async fn write_host(&mut self, message: &HostMessage) -> Result<(), WireError> {
        self.write(message).await
    }

    /// 插件写回宿主。
    pub async fn write_plugin(&mut self, message: &PluginMessage) -> Result<(), WireError> {
        self.write(message).await
    }

    /// 宿主读插件发来的一条消息。
    pub async fn read_plugin(&mut self) -> Result<PluginMessage, WireError> {
        self.read().await
    }

    /// 插件读宿主发来的一条消息。
    pub async fn read_host(&mut self) -> Result<HostMessage, WireError> {
        self.read().await
    }

    async fn write<T: serde::Serialize>(&mut self, message: &T) -> Result<(), WireError> {
        let frame = flick_ipc::codec::encode(message)?;
        match self.stream.write_all(&frame).await {
            Ok(()) => Ok(()),
            // 对端已经退出：这几乎总是「插件崩了」或「宿主关窗」，不是协议问题。
            Err(error) if is_hangup(&error) => Err(WireError::Closed),
            Err(error) => Err(WireError::Io(error)),
        }
    }

    async fn read<T: serde::de::DeserializeOwned>(&mut self) -> Result<T, WireError> {
        let mut len_buf = [0u8; 4];
        if let Err(error) = self.stream.read_exact(&mut len_buf).await {
            // 读到 0 字节就是对端干净地挂断了——插件正常退出的常规路径，
            // 所以映射成 `Closed` 而不是 io 错误。
            return Err(if is_hangup(&error) {
                WireError::Closed
            } else {
                WireError::Io(error)
            });
        }
        let len = u32::from_be_bytes(len_buf);
        if len > flick_ipc::codec::MAX_FRAME_SIZE {
            return Err(WireError::Codec(
                flick_ipc::codec::CodecError::FrameTooLarge { size: len },
            ));
        }
        let mut payload = vec![0u8; len as usize];
        if let Err(error) = self.stream.read_exact(&mut payload).await {
            return Err(if is_hangup(&error) {
                WireError::Closed
            } else {
                WireError::Io(error)
            });
        }
        Ok(flick_ipc::codec::decode(&payload)?)
    }
}

/// 这个 io 错误是不是「对端走了」。
///
/// 读到 0 字节（`UnexpectedEof`）、写进已断开的管道、对端进程消失
/// （`ConnectionReset` / `ConnectionAborted`）在对端退出时都可能出现，
/// 调用方只区分一件事：是不是正常退出。
fn is_hangup(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::UnexpectedEof
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_frame_goes_both_ways() {
        let (a, b) = UnixStream::pair().expect("建 socket 对");
        let mut host = Connection::from_stream(a);
        let mut plugin = Connection::from_stream(b);

        host.write_host(&HostMessage::Welcome {
            host_version: "test".into(),
        })
        .await
        .expect("宿主写");
        match plugin.read_host().await.expect("插件读") {
            HostMessage::Welcome { host_version } => assert_eq!(host_version, "test"),
            other => panic!("意外的消息：{other:?}"),
        }

        plugin
            .write_plugin(&PluginMessage::Invalidate(()))
            .await
            .expect("插件写");
        assert_eq!(
            host.read_plugin().await.expect("宿主读"),
            PluginMessage::Invalidate(())
        );
    }

    #[tokio::test]
    async fn peer_hangup_maps_to_closed() {
        let (a, b) = UnixStream::pair().expect("建 socket 对");
        let mut host = Connection::from_stream(a);
        drop(b);
        assert!(matches!(host.read_plugin().await, Err(WireError::Closed)));
    }

    /// 一条消息跨多次系统调用读回时不能拼错：`OpenWindow` 的主题与搜索文本
    /// 都可能远超一次读的长度，分片写错只会在真实数据上偶发失败。
    #[tokio::test]
    async fn large_message_survives_partial_reads() {
        let (a, b) = UnixStream::pair().expect("建 socket 对");
        let mut host = Connection::from_stream(a);
        let mut plugin = Connection::from_stream(b);

        let text = "很长的查询文本".repeat(2_000);
        let expected = flick_domain::SurfaceSessionId::new();
        host.write_host(&HostMessage::Query {
            session_id: expected,
            text: text.clone(),
        })
        .await
        .expect("宿主写");
        match plugin.read_host().await.expect("插件读") {
            HostMessage::Query {
                session_id,
                text: read,
            } => {
                assert_eq!(session_id, expected);
                assert_eq!(read, text);
            }
            other => panic!("意外的消息：{other:?}"),
        }
    }
}
