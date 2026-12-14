//! 长度前缀的 MessagePack 帧编解码器。
//!
//! 实现已下沉到 [`flick_plugin_protocol::codec`]：插件进程也要收发同一种帧，
//! 而插件不该依赖本 crate（它带着守护进程的消息模型与套接字服务端）。这里
//! 只做转出，守护进程侧的原调用点一行不改。

pub use flick_plugin_protocol::codec::{
    CodecError, MAX_FRAME_SIZE, decode, encode, read_frame, write_frame,
};
