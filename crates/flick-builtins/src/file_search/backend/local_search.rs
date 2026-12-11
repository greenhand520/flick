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

use std::collections::{HashMap, HashSet};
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

/// 后台读线程两次尝试之间的间隔。
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// 整体搜索的最长等待（含 D-Bus 调用与读回）。
const SEARCH_TIMEOUT: Duration = Duration::from_secs(8);

/// 单次 D-Bus 调用的最长等待。
const CALL_TIMEOUT: Duration = Duration::from_secs(3);

/// 读到过数据后，安静这么久就认为这一批已经写完：把缓冲区里剩下的整行
/// 解析掉、关掉读端收尾。
///
/// 索引器是把整个游标一次写进管道的（实测 4KB~45KB 一次 `write` 到位，
/// 之后再没有任何数据，也不关管道），所以这里只需要等「同一次写入的后半段」
/// 落地。取 40ms 足够覆盖管道缓冲被分批唤醒的情况，又比原先等 2 秒快了
/// 整整一个量级。
const SETTLE: Duration = Duration::from_millis(40);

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
        filter.push_str("STRENDS(?haystack, \".");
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

/// 一帧的块头。
struct Header {
    /// 列数。
    n: usize,
    /// 每列的取值类型。
    types: Vec<ValueType>,
    /// 每列的分隔符偏移（相对块头末尾 `base`）。
    offsets: Vec<usize>,
}

impl Header {
    /// 尝试在 `data[at..]` 处解析一个块头；成功时返回块头与块头长度。
    ///
    /// 实机数据（GNOME LocalSearch3，`TrackerEndpointDBus::write_cursor`）：
    /// `n`、每列类型、每列偏移全是小端 `gint32`。偏移**相对块头末尾 `base`**，
    /// 且**包含分隔 NUL**：
    ///
    /// - 第 0 列从 `base` 开始，**不带前置 NUL**（偏移 0 的哨兵）；
    /// - 第 i+1 列从上一列的结束 NUL 起算，所以它的字节区间包含前置 NUL；
    /// - `base + offsets[i]` 就是第 `i` 列允许的最后一个字节（含结尾 NUL），
    ///   即第二列起从 `base + offsets[i-1]`（前置 NUL）到 `base + offsets[i]`。
    ///
    /// 因此一行的总长度就是 `base + offsets[n-1]`：首列到末列一路覆盖完，
    /// 不需要扫描找结尾 NUL。
    fn parse(data: &[u8], at: usize) -> Option<(Self, usize)> {
        let rest = data.get(at..)?;
        let int_at = |offset: usize| -> Option<i32> {
            let bytes = rest.get(offset..offset + 4)?;
            Some(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        };
        let raw_n = int_at(0)?;
        let n = usize::try_from(raw_n)
            .ok()
            .filter(|n| (1..=128).contains(n))?;
        // 块头 = 列数 + 每列类型 + 每列偏移，定长。
        let base = 4 + n * 8;
        if rest.len() < base {
            return None;
        }
        let mut types = Vec::with_capacity(n);
        let mut offsets = Vec::with_capacity(n);
        for index in 0..n {
            types.push(ValueType::from_raw(int_at(4 + index * 4)?));
            offsets.push(usize::try_from(int_at(4 + n * 4 + index * 4)?).ok()?);
        }
        // 偏移必须落在块内且严格递增（每列至少一个字节）。
        let mut previous = None;
        for offset in &offsets {
            if *offset >= rest.len() || previous.is_some_and(|p| *offset <= p) {
                return None;
            }
            previous = Some(*offset);
        }
        // 第 0 列从块头末尾起，不应带前置 NUL：分隔 NUL 只有 `n - 1` 个，
        // 但首列后面就有一个，所以首字节必须非 NUL。
        if rest[base] == 0 {
            return None;
        }
        Some((Self { n, types, offsets }, base))
    }

    /// 第 `index` 列值的绝对起点。
    ///
    /// 实机字节里列与列之间恰好一个 NUL：`offsets[i]` 是第 i 列值**后面**
    /// 那个 NUL 的位置，所以第 i 列的值从 `offsets[i-1] + 1` 起（第 0 列
    /// 紧贴块头）。
    fn start(&self, base: usize, index: usize) -> usize {
        if index == 0 {
            base
        } else {
            base + self.offsets[index - 1] + 1
        }
    }

    /// 第 `index` 列值的绝对终点（不含结尾 NUL = `offsets[index]` 处）。
    fn stop(&self, base: usize, index: usize) -> usize {
        base + self.offsets[index]
    }

    /// 一行的总长度（含末列结尾 NUL）。
    fn row_len(&self, base: usize) -> Option<usize> {
        Some(base + *self.offsets.last()? + 1)
    }
}

/// 读取游标字节流的状态机。
///
/// 一行的布局是「定长块头 + 定长长度的值段」：块头里的偏移已经给出每列
/// 结尾 NUL 的位置，所以只要字节够长就能切出一整行，无需扫描分隔符。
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

    /// 追加一段游标字节。
    pub fn push(&mut self, chunk: &[u8]) {
        self.buffer.extend_from_slice(chunk);
    }

    /// 已解析的行。
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// 解析缓冲区里所有「后面还有完整一行」的行。
    ///
    /// 返回 `true` 表示消费掉了字节（可以继续读）。
    pub fn parse_frames(&mut self) -> bool {
        let mut progressed = false;
        while let Some((row, consumed)) = self.split_at_boundary() {
            self.buffer.drain(..consumed);
            self.rows.push(row);
            progressed = true;
        }
        progressed
    }

    /// 数据流结束：把缓冲区里剩下的完整行全部解析掉。
    pub fn finish(&mut self) {
        self.parse_frames();
        self.buffer.clear();
    }

    /// 索引器停写但连接没关：与 [`Self::finish`] 相同，只解析完整行。
    pub fn stop(&mut self) {
        self.parse_frames();
    }

    /// 从缓冲区头部切出一行。
    ///
    /// 行尾位置由块头直接给出（`base + offsets[n-1]` 是末列结尾 NUL），
    /// 字节没到齐时返回 `None` 等下一次读取。
    fn split_at_boundary(&self) -> Option<(Row, usize)> {
        let data: &[u8] = &self.buffer;
        let (header, base) = Header::parse(data, 0)?;
        let end = header.row_len(base)?;
        if end > data.len() {
            return None;
        }
        let mut row = Vec::with_capacity(header.n);
        for index in 0..header.n {
            let start = header.start(base, index);
            let stop = header.stop(base, index);
            if stop < start || stop > data.len() {
                return None;
            }
            let name = COLUMNS.get(index).copied().unwrap_or("col").to_string();
            let payload = &data[start..stop];
            let payload = payload.strip_prefix(&[0u8][..]).unwrap_or(payload);
            row.push((name, decode_cell(header.types[index], payload)));
        }
        Some((row, end))
    }
}

/// 一行结果 → 一条命中。
pub fn hit_from_row(row: &Row) -> Option<FileHit> {
    let mut file = None;
    let mut uri = None;
    let mut modified = None;
    let mut mtime = None;
    let mut size = None;
    for (name, cell) in row {
        match name.as_str() {
            "file" => file = cell.as_str().map(str::to_string),
            "uri" => uri = cell.as_str().map(str::to_string),
            "mtime" => {
                modified = cell.as_i64();
                mtime = cell.as_str().map(str::to_string);
            }
            "size" => size = cell.as_i64().and_then(|value| u64::try_from(value).ok()),
            _ => {}
        }
    }
    // `?file` 只是文件名，`?uri` 才是路径，所以按两者特性选。
    let raw = if file.as_deref().is_some_and(|value| value.contains('/')) {
        file.or(uri)
    } else {
        uri.or(file)
    }?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let mut hit = FileHit::from_path(path_from_uri(raw));
    hit.size = size;
    // 索引器可能给 ISO-8601（`2026-12-01T07:34:55Z`），也可能给 Unix 时间戳；
    // 相对时间之类不可信的值一律丢弃。
    hit.modified = modified.or_else(|| mtime.as_deref().and_then(parse_iso8601));
    hit.modified = hit.modified.filter(|value| value.abs() > 1_000_000_000);
    hit.encoding = Some("UTF-8".into());
    Some(hit)
}

/// 行 → 命中：按路径去重，并按查询词打相关度、从高到低排序。
///
/// 索引器对同一个文件可能返回多条（解释层与内容层各一条、内容重复时同路径
/// 多行），不去重界面上就是一堆重复项；而 SPARQL 的顺序也不是分值，界面的
/// 「按相关度」排序要靠这里算出来。
pub fn dedupe_and_score(rows: Vec<Row>, query: &str) -> Vec<FileHit> {
    let mut seen = HashSet::new();
    let mut hits: Vec<FileHit> = rows
        .iter()
        .filter_map(hit_from_row)
        .filter(|hit| match &hit.path {
            Some(path) => seen.insert(path.clone()),
            None => true,
        })
        .collect();
    for hit in &mut hits {
        hit.relevance = crate::file_search::query::score(hit, query);
    }
    hits.sort_by(|a, b| {
        b.relevance
            .partial_cmp(&a.relevance)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.name.cmp(&b.name))
    });
    hits
}

/// 解析 `2026-12-01T07:34:55Z` 这类 UTC 时间戳（不引入日期库的最小实现）。
fn parse_iso8601(text: &str) -> Option<i64> {
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let field = |range: std::ops::Range<usize>| -> Option<i64> {
        std::str::from_utf8(bytes.get(range)?).ok()?.parse().ok()
    };
    let (year, month, day) = (field(0..4)?, field(5..7)?, field(8..10)?);
    let (hour, minute, second) = (field(11..13)?, field(14..16)?, field(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || !(0..24).contains(&hour) {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// 公历日期 → 自 1970-01-01 起的天数（Howard Hinnant 的 `days_from_civil`）。
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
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
    /// 探测结果缓存。
    probed: Mutex<Option<Result<(), String>>>,
}

impl Default for LocalSearchBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalSearchBackend {
    /// 构造。
    pub fn new() -> Self {
        Self {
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
            .map_err(|error| BackendError::new(BACKEND_ID, format!("连接会话总线失败：{error}")))
    }

    /// 执行一次查询并读回前 [`ROW_BUDGET`] 行。
    async fn run_query(&self, query: FileQuery) -> Result<Vec<FileHit>, BackendError> {
        let connection = Self::connection().await?;
        let sparql = sparql_for(&query);
        debug!(%sparql, "file_search: LocalSearch3 query");

        let (reader, writer) = UnixStream::pair()
            .map_err(|error| BackendError::new(BACKEND_ID, format!("创建管道失败：{error}")))?;

        let body = QueryBody {
            query: &sparql,
            output_stream: Fd::from(&writer),
            arguments: HashMap::new(),
        };
        // 必须走普通方法调用（而不是 `Message::method_call .. build(..)` + `send`）：
        // 索引器分页写管道，每写满一页就要等 zbus 的内部消息循环把下一轮的
        // 写操作送回本连接；用 `send` 绕过消息循环会让后续数据永远送不回来，
        // 只有第一页能读到。
        let columns = timeout(
            CALL_TIMEOUT,
            connection.call_method(
                Some(BUS_NAME),
                ENDPOINT_PATH,
                Some(ENDPOINT_INTERFACE),
                "Query",
                &body,
            ),
        )
        .await
        .map_err(|_| BackendError::new(BACKEND_ID, "调用 Query 超时"))?
        .map_err(|error| BackendError::new(BACKEND_ID, format!("调用 Query 失败：{error}")))?
        .body()
        .deserialize::<Vec<String>>()
        .map_err(|error| BackendError::new(BACKEND_ID, format!("解析列名失败：{error}")))?;

        // 本进程这份写端不能立刻关：索引器关闭自己那份最多还要两轮写
        // （见 `tracker-endpoint-dbus.c` 的 write_cursor），太早关闭会让它
        // 在连上写到一半就 EPIPE。这里由一个后台任务在所有读取结束后关闭。
        let _keepalive = tokio::spawn(async move {
            // 写端最终由读侧释放：先等一段时间再丢弃。
            tokio::time::sleep(SEARCH_TIMEOUT + Duration::from_secs(1)).await;
            drop(writer);
        });

        let rows = timeout(
            SEARCH_TIMEOUT,
            tokio::task::spawn_blocking(move || read_rows(reader)),
        )
        .await
        .map_err(|_| BackendError::new(BACKEND_ID, "读取搜索结果超时"))?
        .map_err(|error| BackendError::new(BACKEND_ID, format!("读取任务失败：{error}")))?;
        let rows = rows.map_err(|error| BackendError::new(BACKEND_ID, error))?;
        debug!(
            rows = rows.len(),
            columns = columns.len(),
            "file_search: LocalSearch3 cursor rows"
        );
        // 不做「只在 $HOME 之下」的过滤：索引器索引的是本用户的挂载点
        // （挂载到 /mnt、/run/media 之类的目录），按主目录裁剪会把外挂盘的
        // 结果全部丢掉。
        //
        // 同一个文件可能被索引成多条（解释层 / 内容层各一条，或者内容重复
        // 时出现同路径多行），这里按路径去重，保留第一条。
        Ok(dedupe_and_score(rows, &query.text))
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
        // 探测用 `org.freedesktop.DBus.Peer.Ping`：它与 endpoint 的真实接口无关，
        // 又只有 endpoint 对象存在时才应成功。
        //
        // 注意不能拿 `Introspect` 探测：`zbus::Proxy::call_method` 只允许调用
        // proxy 接口上声明过的方法，`Introspect` 属于 `DBus.Introspectable`，
        // 会被 zbus 在本地直接拒绝（`UnknownMethod`），无论服务端是否可用。
        let proxy = zbus::Proxy::new(
            &connection,
            name,
            ENDPOINT_PATH,
            "org.freedesktop.DBus.Peer",
        )
        .await
        .map_err(|error| BackendError::new(BACKEND_ID, error.to_string()))?;
        match proxy.call_method("Ping", &()).await {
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
///
/// 读端保持非阻塞 + 轮询（而不是 `set_read_timeout`）：管道里是消息式数据，
/// 一次 `read` 拿到的可能只是半行；阻塞读会让「索引器还在写、本线程却已经
/// 读到 EOF」这类时序问题变成偶发丢行，轮询则能明确区分「暂时没数据」和
/// 「对端已关闭」。
fn read_rows(mut stream: UnixStream) -> Result<Vec<Row>, String> {
    stream
        .set_nonblocking(true)
        .map_err(|error| format!("设置非阻塞失败：{error}"))?;
    let mut parser = CursorParser::new();
    let mut chunk = [0u8; 64 * 1024];
    let mut last_data: Option<std::time::Instant> = None;
    loop {
        match stream.read(&mut chunk) {
            // 索引器一般不会自己关管道，走到这里说明它主动收尾了。
            Ok(0) => {
                parser.finish();
                break;
            }
            Ok(size) => {
                last_data = Some(std::time::Instant::now());
                parser.push(&chunk[..size]);
                // 每次都尽量把缓冲区里的整行解析掉：一行至少要等下一行的
                // 块头出现才算完整，攒着不解析会让缓冲区越滚越大。
                parser.parse_frames();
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
                // 已经收到数据、并且安静了 `SETTLE`：这一批写完了。把缓冲区里
                // 剩下的整行收下来，末尾半行丢弃（后面没有数据了）。
                if last_data.is_some_and(|at| at.elapsed() >= SETTLE) {
                    parser.parse_frames();
                    parser.finish();
                    break;
                }
                std::thread::sleep(POLL_INTERVAL);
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
        "LocalSearch3"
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

    #[test]
    fn parses_synthetic_local_search_payload() {
        // 同一条结果里混着 ASCII、非 ASCII 和整数列，用来盯住字节布局：
        // 小端块头、偏移指向每列结尾 NUL、首列紧贴块头。数据是构造的，
        // 不含任何真实路径。
        let temp = temp_dir();
        let dir = temp.path();
        let files = [
            dir.join("季度报告 2026.pdf"),
            dir.join("notes.txt"),
            dir.join("数据.tar.gz"),
            dir.join("readme.md"),
            dir.join("图片 01.png"),
        ];
        let mut data = Vec::new();
        for (index, file) in files.iter().enumerate() {
            let uri = format!("file://{}", file.display());
            let size = (index as i64 + 1) * 128;
            let name = file.display().to_string();
            let size = size.to_string();
            data.extend(row_frame(
                &[&name, &uri, "2026-01-02T03:04:05Z", &size],
                &[2, 1, 5, 3],
            ));
        }
        let mut parser = CursorParser::new();
        for chunk in data.chunks(97) {
            parser.push(chunk);
            parser.parse_frames();
        }
        parser.finish();
        let rows = parser.rows();
        assert_eq!(rows.len(), files.len(), "{rows:?}");
        for (index, file) in files.iter().enumerate() {
            let hit = hit_from_row(&rows[index]).expect("命中");
            assert_eq!(hit.path.as_deref(), Some(file.as_path()));
            assert_eq!(hit.name, file.file_name().unwrap().to_string_lossy());
            assert_eq!(hit.size, Some(((index as i64 + 1) * 128) as u64));
            assert!(hit.modified.is_some(), "ISO-8601 应解析成时间戳");
        }
    }

    /// 回归：同一个文件被索引成多条时要合并，且相关度不能永远是 0
    /// （否则界面「按相关度」排序等于没排）。
    #[test]
    fn dedupes_by_path_and_scores() {
        let temp = temp_dir();
        let dir = temp.path();
        let pdf = dir.join("demo.pdf");
        let folder = dir.join("demo");
        let mut data = Vec::new();
        // 索引器会把同一个文件报在多条结果里，路径完全相同：只留一条。
        let pdf_name = pdf.display().to_string();
        let pdf_uri = format!("file://{pdf_name}");
        for _ in 0..3 {
            data.extend(row_frame(&[&pdf_name, &pdf_uri], &[2, 1]));
        }
        let folder_name = folder.display().to_string();
        let folder_uri = format!("file://{folder_name}");
        data.extend(row_frame(&[&folder_name, &folder_uri], &[2, 1]));
        let mut parser = CursorParser::new();
        parser.push(&data);
        parser.finish();
        let rows = parser.rows().to_vec();
        assert_eq!(rows.len(), 4, "去重前 4 行");
        let merged = dedupe_and_score(rows, "demo");
        let names: Vec<&str> = merged.iter().map(|hit| hit.name.as_str()).collect();
        assert_eq!(names, vec!["demo", "demo.pdf"]);
        let paths: std::collections::HashSet<_> =
            merged.iter().filter_map(|hit| hit.path.clone()).collect();
        assert_eq!(paths.len(), merged.len(), "不应再有同路径重复");
        assert!(
            merged[0].relevance > merged[1].relevance,
            "文件名更短更贴合应排前"
        );
    }

    /// 每次调用给一个独立的临时目录（用完由守卫删除）。
    fn temp_dir() -> tempfile::TempDir {
        tempfile::tempdir().expect("临时目录")
    }

    /// 造一行游标数据。
    ///
    /// 布局与实机一致：小端块头（列数、每列类型、每列偏移），偏移是**每列
    /// 结尾 NUL 相对块头末尾的位置**；第 0 列紧接块头且不带前置 NUL，其余
    /// 列前面各带一个分隔 NUL。
    fn row_frame(values: &[&str], types: &[i32]) -> Vec<u8> {
        let n = values.len();
        let base = 4 + n * 8;
        // 偏移相对块头末尾：第 0 列紧跟块头，其余列前面各有一个分隔 NUL。
        let mut ends = Vec::with_capacity(n);
        let mut position = base;
        for (index, value) in values.iter().enumerate() {
            if index > 0 {
                position += 1;
            }
            position += value.len();
            ends.push(position - base);
            position += 1;
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(n as i32).to_le_bytes());
        for ty in types {
            bytes.extend_from_slice(&ty.to_le_bytes());
        }
        for end in ends {
            bytes.extend_from_slice(&(end as i32).to_le_bytes());
        }
        for (index, value) in values.iter().enumerate() {
            if index > 0 {
                bytes.push(0);
            }
            bytes.extend_from_slice(value.as_bytes());
            bytes.push(0);
        }
        bytes
    }

    #[test]
    fn sparql_escapes_and_filters() {
        let sparql = sparql_for(&query("re\"port", &["xlsx", ".xls"]));
        assert!(sparql.contains("CONTAINS(?haystack, \"re\\\"port\")"));
        assert!(sparql.contains("STRENDS(?haystack, \".xlsx\")"));
        assert!(sparql.contains(" || STRENDS(?haystack, \".xls\")"));
        assert!(sparql.ends_with("LIMIT 50"));
        let bare = sparql_for(&query("   ", &[]));
        assert!(!bare.contains("CONTAINS"));
        assert!(!bare.contains("STRENDS"));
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
            parser.parse_frames();
        }
        parser.finish();
        assert_eq!(parser.rows().len(), 2, "{:?}", parser.rows());
        let hit = hit_from_row(&parser.rows()[0]).expect("命中");
        assert_eq!(hit.name, "报告.xlsx");
        assert_eq!(hit.size, Some(42));
        assert_eq!(hit.modified, None);
    }

    #[test]
    fn parses_all_complete_rows() {
        let mut data = row_frame(&["/tmp/a.txt", "/tmp/a.txt", "0", "1"], &[1, 1, 3, 3]);
        data.extend(row_frame(
            &["/tmp/b.txt", "/tmp/b.txt", "0", "1"],
            &[1, 1, 3, 3],
        ));
        let mut parser = CursorParser::new();
        parser.push(&data);
        // 行尾由块头直接给出：两行都在缓冲区里，一次就能全部解析。
        assert!(parser.parse_frames());
        assert_eq!(parser.rows().len(), 2);
        parser.stop();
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
