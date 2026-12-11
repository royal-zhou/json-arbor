//! Streaming direct parser. Values are written straight into the compact arena;
//! files are read through a 64 KB sliding buffer so opening large files never
//! buffers the entire raw file in RAM.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::{Document, Kind, NodeId, SourceKind, NIL};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Syntax,
    Trailing,
    Empty,
}

#[derive(Clone, Debug)]
pub struct ParseError {
    pub message: String,
    pub line: u32,
    pub column: u32,
    pub snippet: String,
    pub kind: ErrorKind,
}

impl ParseError {
    pub fn display(&self) -> String {
        format!(
            "{} (第 {} 行，第 {} 列)\n{}",
            self.message, self.line, self.column, self.snippet
        )
    }
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.display())
    }
}

impl std::error::Error for ParseError {}

pub struct Parsed {
    pub doc: Document,
}

const MAX_DEPTH: u32 = 4096;
const STREAM_BUF_CAP: usize = 64 * 1024;
const SMALL_OBJ_LIMIT: usize = 16;

enum ByteSource<'a> {
    Slice {
        buf: &'a [u8],
        pos: usize,
    },
    Stream {
        reader: BufReader<File>,
        buf: Vec<u8>,
        pos: usize,
        len: usize,
        eof: bool,
        base_offset: u64,
    },
}

impl<'a> ByteSource<'a> {
    fn from_slice(buf: &'a [u8]) -> Self {
        let pos = if buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
            3
        } else {
            0
        };
        Self::Slice { buf, pos }
    }

    fn from_file(file: File) -> Result<Self, String> {
        let mut reader = BufReader::with_capacity(STREAM_BUF_CAP, file);
        let mut buf = vec![0u8; STREAM_BUF_CAP];
        let len = read_full_chunk(&mut reader, &mut buf).map_err(|e| format!("读取失败：{e}"))?;
        let eof = len == 0;
        let pos = if len >= 3 && buf[..3] == [0xEF, 0xBB, 0xBF] {
            3
        } else {
            0
        };
        Ok(Self::Stream {
            reader,
            buf,
            pos,
            len,
            eof,
            base_offset: 0,
        })
    }

    #[inline]
    fn byte_offset(&self) -> u64 {
        match self {
            Self::Slice { pos, .. } => *pos as u64,
            Self::Stream {
                base_offset, pos, ..
            } => base_offset + *pos as u64,
        }
    }

    #[inline]
    fn peek(&mut self) -> Result<Option<u8>, String> {
        match self {
            Self::Slice { buf, pos } => Ok(buf.get(*pos).copied()),
            Self::Stream {
                reader,
                buf,
                pos,
                len,
                eof,
                base_offset,
            } => {
                if *pos < *len {
                    return Ok(Some(buf[*pos]));
                }
                if *eof {
                    return Ok(None);
                }
                refill_stream(reader, buf, pos, len, eof, base_offset)?;
                Ok(if *pos < *len { Some(buf[*pos]) } else { None })
            }
        }
    }

    #[inline]
    fn ensure_avail(&mut self, needed: usize) -> Result<usize, String> {
        match self {
            Self::Slice { buf, pos } => Ok(buf.len().saturating_sub(*pos)),
            Self::Stream {
                reader,
                buf,
                pos,
                len,
                eof,
                base_offset,
            } => {
                let avail = *len - *pos;
                if avail >= needed || *eof {
                    return Ok(avail);
                }
                refill_stream(reader, buf, pos, len, eof, base_offset)?;
                Ok(*len - *pos)
            }
        }
    }

    #[inline]
    fn window(&self) -> (&[u8], usize) {
        match self {
            Self::Slice { buf, pos } => (buf, *pos),
            Self::Stream { buf, pos, len, .. } => (&buf[..*len], *pos),
        }
    }

    #[inline]
    fn advance(&mut self, n: usize) {
        match self {
            Self::Slice { pos, .. } => *pos += n,
            Self::Stream { pos, .. } => *pos += n,
        }
    }
}

fn read_full_chunk(reader: &mut BufReader<File>, dst: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < dst.len() {
        let n = reader.read(&mut dst[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

fn refill_stream(
    reader: &mut BufReader<File>,
    buf: &mut [u8],
    pos: &mut usize,
    len: &mut usize,
    eof: &mut bool,
    base_offset: &mut u64,
) -> Result<(), String> {
    let rem = *len - *pos;
    if rem > 0 && *pos > 0 {
        buf.copy_within(*pos..*len, 0);
    }
    *base_offset += *pos as u64;
    *pos = 0;
    *len = rem;
    let n = read_full_chunk(reader, &mut buf[rem..]).map_err(|e| format!("读取失败：{e}"))?;
    if n == 0 {
        *eof = true;
    } else {
        *len += n;
    }
    Ok(())
}

pub fn load_file(path: &Path, progress: Option<&AtomicU64>) -> Result<Parsed, ParseError> {
    let file = File::open(path).map_err(|e| ParseError {
        message: format!("无法打开文件：{e}"),
        line: 1,
        column: 1,
        snippet: String::new(),
        kind: ErrorKind::Syntax,
    })?;
    let source = ByteSource::from_file(file).map_err(|message| ParseError {
        message,
        line: 1,
        column: 1,
        snippet: String::new(),
        kind: ErrorKind::Syntax,
    })?;
    match parse_source_one(source, progress) {
        Ok(parsed) => Ok(parsed),
        Err(err) if err.kind == ErrorKind::Trailing && file_has_newline(path) => {
            parse_jsonl_file(path, progress)
        }
        Err(err) => Err(err),
    }
}

fn file_has_newline(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 64 * 1024];
    loop {
        match f.read(&mut buf) {
            Ok(0) => return false,
            Ok(n) => {
                if buf[..n].contains(&b'\n') {
                    return true;
                }
            }
            Err(_) => return false,
        }
    }
}

fn parse_jsonl_file(path: &Path, progress: Option<&AtomicU64>) -> Result<Parsed, ParseError> {
    let file = File::open(path).map_err(|e| ParseError {
        message: format!("无法打开文件：{e}"),
        line: 1,
        column: 1,
        snippet: String::new(),
        kind: ErrorKind::Syntax,
    })?;
    let mut reader = BufReader::with_capacity(STREAM_BUF_CAP, file);
    let mut doc = Document::new();
    let root = doc.alloc(Kind::Array, NIL, None);
    doc.root = root;
    let mut line_buf = Vec::with_capacity(1024);
    let mut children = Vec::new();
    let mut line_no = 1u32;
    let mut bytes_read = 0u64;
    let mut first_line = true;

    loop {
        line_buf.clear();
        let n = reader.read_until(b'\n', &mut line_buf).map_err(|e| ParseError {
            message: format!("读取失败：{e}"),
            line: line_no,
            column: 1,
            snippet: String::new(),
            kind: ErrorKind::Syntax,
        })?;
        if n == 0 {
            break;
        }
        bytes_read += n as u64;
        let mut slice: &[u8] = &line_buf;
        if first_line {
            first_line = false;
            slice = slice.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(slice);
        }
        if slice.last() == Some(&b'\n') {
            slice = &slice[..slice.len() - 1];
        }
        if slice.last() == Some(&b'\r') {
            slice = &slice[..slice.len() - 1];
        }
        let trimmed = trim_ascii(slice);
        if !trimmed.is_empty() {
            let child = match parse_line(&mut doc, trimmed) {
                Ok(id) => id,
                Err(mut err) => {
                    err.line = line_no;
                    err.message = format!("JSONL 第 {line_no} 行：{}", err.message);
                    return Err(err);
                }
            };
            children.push(child);
        }
        if let Some(p) = progress {
            p.store(bytes_read, Ordering::Relaxed);
        }
        line_no = line_no.saturating_add(1);
    }

    if children.is_empty() {
        return Err(ParseError {
            message: "JSONL 中没有值".into(),
            line: 1,
            column: 1,
            snippet: String::new(),
            kind: ErrorKind::Empty,
        });
    }
    doc.set_parsed_children(root, &children);
    let count = children.len();
    drop(children);
    drop(line_buf);
    doc.finish_load(SourceKind::JsonLines);
    if doc.warnings.len() < 8 {
        doc.warnings
            .push(format!("已按 JSONL 载入为数组，共 {count} 行"));
    }
    Ok(Parsed { doc })
}

pub fn load_document(bytes: &[u8], progress: Option<&AtomicU64>) -> Result<Parsed, ParseError> {
    if bytes.is_empty() || trim_ascii(bytes).is_empty() {
        return Err(ParseError {
            message: "文件是空的".into(),
            line: 1,
            column: 1,
            snippet: String::new(),
            kind: ErrorKind::Empty,
        });
    }
    match parse_one(bytes, progress) {
        Ok(parsed) => Ok(parsed),
        Err(err) if err.kind == ErrorKind::Trailing && looks_like_jsonl(bytes) => {
            parse_jsonl(bytes, progress)
        }
        Err(err) => Err(err),
    }
}

pub fn parse_one(bytes: &[u8], progress: Option<&AtomicU64>) -> Result<Parsed, ParseError> {
    parse_source_one(ByteSource::from_slice(bytes), progress)
}

fn parse_source_one(source: ByteSource<'_>, progress: Option<&AtomicU64>) -> Result<Parsed, ParseError> {
    let mut doc = Document::new();
    let mut parser = Parser::new(source, &mut doc, progress);
    parser.skip_ws()?;
    if parser.eof()? {
        return Err(parser.err_kind("文件是空的", ErrorKind::Empty));
    }
    let root = parser.parse_value(NIL, None, 0)?;
    parser.doc.root = root;
    parser.skip_ws()?;
    if !parser.eof()? {
        return Err(parser.err_kind(
            "文件包含多个 JSON 值。如果这是 JSONL，每一行应是一个 JSON 值",
            ErrorKind::Trailing,
        ));
    }
    parser.flush_warnings();
    drop(parser);
    doc.finish_load(SourceKind::Json);
    Ok(Parsed { doc })
}

/// Parse a JSON value into an existing document. On failure the document is
/// rolled back to the checkpoint taken at entry.
pub fn parse_value_into(doc: &mut Document, bytes: &[u8]) -> Result<NodeId, ParseError> {
    let cp = doc.checkpoint();
    let mut parser = Parser::new(ByteSource::from_slice(bytes), doc, None);
    parser.skip_ws()?;
    if parser.eof()? {
        return Err(parser.err_kind("JSON 是空的", ErrorKind::Empty));
    }
    let id = match parser.parse_value(NIL, None, 0) {
        Ok(id) => id,
        Err(err) => {
            parser.doc.rollback(cp);
            return Err(err);
        }
    };
    parser.skip_ws()?;
    if !parser.eof()? {
        let err = parser.err_kind("只能包含一个 JSON 值", ErrorKind::Trailing);
        parser.doc.rollback(cp);
        return Err(err);
    }
    Ok(id)
}

fn parse_line(doc: &mut Document, bytes: &[u8]) -> Result<NodeId, ParseError> {
    let mut parser = Parser::new(ByteSource::from_slice(bytes), doc, None);
    parser.skip_ws()?;
    if parser.eof()? {
        return Err(parser.err_kind("JSON 是空的", ErrorKind::Empty));
    }
    let id = parser.parse_value(NIL, None, 0)?;
    parser.skip_ws()?;
    if !parser.eof()? {
        return Err(parser.err_kind("只能包含一个 JSON 值", ErrorKind::Trailing));
    }
    Ok(id)
}

fn parse_jsonl(bytes: &[u8], progress: Option<&AtomicU64>) -> Result<Parsed, ParseError> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let mut doc = Document::new();
    let root = doc.alloc(Kind::Array, NIL, None);
    doc.root = root;
    let mut children = Vec::new();
    let mut line_no = 1u32;
    let mut start = 0usize;
    for i in 0..=bytes.len() {
        if i == bytes.len() || bytes[i] == b'\n' {
            let mut line = &bytes[start..i.min(bytes.len())];
            if line.last() == Some(&b'\r') {
                line = &line[..line.len() - 1];
            }
            let trimmed = trim_ascii(line);
            if !trimmed.is_empty() {
                let child = match parse_line(&mut doc, trimmed) {
                    Ok(id) => id,
                    Err(mut err) => {
                        err.line = line_no;
                        err.message = format!("JSONL 第 {line_no} 行：{}", err.message);
                        return Err(err);
                    }
                };
                children.push(child);
            }
            if let Some(p) = progress {
                p.store(i as u64, Ordering::Relaxed);
            }
            line_no = line_no.saturating_add(1);
            start = i + 1;
        }
    }
    if children.is_empty() {
        return Err(ParseError {
            message: "JSONL 中没有值".into(),
            line: 1,
            column: 1,
            snippet: String::new(),
            kind: ErrorKind::Empty,
        });
    }
    doc.set_parsed_children(root, &children);
    doc.finish_load(SourceKind::JsonLines);
    if doc.warnings.len() < 8 {
        doc.warnings
            .push(format!("已按 JSONL 载入为数组，共 {} 行", children.len()));
    }
    Ok(Parsed { doc })
}

fn looks_like_jsonl(bytes: &[u8]) -> bool {
    bytes.contains(&b'\n')
}

fn trim_ascii(bytes: &[u8]) -> &[u8] {
    let mut s = 0;
    let mut e = bytes.len();
    while s < e && bytes[s].is_ascii_whitespace() {
        s += 1;
    }
    while e > s && bytes[e - 1].is_ascii_whitespace() {
        e -= 1;
    }
    &bytes[s..e]
}

struct Parser<'a> {
    source: ByteSource<'a>,
    line: u32,
    col: u32,
    doc: &'a mut Document,
    progress: Option<&'a AtomicU64>,
    last_tick: u64,
    dup_warnings: u32,
    str_buf: String,
    num_buf: String,
    child_stack: Vec<NodeId>,
}

impl<'a> Parser<'a> {
    fn new(source: ByteSource<'a>, doc: &'a mut Document, progress: Option<&'a AtomicU64>) -> Self {
        Self {
            source,
            line: 1,
            col: 1,
            doc,
            progress,
            last_tick: 0,
            dup_warnings: 0,
            str_buf: String::with_capacity(64),
            num_buf: String::with_capacity(32),
            child_stack: Vec::with_capacity(64),
        }
    }

    fn flush_warnings(&mut self) {
        if self.doc.duplicate_keys > 0 && self.dup_warnings == 0 {
            let n = self.doc.duplicate_keys;
            self.doc
                .warnings
                .push(format!("发现 {n} 个重复键，已全部保留"));
        }
        if self.doc.lone_surrogates > 0 {
            let n = self.doc.lone_surrogates;
            self.doc
                .warnings
                .push(format!("{n} 个孤立代理项已替换为 U+FFFD"));
        }
    }

    #[inline]
    fn eof(&mut self) -> Result<bool, ParseError> {
        self.peek().map(|b| b.is_none())
    }

    #[inline]
    fn peek(&mut self) -> Result<Option<u8>, ParseError> {
        self.source.peek().map_err(|m| self.err(m))
    }

    fn err(&self, message: impl Into<String>) -> ParseError {
        self.err_kind(message, ErrorKind::Syntax)
    }

    fn err_kind(&self, message: impl Into<String>, kind: ErrorKind) -> ParseError {
        ParseError {
            message: message.into(),
            line: self.line,
            column: self.col,
            snippet: self.snippet(),
            kind,
        }
    }

    fn snippet(&self) -> String {
        let (buf, pos) = self.source.window();
        let pos = pos.min(buf.len());
        let mut start = pos.saturating_sub(60);
        while start < pos && buf[start] != b'\n' && pos - start > 48 {
            start += 1;
        }
        if start < buf.len() && buf[start] == b'\n' {
            start += 1;
        }
        let end = (pos + 80).min(buf.len());
        String::from_utf8_lossy(&buf[start..end])
            .chars()
            .take(120)
            .collect()
    }

    #[inline]
    fn tick(&mut self) {
        if let Some(p) = self.progress {
            let tick = self.source.byte_offset() / 262_144;
            if tick != self.last_tick {
                self.last_tick = tick;
                p.store(self.source.byte_offset(), Ordering::Relaxed);
            }
        }
    }

    #[inline]
    fn bump(&mut self) -> Result<u8, ParseError> {
        let b = self.peek()?.ok_or_else(|| self.err("意外结束"))?;
        self.source.advance(1);
        if b == b'\n' {
            self.line = self.line.saturating_add(1);
            self.col = 1;
        } else {
            self.col = self.col.saturating_add(1);
        }
        self.tick();
        Ok(b)
    }

    fn skip_ws(&mut self) -> Result<(), ParseError> {
        loop {
            let Some(b) = self.peek()? else {
                break;
            };
            match b {
                b' ' | b'\t' => {
                    self.source.advance(1);
                    self.col = self.col.saturating_add(1);
                }
                b'\r' => {
                    self.source.advance(1);
                    if self.peek()? == Some(b'\n') {
                        self.source.advance(1);
                    }
                    self.line = self.line.saturating_add(1);
                    self.col = 1;
                }
                b'\n' => {
                    self.source.advance(1);
                    self.line = self.line.saturating_add(1);
                    self.col = 1;
                }
                _ => break,
            }
        }
        self.tick();
        Ok(())
    }

    fn parse_value(&mut self, parent: NodeId, key: Option<u32>, depth: u32) -> Result<NodeId, ParseError> {
        if depth > MAX_DEPTH {
            return Err(self.err("JSON 嵌套超过 4096 层"));
        }
        self.doc.max_depth = self.doc.max_depth.max(depth + 1);
        self.skip_ws()?;
        let b = self.peek()?.ok_or_else(|| self.err("意外结束"))?;
        let id = match b {
            b'n' => {
                self.consume(b"null")?;
                self.doc.alloc(Kind::Null, parent, key)
            }
            b't' => {
                self.consume(b"true")?;
                let id = self.doc.alloc(Kind::Bool, parent, key);
                self.doc.set_bool_value(id, true);
                id
            }
            b'f' => {
                self.consume(b"false")?;
                self.doc.alloc(Kind::Bool, parent, key)
            }
            b'"' => {
                let sid = self.parse_string()?;
                let id = self.doc.alloc(Kind::String, parent, key);
                self.doc.set_value_id(id, sid);
                id
            }
            b'[' => self.parse_array(parent, key, depth)?,
            b'{' => self.parse_object(parent, key, depth)?,
            b'-' | b'0'..=b'9' => {
                let sid = self.parse_number()?;
                let id = self.doc.alloc(Kind::Number, parent, key);
                self.doc.set_value_id(id, sid);
                id
            }
            b'/' => {
                return Err(self.err("JSON 不支持注释"));
            }
            other => {
                return Err(self.err(format!("意外字符 '{}'", byte_char(other))));
            }
        };
        Ok(id)
    }

    fn consume(&mut self, lit: &[u8]) -> Result<(), ParseError> {
        let avail = self
            .source
            .ensure_avail(lit.len() + 1)
            .map_err(|m| self.err(m))?;
        let (buf, pos) = self.source.window();
        if avail >= lit.len() && buf[pos..pos + lit.len()] == *lit {
            if buf.get(pos + lit.len()).is_some_and(is_ident_byte) {
                return Err(self.err("无效字面量"));
            }
            self.source.advance(lit.len());
            self.col = self.col.saturating_add(lit.len() as u32);
            self.tick();
            Ok(())
        } else {
            Err(self.err(format!("期望 {}", String::from_utf8_lossy(lit))))
        }
    }

    fn parse_array(&mut self, parent: NodeId, key: Option<u32>, depth: u32) -> Result<NodeId, ParseError> {
        self.bump()?; // [
        let id = self.doc.alloc(Kind::Array, parent, key);
        self.skip_ws()?;
        if self.peek()? == Some(b']') {
            self.bump()?;
            return Ok(id);
        }
        let base = self.child_stack.len();
        loop {
            let child = match self.parse_value(id, None, depth + 1) {
                Ok(c) => c,
                Err(e) => {
                    self.child_stack.truncate(base);
                    return Err(e);
                }
            };
            self.child_stack.push(child);
            self.skip_ws()?;
            match self.peek()? {
                Some(b',') => {
                    self.bump()?;
                    self.skip_ws()?;
                    if self.peek()? == Some(b']') {
                        self.child_stack.truncate(base);
                        return Err(self.err("不允许尾随逗号"));
                    }
                }
                Some(b']') => {
                    self.bump()?;
                    break;
                }
                _ => {
                    self.child_stack.truncate(base);
                    return Err(self.err("数组中期望 ',' 或 ']'"));
                }
            }
        }
        self.doc.set_parsed_children(id, &self.child_stack[base..]);
        self.child_stack.truncate(base);
        Ok(id)
    }

    fn parse_object(&mut self, parent: NodeId, key: Option<u32>, depth: u32) -> Result<NodeId, ParseError> {
        self.bump()?; // {
        let id = self.doc.alloc(Kind::Object, parent, key);
        self.skip_ws()?;
        if self.peek()? == Some(b'}') {
            self.bump()?;
            return Ok(id);
        }
        let base = self.child_stack.len();
        let mut seen_large: Option<HashSet<u32>> = None;
        loop {
            self.skip_ws()?;
            if self.peek()? != Some(b'"') {
                self.child_stack.truncate(base);
                return Err(self.err("对象键必须是字符串"));
            }
            let key_id = match self.parse_string() {
                Ok(k) => k,
                Err(e) => {
                    self.child_stack.truncate(base);
                    return Err(e);
                }
            };
            let is_dup = if let Some(set) = seen_large.as_mut() {
                !set.insert(key_id)
            } else {
                let slice = &self.child_stack[base..];
                let dup = slice
                    .iter()
                    .any(|&c| self.doc.nodes[c as usize].key() == Some(key_id));
                if slice.len() >= SMALL_OBJ_LIMIT {
                    let mut set = HashSet::with_capacity(slice.len() * 2);
                    for &c in slice {
                        if let Some(k) = self.doc.nodes[c as usize].key() {
                            set.insert(k);
                        }
                    }
                    set.insert(key_id);
                    seen_large = Some(set);
                }
                dup
            };
            if is_dup {
                self.doc.duplicate_keys += 1;
                if self.dup_warnings < 8 {
                    self.dup_warnings += 1;
                    let line = self.line;
                    let shown: String = self.doc.str(key_id).chars().take(40).collect();
                    self.doc
                        .warnings
                        .push(format!("第 {line} 行有重复键 \"{shown}\""));
                }
            }
            self.skip_ws()?;
            if self.peek()? != Some(b':') {
                self.child_stack.truncate(base);
                return Err(self.err("对象键后期望 ':'"));
            }
            self.bump()?;
            let child = match self.parse_value(id, Some(key_id), depth + 1) {
                Ok(c) => c,
                Err(e) => {
                    self.child_stack.truncate(base);
                    return Err(e);
                }
            };
            self.child_stack.push(child);
            self.skip_ws()?;
            match self.peek()? {
                Some(b',') => {
                    self.bump()?;
                    self.skip_ws()?;
                    if self.peek()? == Some(b'}') {
                        self.child_stack.truncate(base);
                        return Err(self.err("不允许尾随逗号"));
                    }
                }
                Some(b'}') => {
                    self.bump()?;
                    break;
                }
                _ => {
                    self.child_stack.truncate(base);
                    return Err(self.err("对象中期望 ',' 或 '}'"));
                }
            }
        }
        self.doc.set_parsed_children(id, &self.child_stack[base..]);
        self.child_stack.truncate(base);
        Ok(id)
    }

    fn parse_number(&mut self) -> Result<u32, ParseError> {
        self.num_buf.clear();
        if self.peek()? == Some(b'-') {
            let b = self.bump()?;
            self.num_buf.push(b as char);
        }
        match self.peek()? {
            Some(b'0') => {
                let b = self.bump()?;
                self.num_buf.push(b as char);
            }
            Some(b'1'..=b'9') => {
                let b = self.bump()?;
                self.num_buf.push(b as char);
                while let Some(b @ b'0'..=b'9') = self.peek()? {
                    self.bump()?;
                    self.num_buf.push(b as char);
                }
            }
            _ => return Err(self.err("无效数字")),
        }
        if self.peek()? == Some(b'.') {
            let b = self.bump()?;
            self.num_buf.push(b as char);
            if !matches!(self.peek()?, Some(b'0'..=b'9')) {
                return Err(self.err("小数点后需要数字"));
            }
            while let Some(b @ b'0'..=b'9') = self.peek()? {
                self.bump()?;
                self.num_buf.push(b as char);
            }
        }
        if matches!(self.peek()?, Some(b'e' | b'E')) {
            let b = self.bump()?;
            self.num_buf.push(b as char);
            if matches!(self.peek()?, Some(b'+' | b'-')) {
                let b = self.bump()?;
                self.num_buf.push(b as char);
            }
            if !matches!(self.peek()?, Some(b'0'..=b'9')) {
                return Err(self.err("指数后需要数字"));
            }
            while let Some(b @ b'0'..=b'9') = self.peek()? {
                self.bump()?;
                self.num_buf.push(b as char);
            }
        }
        Ok(self.doc.intern_buffer(&mut self.num_buf))
    }

    fn parse_string(&mut self) -> Result<u32, ParseError> {
        self.bump()?; // "
        self.str_buf.clear();
        loop {
            let b = self.peek()?.ok_or_else(|| self.err("字符串未闭合"))?;
            match b {
                b'"' => {
                    self.bump()?;
                    break;
                }
                b'\\' => {
                    self.bump()?;
                    let ch = self.parse_escape()?;
                    self.str_buf.push(ch);
                }
                c if c < 0x20 => return Err(self.err("字符串含有未转义的控制字符")),
                c if c < 0x80 => {
                    // Fast ASCII path
                    self.source.advance(1);
                    self.col = self.col.saturating_add(1);
                    self.str_buf.push(c as char);
                }
                _ => {
                    let ch = self.bump_char()?;
                    self.str_buf.push(ch);
                }
            }
        }
        self.tick();
        Ok(self.doc.intern_buffer(&mut self.str_buf))
    }

    fn parse_escape(&mut self) -> Result<char, ParseError> {
        let b = self.bump()?;
        match b {
            b'"' => Ok('"'),
            b'\\' => Ok('\\'),
            b'/' => Ok('/'),
            b'b' => Ok('\u{0008}'),
            b'f' => Ok('\u{000c}'),
            b'n' => Ok('\n'),
            b'r' => Ok('\r'),
            b't' => Ok('\t'),
            b'u' => self.parse_unicode_escape(),
            _ => Err(self.err("无效转义")),
        }
    }

    fn parse_unicode_escape(&mut self) -> Result<char, ParseError> {
        let unit = self.parse_hex4()?;
        if (0xD800..=0xDBFF).contains(&unit) {
            let avail = self.source.ensure_avail(2).map_err(|m| self.err(m))?;
            let (buf, pos) = self.source.window();
            if avail >= 2 && buf[pos] == b'\\' && buf[pos + 1] == b'u' {
                self.bump()?;
                self.bump()?;
                match self.parse_hex4() {
                    Ok(low) if (0xDC00..=0xDFFF).contains(&low) => {
                        let cp = 0x10000 + (((unit as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                        return Ok(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                    }
                    _ => {
                        return Err(self.err("无效的 \\u 代理对转义"));
                    }
                }
            }
            self.doc.lone_surrogates += 1;
            return Ok('\u{FFFD}');
        }
        if (0xDC00..=0xDFFF).contains(&unit) {
            self.doc.lone_surrogates += 1;
            return Ok('\u{FFFD}');
        }
        Ok(char::from_u32(unit as u32).unwrap_or('\u{FFFD}'))
    }

    fn parse_hex4(&mut self) -> Result<u16, ParseError> {
        let mut v = 0u16;
        for _ in 0..4 {
            let b = self.bump()?;
            let d = hex_val(b).ok_or_else(|| self.err("无效的 \\u 转义"))?;
            v = (v << 4) | u16::from(d);
        }
        Ok(v)
    }

    fn bump_char(&mut self) -> Result<char, ParseError> {
        let b0 = self.peek()?.ok_or_else(|| self.err("字符串未闭合"))?;
        let width = utf8_width(b0).ok_or_else(|| self.err("无效 UTF-8"))?;
        let avail = self
            .source
            .ensure_avail(width)
            .map_err(|m| self.err(m))?;
        if avail < width {
            return Err(self.err("无效 UTF-8"));
        }
        let (buf, pos) = self.source.window();
        let bytes = &buf[pos..pos + width];
        let ch = std::str::from_utf8(bytes)
            .map_err(|_| self.err("无效 UTF-8"))?
            .chars()
            .next()
            .ok_or_else(|| self.err("无效 UTF-8"))?;
        self.source.advance(width);
        self.col = self.col.saturating_add(1);
        self.tick();
        Ok(ch)
    }
}

fn is_ident_byte(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || *b == b'_'
}

fn byte_char(b: u8) -> char {
    if b.is_ascii_graphic() { b as char } else { '\u{FFFD}' }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn utf8_width(b: u8) -> Option<usize> {
    if b < 0x80 {
        Some(1)
    } else if b & 0xE0 == 0xC0 {
        Some(2)
    } else if b & 0xF0 == 0xE0 {
        Some(3)
    } else if b & 0xF8 == 0xF0 {
        Some(4)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    fn load(s: &str) -> Document {
        load_document(s.as_bytes(), None).unwrap().doc
    }

    #[test]
    fn roundtrip_samples() {
        let samples = [
            "null",
            "true",
            "false",
            "0",
            "-0",
            "1.5",
            "1e2",
            "1E+2",
            "9007199254740993",
            "\"\"",
            "\"中文\\n\\t\"",
            "\"\\u4e2d\"",
            "[]",
            "{}",
            "[1,2,3]",
            r#"{"a":1,"b":[true,null,"x"]}"#,
            r#"{"emoji":"\uD83D\uDE00"}"#,
        ];
        for sample in samples {
            let doc = load(sample);
            let out = doc.to_compact_string(doc.root);
            let a: serde_json::Value = serde_json::from_str(sample).unwrap();
            let b: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(a, b, "sample {sample} produced {out}");
            if sample == "-0" || sample == "9007199254740993" || sample == "1e2" {
                assert_eq!(out, sample);
            }
        }
    }

    #[test]
    fn collapse_and_locate() {
        let mut body = String::from("[");
        for i in 0..1_000 {
            if i > 0 {
                body.push(',');
            }
            body.push_str(&format!("{{\"i\":{i}}}"));
        }
        body.push(']');
        let mut doc = load(&body);
        assert_eq!(doc.visible_rows(), 1_002);
        let last = doc.locate(1_000).unwrap();
        assert_eq!(doc.node(last.id).unwrap().child_index, 999);
        assert!(doc.toggle_collapsed(last.id));
        let child = doc.locate(1_001).unwrap();
        assert_eq!(doc.key_str(child.id), Some("i"));
        assert_eq!(doc.row_of(child.id), Some(1_001));
        let path = doc.json_path(child.id);
        assert_eq!(path, "$[999].i");
        let found = doc.resolve_path(&path).unwrap();
        assert_eq!(found, child.id);
    }

    #[test]
    fn jsonl_fallback() {
        let doc = load("{\"a\":1}\n{\"a\":2}\n");
        assert_eq!(doc.source, SourceKind::JsonLines);
        assert_eq!(doc.node(doc.root).unwrap().kind(), Kind::Array);
        assert_eq!(doc.children(doc.root).len(), 2);
    }

    #[test]
    fn large_uniform_array_locates_without_a_row_list() {
        let mut doc = crate::model::demo_document(50_000);
        assert_eq!(doc.visible_rows(), 50_002);
        let mid = doc.locate(25_000).unwrap();
        assert_eq!(doc.node(mid.id).unwrap().child_index, 24_999);
        assert!(doc.toggle_collapsed(mid.id));
        let child = doc.locate(25_001).unwrap();
        assert_eq!(doc.key_str(child.id), Some("id"));
        assert_eq!(doc.resolve_path(&doc.json_path(child.id)).unwrap(), child.id);
        let pointer = doc.json_pointer(child.id);
        assert_eq!(doc.resolve_path(&pointer).unwrap(), child.id);
    }

    #[test]
    fn closing_rows_match_their_container_during_traversal() {
        let mut doc = load(r#"{"data":[{"values":[1]},{}],"state":1}"#);
        doc.expand_all();
        let rows: Vec<_> = (0..doc.visible_rows())
            .map(|row| doc.locate(row).unwrap())
            .collect();
        let mut open = Vec::new();
        for (index, row) in rows.iter().copied().enumerate() {
            assert_eq!(
                doc.next_row(row).map(|r| (r.id, r.closing)),
                rows.get(index + 1).map(|r| (r.id, r.closing)),
            );
            if row.closing {
                assert_eq!(open.pop(), Some((row.id, row.depth)));
            } else {
                assert_eq!(doc.row_of(row.id), Some(index as u64));
                if doc.is_expanded(row.id) {
                    open.push((row.id, row.depth));
                }
            }
        }
        assert!(open.is_empty());
        assert_eq!(rows.iter().filter(|row| row.closing).count(), 4);

        doc.expand_to_depth(2);
        assert_eq!(doc.visible_rows(), 7);
        let data = doc.resolve_path("$.data").unwrap();
        let item = doc.resolve_path("$.data[0]").unwrap();
        assert!(doc.is_expanded(data));
        assert!(!doc.is_expanded(item));
        assert!(doc.locate(4).unwrap().closing);

        doc.collapse_all();
        assert_eq!(doc.visible_rows(), 4);
        assert_eq!(
            doc.locate(1).and_then(|row| doc.key_str(row.id)),
            Some("data")
        );
        assert!(doc.locate(3).unwrap().closing);
    }

    #[test]
    fn rejects_trailing_comma() {
        let err = match load_document(b"[1,]", None) {
            Err(err) => err,
            Ok(_) => panic!("trailing comma should fail"),
        };
        assert!(err.message.contains("尾随逗号"));
    }

    #[test]
    fn edit_undo_roundtrip() {
        let mut doc = load(r#"{"name":"ada","n":1}"#);
        let root = doc.root;
        let name = doc.children(root)[0];
        let (tx, undo) = doc.rename_key(name, "user").unwrap();
        doc.apply_transaction(&tx);
        assert_eq!(doc.key_str(name), Some("user"));
        doc.apply_transaction(&undo);
        assert_eq!(doc.key_str(name), Some("name"));
        let out = doc.to_compact_string(root);
        assert_eq!(out, r#"{"name":"ada","n":1}"#);
    }

    #[test]
    fn streaming_load_file_works_across_chunk_boundary() {
        let tmp = std::env::temp_dir().join("json_arbor_stream_test.json");
        let mut s = String::from("[");
        for i in 0..10_000 {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!("{{\"k\":\"val-{i}-中文\"}}"));
        }
        let large_value = "中文".repeat(180_000);
        s.push_str(",\"");
        s.push_str(&large_value);
        s.push_str("\"]");
        std::fs::write(&tmp, s.as_bytes()).unwrap();
        let parsed = load_file(&tmp, None).unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(parsed.doc.children(parsed.doc.root).len(), 10_001);
        let first = parsed.doc.children(parsed.doc.root)[0];
        let val = parsed.doc.children(first)[0];
        assert_eq!(
            parsed.doc.str(parsed.doc.node(val).unwrap().value().unwrap()),
            "val-0-中文"
        );
        let last = parsed.doc.children(parsed.doc.root)[10_000];
        assert_eq!(
            parsed.doc.str(parsed.doc.node(last).unwrap().value().unwrap()),
            large_value
        );
    }
}
