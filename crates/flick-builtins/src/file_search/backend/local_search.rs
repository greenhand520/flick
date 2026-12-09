//! GNOME 的 LocalSearch3 后端（`org.freedesktop.LocalSearch3`）。
//!
//! LocalSearch3 没有「查文件」的专用方法，它把 TinySPARQL（原 Tracker）的
//! SPARQL endpoint 暴露在同一总线名上：索引器 `localsearch-3` 注册的
//! endpoint 对象路径是 `/org/freedesktop/Tracker3/Endpoint`，接口为
//! [`ENDPOINT_INTERFACE`]：
//!
//! ```text
//! Query(query: s, output_stream: h, arguments: a{sv}) -> as   // 返回列名
//! ```
//!
//! `Query` 的结果不放在返回值里，而是写进调用方传进来的管道（`h` 是消息
//! fd 列表里的索引，0 起）。管道里是 TinySPARQL 的游标线协议
//! （tinysparql `libtinysparql/tracker-endpoint-dbus.c` 的 `write_cursor()`）：
//!
//! ```text
//! 每行: i32 n_columns
//!       n × i32 value_type    // TrackerSparqlValueType: 0 UNBOUND, 1 URI, 2 STRING,
//!                             // 3 INTEGER, 4 DOUBLE, 5 DATETIME, 6 BLANK_NODE, 7 BOOLEAN
//!       n × i32 offset        // 相对本行结果段起点的字节偏移
//!       结果段: n 个以 NUL 结尾的 UTF-8 字符串（各列按偏移切分）
//! ```
//!
//! 索引器会把**全部**命中写进管道（先写一页、管道写满再继续），这里只要前
//! [`ROW_BUDGET`] 条：读够就断开管道，索引器写失败后自然收尾。读在后台线程
//! 里做（阻塞 IO），主线程用 `spawn_blocking + timeout` 兜底。
//!
//! 本模块是平台相关的（只面向 Unix 会话总线），用条件编译挂在模块树上；
//! 见 `super::platform_backends()`。

use std::collections::HashMap;
use std::io::Read;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use serde::Serialize;
use tokio::time::timeout;
use tracing::debug;
use zbus::zvariant::{self, Fd, OwnedValue};

use super::{BackendError, FileQuery, FileSearchBackend};
use crate::file_search::model::FileHit;

/// 后端 id。
pub const BACKEND_ID: &str = "local-search3";

/// LocalSearch3 的总线名（搜索界面 / 索引器都在这个连接上）。
pub const BUS_NAME: &str = "org.freedesktop.LocalSearch3";

/// TinySPARQL endpoint 接口名。
pub const ENDPOINT_INTERFACE: &str = "org.freedesktop.Tracker3.Endpoint";

/// 索引器注册 endpoint 的对象路径。
pub const ENDPOINT_PATH: &str = "/org/freedesktop/Tracker3/Endpoint";

/// 只保留结果前缀的行数。
pub const ROW_BUDGET: usize = 400;

/// [`sparql_for`] 的列顺序（用来给无列名游标命名）。
pub const COLUMNS: [&str; 4] = ["file", "uri", "mtime", "size"];

/// 后台读取时每轮等待数据的时长。
const FRAME_WAIT: Duration = Duration::from_millis(150);

/// 整体搜索的最长等待（含 D-Bus 调用与读回）。
const SEARCH_TIMEOUT: Duration = Duration::from_secs(8);

/// 单次 D-Bus 调用的最长等待。
const CALL_TIMEOUT: Duration = Duration::from_secs(3);

/// 后台读线程的空转上限（每轮 [`FRAME_WAIT`]）。
const IDLE_ROUNDS: u32 = 20;

/// SPARQL 查询：按文件名片段（大小写不敏感）+ 扩展名约束取文件。
///
/// 列顺序见 [`COLUMNS`]：`?file`、`?uri`、`?mtime`、`?size`。
pub fn sparql_for(query: &FileQuery) -> String {
    let limit = query.limit.clamp(1, ROW_BUDGET);
    let mut sparql = String::from(
        "SELECT ?file ?uri ?mtime ?size WHERE { \
         ?item nie:url ?uri . \
         OPTIONAL { ?item nfo:fileName ?name } \
         OPTIONAL { ?item nfo:fileLastModified ?mtime } \
         OPTIONAL { ?item nfo:fileSize ?size } \
         BIND(COALESCE(?name, ?uri, STR(?item)) AS ?file) \
         BIND(LCASE(STR(?file)) AS ?haystack) ",
    );
    let text = query.text.trim();
    if !text.is_empty() {
        sparql.push_str("FILTER(CONTAINS(?haystack, \"");
        sparql.push_str(&escape_literal(&text.to_lowercase()));
        sparql.push_str("\")) ");
    }
    sparql.push_str(&extension_filter(&query.exts));
    sparql.push_str(&format!("}} ORDER BY ?file LIMIT {limit}"));
    sparql
}

/// 扩展名约束（空表示不限）。
pub fn extension_filter(exts: &[String]) -> String {
    let exts: Vec<&str> = exts
        .iter()
        .map(|ext| ext.trim_start_matches('.').trim())
        .filter(|ext| !ext.is_empty())
        .collect();
    if exts.is_empty() {
        return String::new();
    }
    let mut filter = String::from("FILTER(");
    for (index, ext) in exts.iter().enumerate() {
        if index > 0 {
            filter.push_str(" || ");
        }
        filter.push_str("ENDSWITH(?haystack, \".");
        filter.push_str(&escape_literal(&ext.to_lowercase()));
        filter.push_str("\")");
    }
    filter.push_str(") ");
    filter
}

/// SPARQL 字符串字面量转义。
fn escape_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

/// `TrackerSparqlValueType`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    /// 未绑定。
    Unbound,
    /// URI。
    Uri,
    /// 字符串。
    String,
    /// 整数。
    Integer,
    /// 浮点。
    Double,
    /// 日期时间。
    DateTime,
    /// 空节点。
    BlankNode,
    /// 布尔。
    Boolean,
}

impl ValueType {
    /// 按枚举值解码；越界视为未绑定。
    pub fn from_raw(raw: i32) -> Self {
        match raw {
            1 => Self::Uri,
            2 => Self::String,
            3 => Self::Integer,
            4 => Self::Double,
            5 => Self::DateTime,
            6 => Self::BlankNode,
            7 => Self::Boolean,
            _ => Self::Unbound,
        }
    }
}

/// 一个单元格的取值。
#[derive(Debug, Clone, PartialEq)]
pub enum ValueCell {
    /// 空。
    Null,
    /// 整数。
    Integer(i64),
    /// 浮点。
    Double(f64),
    /// 字符串（URI / 普通字符串 / 日期时间文本）。
    Text(String),
    /// 布尔。
    Boolean(bool),
}

impl ValueCell {
    /// 文本视图。
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    /// 整数视图（浮点为整数值时也接受）。
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(value) => Some(*value),
            Self::Double(value) if value.fract() == 0.0 => Some(*value as i64),
            Self::Text(text) => text.trim().parse().ok(),
            _ => None,
        }
    }
}

/// 游标一行：`(列名, 取值)`。
pub type Row = Vec<(String, ValueCell)>;

fn decode_cell(value_type: ValueType, payload: &[u8]) -> ValueCell {
    let text = || {
        let end = payload
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(payload.len());
        String::from_utf8_lossy(&payload[..end]).into_owned()
    };
    match value_type {
        ValueType::Integer => text()
            .trim()
            .parse::<i64>()
            .map_or(ValueCell::Null, ValueCell::Integer),
        ValueType::Double => text()
            .trim()
            .parse::<f64>()
            .map_or(ValueCell::Null, ValueCell::Double),
        ValueType::Boolean => ValueCell::Boolean(matches!(payload.first(), Some(b'1' | b't'))),
        ValueType::Uri | ValueType::String | ValueType::DateTime => ValueCell::Text(text()),
        ValueType::Unbound | ValueType::BlankNode => ValueCell::Null,
    }
}

/// 解析出的块头。
struct Header {
    n: usize,
    types: Vec<ValueType>,
    offsets: Vec<usize>,
    /// 结果段起点（块头之后）。
    base: usize,
}

/// 读取游标字节流的状态机。
///
/// 块头是定长的，但结果段长度未知（最后一段没有后续偏移可用），所以只有
/// 等到「下一行块头出现」或数据流结束（[`CursorParser::finish`]）时，普通
/// 行才算完整；中间卡住的最后一行用 [`CursorParser::stop`] 强制收下。
#[derive(Debug, Default)]
pub struct CursorParser {
    /// 未消费的字节。
    buffer: Vec<u8>,
    /// 已解析的行。
    rows: Vec<Row>,
}

impl CursorParser {
    /// 新建。
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加数据并尝试解析新行。
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
        while let Some((row, consumed)) = self.split_at_boundary(true) {
            self.buffer.drain(..consumed);
            self.rows.push(row);
        }
    }

    /// 已解析的行。
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// 数据流结束：剩余字节是一整行。
    pub fn finish(&mut self) {
        while let Some((row, consumed)) = self.split_at_boundary(false) {
            self.buffer.drain(..consumed);
            self.rows.push(row);
        }
    }

    /// 收尾（不要求找到下一行边界）：把首行当作完整行解析掉。
    ///
    /// 索引器按页写游标、页内边界不可见，所以「读到预算」时最后一行往往卡在
    /// 缓冲区里；它的长度就是「到目前收到的字节末尾」。
    pub fn stop(&mut self) {
        if let Some((row, consumed)) = self.split_at_boundary(false) {
            self.buffer.drain(..consumed);
            self.rows.push(row);
        }
    }

    /// 读块头并校验。
    fn header(&self) -> Option<Header> {
        let data = &self.buffer;
        if data.len() < 4 {
            return None;
        }
        let int_at = |at: usize| -> Option<i32> {
            Some(i32::from_be_bytes([
                *data.get(at)?,
                *data.get(at + 1)?,
                *data.get(at + 2)?,
                *data.get(at + 3)?,
            ]))
        };
        let n = int_at(0)?;
        if !(1..=128).contains(&n) {
            return None;
        }
        let n = n as usize;
        let base = 4 + n * 8;
        if data.len() < base {
            return None;
        }
        let mut types = Vec::with_capacity(n);
        let mut offsets = Vec::with_capacity(n);
        for index in 0..n {
            types.push(ValueType::from_raw(int_at(4 + index * 4)?));
            offsets.push(usize::try_from(int_at(4 + n * 4 + index * 4)?).ok()?);
        }
        if offsets[0] != 0 || offsets.windows(2).any(|pair| pair[0] > pair[1]) {
            return None;
        }
        Some(Header {
            n,
            types,
            offsets,
            base,
        })
    }

    /// 从缓冲区头部切出一行；`need_next` 为真时必须有明确的下一行边界。
    fn split_at_boundary(&self, need_next: bool) -> Option<(Row, usize)> {
        let header = self.header()?;
        let n = header.n;
        let last_start = header.base + header.offsets[n - 1];
        if last_start + 1 > self.buffer.len() {
            return None;
        }
        // 结果段里全是 NUL 结尾的字符串：从最后一段起点开始，逐个 NUL 试。
        let mut end = None;
        for position in last_start..self.buffer.len() {
            if self.buffer[position] != 0 {
                continue;
            }
            let next = position + 1;
            if need_next && !is_row_boundary(&self.buffer[next..]) {
                continue;
            }
            end = Some(next);
            break;
        }
        let end = end?;
        let mut row = Vec::with_capacity(n);
        for index in 0..n {
            let start = header.base + header.offsets[index];
            let stop = if index + 1 < n {
                header.base + header.offsets[index + 1]
            } else {
                end
            };
            if stop < start || stop > self.buffer.len() {
                return None;
            }
            let name = COLUMNS.get(index).copied().unwrap_or("col").to_string();
            row.push((name, decode_cell(header.types[index], &self.buffer[start..stop])));
        }
        Some((row, end))
    }
}

/// 某个位置是否像一行的开头：`i32 n_columns` + 第一列偏移 0。
fn is_row_boundary(data: &[u8]) -> bool {
    if data.len() < 4 {
        return false;
    }
    let n = i32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    if !(1..=128).contains(&n) {
        return false;
    }
    let offset_at = 4 + n as usize * 4;
    if data.len() < offset_at + 4 {
        return false;
    }
    i32::from_be_bytes([
        data[offset_at],
        data[offset_at + 1],
        data[offset_at + 2],
        data[offset_at + 3],
    ]) == 0
}

/// 一行结果 → 一条命中。
pub fn hit_from_row(row: &Row) -> Option<FileHit> {
    let mut file = None;
    let mut uri = None;
    let mut modified = None;
    let mut size = None;
    for (name, cell) in row {
        match name.as_str() {
            "file" => file = cell.as_str().map(str::to_string),
            "uri" => uri = cell.as_str().map(str::to_string),
            "mtime" => modified = cell.as_i64(),
            "size" => size = cell.as_i64().and_then(|value| u64::try_from(value).ok()),
            _ => {}
        }
    }
    let raw = file.or(uri)?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let mut hit = FileHit::from_path(path_from_uri(raw));
    hit.size = size;
    // 索引器在 fixture 数据里会给相对时间，只接受像 Unix 时间戳的值。
    hit.modified = modified.filter(|value| value.abs() > 1_000_000_000);
    hit.encoding = Some("UTF-8".into());
    Some(hit)
}

/// `file://` URI 或路径 → 本地路径。
fn path_from_uri(raw: &str) -> PathBuf {
    let Some(rest) = raw.strip_prefix("file://") else {
        return PathBuf::from(raw);
    };
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(
            percent_decode(rest).into_bytes(),
        ))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(percent_decode(rest))
    }
}

/// 最小 percent-decode。
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(value) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// GNOME LocalSearch3 后端。
pub struct LocalSearchBackend {
    /// 作用域（主目录），用于过滤不属于本用户的命中。
    base_dir: PathBuf,
    /// 探测结果缓存。
    probed: Mutex<Option<Result<(), String>>>,
}

impl Default for LocalSearchBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalSearchBackend {
    /// 构造（作用域取 `$HOME`）。
    pub fn new() -> Self {
        Self {
            base_dir: std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/")),
            probed: Mutex::new(None),
        }
    }

    /// 缓存探测结果。
    fn cached_probe(&self) -> Option<Result<(), String>> {
        self.probed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    fn store_probe(&self, result: Result<(), String>) {
        *self
            .probed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(result);
    }

    /// 连接会话总线。
    async fn connection() -> Result<zbus::Connection, BackendError> {
        timeout(CALL_TIMEOUT, zbus::Connection::session())
            .await
            .map_err(|_| BackendError::new(BACKEND_ID, "连接会话总线超时"))?
            .map_err(|error| {
                BackendError::new(BACKEND_ID, format!("连接会话总线失败：{error}"))
            })
    }

    /// 执行一次查询并读回前 [`ROW_BUDGET`] 行。
    async fn run_query(&self, query: FileQuery) -> Result<Vec<FileHit>, BackendError> {
        let connection = Self::connection().await?;
        let sparql = sparql_for(&query);
        debug!(%sparql, "file_search: LocalSearch3 query");

        let (reader, writer) = UnixStream::pair()
            .map_err(|error| BackendError::new(BACKEND_ID, format!("创建管道失败：{error}")))?;
        reader
            .set_nonblocking(false)
            .map_err(|error| BackendError::new(BACKEND_ID, format!("管道设置失败：{error}")))?;
        let read_task = tokio::task::spawn_blocking(move || read_rows(reader));

        let body = QueryBody {
            query: &sparql,
            output_stream: Fd::from(&writer),
            arguments: HashMap::new(),
        };
        let message = zbus::Message::method_call(ENDPOINT_PATH, "Query")
            .and_then(|builder| builder.destination(BUS_NAME))
            .and_then(|builder| builder.interface(ENDPOINT_INTERFACE))
            .map_err(|error| BackendError::new(BACKEND_ID, error.to_string()))?
            .build(&body)
            .map_err(|error| BackendError::new(BACKEND_ID, format!("构造 Query 失败：{error}")))?;
        connection
            .send(&message)
            .await
            .map_err(|error| BackendError::new(BACKEND_ID, format!("发送 Query 失败：{error}")))?;
        // 写端已通过消息交出去（索引器持有自己的副本），本进程用完即关。
        drop(writer);

        let rows = timeout(SEARCH_TIMEOUT, read_task)
            .await
            .map_err(|_| BackendError::new(BACKEND_ID, "读取搜索结果超时"))?
            .map_err(|error| BackendError::new(BACKEND_ID, format!("读取任务失败：{error}")))?;
        let rows = rows.map_err(|error| BackendError::new(BACKEND_ID, error))?;
        debug!(rows = rows.len(), "file_search: LocalSearch3 cursor rows");
        Ok(rows
            .into_iter()
            .filter_map(|row| hit_from_row(&row))
            .filter(|hit| {
                hit.path
                    .as_deref()
                    .is_some_and(|path| path.starts_with(&self.base_dir))
            })
            .collect())
    }

    /// 真正探测：总线名可达 + endpoint 上有 `Query` 方法。
    async fn probe_now(&self) -> Result<(), BackendError> {
        let connection = Self::connection().await?;
        let bus = zbus::fdo::DBusProxy::new(&connection)
            .await
            .map_err(|error| BackendError::new(BACKEND_ID, error.to_string()))?;
        let name = zbus::names::BusName::try_from(BUS_NAME)
            .map_err(|error| BackendError::new(BACKEND_ID, error.to_string()))?;
        let owned = bus.name_has_owner(name.clone()).await.unwrap_or(false);
        let activatable = !owned
            && bus
                .list_activatable_names()
                .await
                .map(|names| names.iter().any(|known| known.as_str() == BUS_NAME))
                .unwrap_or(false);
        if !owned && !activatable {
            return Err(BackendError::new(
                BACKEND_ID,
                "未找到 org.freedesktop.LocalSearch3（GNOME 本地索引服务）",
            ));
        }
        let proxy = zbus::Proxy::new(&connection, name, ENDPOINT_PATH, ENDPOINT_INTERFACE)
            .await
            .map_err(|error| BackendError::new(BACKEND_ID, error.to_string()))?;
        match proxy.call_method("Introspect", &()).await {
            Ok(_) => Ok(()),
            Err(error) => {
                // 索引器激活时 endpoint 可能晚一步注册，当作不可用处理即可。
                Err(BackendError::new(
                    BACKEND_ID,
                    format!("LocalSearch3 SPARQL endpoint 不可用：{error}"),
                ))
            }
        }
    }
}

/// `Query` 的参数结构（`h` 指消息 fd 列表的第 0 项）。
#[derive(Serialize, zvariant::Type)]
struct QueryBody<'a> {
    /// SPARQL 文本。
    query: &'a str,
    /// 结果管道。
    output_stream: Fd<'a>,
    /// 绑定参数。
    arguments: HashMap<String, OwnedValue>,
}

/// 后台线程：从管道读游标数据，攒够 [`ROW_BUDGET`] 行或流结束就返回。
fn read_rows(mut stream: UnixStream) -> Result<Vec<Row>, String> {
    stream
        .set_read_timeout(Some(FRAME_WAIT))
        .map_err(|error| format!("设置读超时失败：{error}"))?;
    let mut parser = CursorParser::new();
    let mut chunk = [0u8; 64 * 1024];
    let mut idle = 0u32;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => {
                parser.finish();
                break;
            }
            Ok(size) => {
                idle = 0;
                parser.push(&chunk[..size]);
                if parser.rows().len() >= ROW_BUDGET {
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                idle += 1;
                if idle > IDLE_ROUNDS && !parser.rows().is_empty() {
                    parser.finish();
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(format!("读结果管道失败：{error}")),
        }
    }
    // 关掉读端，让索引器在下一轮写的时候感知并停止。
    let _ = stream.shutdown(Shutdown::Both);
    Ok(parser.rows().to_vec())
}

#[async_trait]
impl FileSearchBackend for LocalSearchBackend {
    fn id(&self) -> &'static str {
        BACKEND_ID
    }

    fn label(&self) -> &'static str {
        "GNOME 本地索引（LocalSearch3）"
    }

    async fn probe(&self) -> Result<(), BackendError> {
        if let Some(cached) = self.cached_probe() {
            return cached.map_err(|message| BackendError::new(BACKEND_ID, message));
        }
        let result = self.probe_now().await;
        let cached = result
            .as_ref()
            .map(|_| ())
            .map_err(|error| error.message.clone());
        self.store_probe(cached);
        result
    }

    async fn search(&self, query: &FileQuery) -> Result<Vec<FileHit>, BackendError> {
        timeout(SEARCH_TIMEOUT, self.run_query(query.clone()))
            .await
            .map_err(|_| BackendError::new(BACKEND_ID, "搜索超时"))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(text: &str, exts: &[&str]) -> FileQuery {
        FileQuery {
            text: text.into(),
            exts: exts.iter().map(|ext| ext.to_string()).collect(),
            limit: 50,
        }
    }

    /// 造一行游标数据（无 langtag）。
    fn row_frame(values: &[&str], types: &[i32]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(values.len() as i32).to_be_bytes());
        for ty in types {
            bytes.extend_from_slice(&ty.to_be_bytes());
        }
        let mut offset = 0i32;
        for value in values {
            bytes.extend_from_slice(&offset.to_be_bytes());
            offset += value.len() as i32 + 1;
        }
        for value in values {
            bytes.extend_from_slice(value.as_bytes());
            bytes.push(0);
        }
        bytes
    }

    #[test]
    fn sparql_escapes_and_filters() {
        let sparql = sparql_for(&query("re\"port", &["xlsx", ".xls"]));
        assert!(sparql.contains("CONTAINS(?haystack, \"re\\\"port\")"));
        assert!(sparql.contains("ENDSWITH(?haystack, \".xlsx\")"));
        assert!(sparql.contains(" || ENDSWITH(?haystack, \".xls\")"));
        assert!(sparql.ends_with("LIMIT 50"));
        let bare = sparql_for(&query("   ", &[]));
        assert!(!bare.contains("CONTAINS"));
        assert!(!bare.contains("ENDSWITH"));
    }

    #[test]
    fn parses_cursor_frames() {
        let mut data = Vec::new();
        data.extend(row_frame(
            &["/home/a/报告.xlsx", "/home/a/报告.xlsx", "0", "42"],
            &[1, 1, 3, 3],
        ));
        data.extend(row_frame(
            &["/home/a/b.pdf", "/home/a/b.pdf", "0", "7"],
            &[1, 1, 3, 3],
        ));
        let mut parser = CursorParser::new();
        for chunk in data.chunks(7) {
            parser.push(chunk);
        }
        parser.finish();
        assert_eq!(parser.rows().len(), 2, "{:?}", parser.rows());
        let hit = hit_from_row(&parser.rows()[0]).expect("命中");
        assert_eq!(hit.name, "报告.xlsx");
        assert_eq!(hit.size, Some(42));
        assert_eq!(hit.modified, None);
    }

    #[test]
    fn stop_accepts_trailing_row() {
        let mut data = row_frame(&["/tmp/a.txt", "/tmp/a.txt", "0", "1"], &[1, 1, 3, 3]);
        data.extend(row_frame(&["/tmp/b.txt", "/tmp/b.txt", "0", "1"], &[1, 1, 3, 3]));
        let mut parser = CursorParser::new();
        parser.push(&data);
        assert_eq!(parser.rows().len(), 1, "第二行缺边界，先卡住");
        parser.stop();
        assert_eq!(parser.rows().len(), 2);
        parser.finish();
        assert_eq!(parser.rows().len(), 2);
    }

    #[test]
    fn trims_uri() {
        assert_eq!(
            path_from_uri("file:///home/a/%E6%8A%A5%E5%91%8A.pdf"),
            PathBuf::from("/home/a/报告.pdf")
        );
        assert_eq!(path_from_uri("/tmp/a.txt"), PathBuf::from("/tmp/a.txt"));
    }

    #[test]
    fn ignores_relative_mtimes() {
        let row = vec![
            ("file".to_string(), ValueCell::Text("/tmp/x".into())),
            ("mtime".to_string(), ValueCell::Integer(12345)),
        ];
        assert_eq!(hit_from_row(&row).unwrap().modified, None);
    }
}
