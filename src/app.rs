use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align2, Color32, Context, CursorIcon, FontId, Id, Key, Modifiers, Pos2, Rect, Sense, Stroke,
    TextEdit, Vec2, ViewportCommand,
};

use crate::model::{
    demo_document, empty_document, fmt_bytes, fmt_u64, is_json_number, quote_json, sample_document,
    truncate_preview, Document, Kind, NodeId, SearchJob, Transaction,
};
use crate::parser::{self, ParseError};
use crate::theme::{self, Theme};
use crate::ui::{self as view, Icon};

const ROW_H: f32 = 27.0;
const GUTTER: f32 = 60.0;
const TYPE_COL: f32 = 140.0;
const SCROLLBAR: f32 = 14.0;
const INDENT: f32 = 16.0;
const UNDO_LIMIT: usize = 200;
const COPY_NODE_LIMIT: u64 = 200_000;
const COPY_BYTE_LIMIT: usize = 32 * 1024 * 1024;
const MAX_CODE_NODES: u64 = 25_000;
const MAX_CODE_BYTES: usize = 512 * 1024;
const MAX_PREVIEW_NODES: u64 = 2_000;
const MAX_PREVIEW_BYTES: usize = 32 * 1024;

pub enum Startup {
    None,
    Open(PathBuf),
    Demo(u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Tree,
    Split,
    Code,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CodeScope {
    Document,
    Selection,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InlineField {
    Key,
    Value,
}

struct InlineEdit {
    id: NodeId,
    field: InlineField,
    text: String,
    request_focus: bool,
}

enum After {
    OpenDialog,
    OpenPath(PathBuf),
    Paste,
    NewEmpty,
    LoadSample,
    Quit,
}

enum Modal {
    None,
    Discard(After),
    Delete { id: NodeId, count: u64 },
    Help,
    Replace,
    JsonString(JsonStringEditor),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsonStringMode {
    Serialize,
    EditContents,
}

struct JsonStringEditor {
    target: NodeId,
    generation: u64,
    mode: JsonStringMode,
    text: String,
    error: Option<String>,
    focus: bool,
}

enum JsonStringAction {
    Apply,
    Copy,
    Cancel,
}

struct Hist {
    undo: Transaction,
    redo: Transaction,
}

struct InspectorSnap {
    id: NodeId,
    kind: Kind,
    child_count: usize,
    bool_value: bool,
    path: String,
    pointer: String,
    value_len: usize,
    depth: u32,
    parent_object: bool,
    counts: crate::model::Counts,
    preview: Option<String>,
}

struct LoadJob {
    label: String,
    path: Option<PathBuf>,
    scratch: bool,
    rx: Receiver<Result<Loaded, String>>,
    progress: Arc<AtomicU64>,
    total: u64,
    started: Instant,
}

struct Loaded {
    doc: Document,
    elapsed: Duration,
    bytes: u64,
}

struct SbDrag {
    grab: f32,
}

pub struct ArborApp {
    startup: Option<Startup>,
    doc: Option<Document>,
    path: Option<PathBuf>,
    scratch: bool,
    dirty: bool,
    allow_close: bool,
    pending_close: bool,
    load: Option<LoadJob>,
    error: Option<ParseError>,
    theme: Theme,
    cjk_loaded: bool,
    cjk_missing: bool,
    view_mode: ViewMode,
    selected: Option<NodeId>,
    scroll_row: u64,
    scroll_fraction: f32,
    scroll_to: Option<u64>,
    rows_fit: u64,
    hover_row: Option<u64>,
    sb_drag: Option<SbDrag>,
    search: String,
    search_case: bool,
    search_keys: bool,
    search_values: bool,
    search_at: Option<Instant>,
    search_job: Option<SearchJob>,
    hit_cursor: Option<usize>,
    goto: String,
    undo: Vec<Hist>,
    redo: Vec<Hist>,
    inspector_for: Option<NodeId>,
    inspector_key: String,
    inspector_value: String,
    large_value: bool,
    add_key: String,
    add_kind: Kind,
    add_value: String,
    inline_edit: Option<InlineEdit>,
    code_scope: CodeScope,
    code_text: String,
    code_dirty: bool,
    code_error: Option<String>,
    code_too_large: bool,
    code_synced_gen: u64,
    code_synced_node: Option<NodeId>,
    code_synced_scope: CodeScope,
    expand_depth: u32,
    pretty_save: bool,
    text_focused: bool,
    focus_search: bool,
    focus_key: bool,
    modal: Modal,
    replace_text: String,
    replace_error: Option<String>,
    menu: Option<(NodeId, Pos2)>,
    flash: String,
    flash_until: Option<Instant>,
    parse_elapsed: Option<Duration>,
    file_bytes: u64,
    last_title: String,
    drop_hover: bool,
}

impl ArborApp {
    pub fn set_font_state(&mut self, cjk_ok: bool) {
        self.cjk_loaded = cjk_ok;
        self.cjk_missing = !cjk_ok;
    }

    pub fn new(startup: Startup) -> Self {
        Self {
            startup: Some(startup),
            doc: None,
            path: None,
            scratch: false,
            dirty: false,
            allow_close: false,
            pending_close: false,
            load: None,
            error: None,
            theme: Theme::dark(),
            cjk_loaded: false,
            cjk_missing: false,
            view_mode: ViewMode::Split,
            selected: None,
            scroll_row: 0,
            scroll_fraction: 0.0,
            scroll_to: None,
            rows_fit: 20,
            hover_row: None,
            sb_drag: None,
            search: String::new(),
            search_case: false,
            search_keys: true,
            search_values: true,
            search_at: None,
            search_job: None,
            hit_cursor: None,
            goto: String::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            inspector_for: None,
            inspector_key: String::new(),
            inspector_value: String::new(),
            large_value: false,
            add_key: String::new(),
            add_kind: Kind::String,
            add_value: String::new(),
            inline_edit: None,
            code_scope: CodeScope::Document,
            code_text: String::new(),
            code_dirty: false,
            code_error: None,
            code_too_large: false,
            code_synced_gen: u64::MAX,
            code_synced_node: None,
            code_synced_scope: CodeScope::Document,
            expand_depth: 2,
            pretty_save: true,
            text_focused: false,
            focus_search: false,
            focus_key: false,
            modal: Modal::None,
            replace_text: String::new(),
            replace_error: None,
            menu: None,
            flash: String::new(),
            flash_until: None,
            parse_elapsed: None,
            file_bytes: 0,
            last_title: String::new(),
            drop_hover: false,
        }
    }

    fn flash(&mut self, msg: impl Into<String>) {
        self.flash = msg.into();
        self.flash_until = Some(Instant::now() + Duration::from_secs(4));
    }

    fn request_open_path(&mut self, path: PathBuf) {
        if self.dirty {
            self.modal = Modal::Discard(After::OpenPath(path));
        } else {
            self.start_load(path);
        }
    }

    fn request_open_dialog(&mut self) {
        if self.dirty {
            self.modal = Modal::Discard(After::OpenDialog);
        } else {
            self.open_dialog();
        }
    }

    fn request_new_empty(&mut self) {
        if self.dirty {
            self.modal = Modal::Discard(After::NewEmpty);
        } else {
            self.load_new_empty();
        }
    }

    fn request_sample(&mut self) {
        if self.dirty {
            self.modal = Modal::Discard(After::LoadSample);
        } else {
            self.load_sample();
        }
    }

    fn load_new_empty(&mut self) {
        let doc = empty_document();
        self.install_in_memory_doc(doc, false, "已创建空白 JSON 文档", ViewMode::Code);
    }

    fn load_sample(&mut self) {
        let doc = sample_document();
        self.install_in_memory_doc(doc, false, "已载入示例 JSON，可直接查看和编辑", ViewMode::Split);
    }

    fn install_in_memory_doc(
        &mut self,
        doc: Document,
        dirty: bool,
        msg: &str,
        preferred_mode: ViewMode,
    ) {
        self.path = None;
        self.scratch = true;
        self.file_bytes = 0;
        self.parse_elapsed = None;
        self.selected = Some(doc.root);
        self.doc = Some(doc);
        self.dirty = dirty;
        self.scroll_row = 0;
        self.scroll_fraction = 0.0;
        self.undo = Vec::new();
        self.redo = Vec::new();
        self.code_text = String::new();
        self.replace_text = String::new();
        self.inspector_for = None;
        self.inline_edit = None;
        self.invalidate_code_sync();
        self.view_mode = preferred_mode;
        self.restart_search();
        self.error = None;
        self.flash(msg);
    }

    fn open_dialog(&mut self) {
        let file = rfd::FileDialog::new()
            .add_filter("JSON", &["json", "jsonl", "txt"])
            .set_title("打开 JSON")
            .pick_file();
        if let Some(path) = file {
            self.start_load(path);
        }
    }

    fn start_load(&mut self, path: PathBuf) {
        let total = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let progress = Arc::new(AtomicU64::new(0));
        let progress_worker = progress.clone();
        let path_worker = path.clone();
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("json-parse".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let result = (|| -> Result<Loaded, String> {
                    let started = Instant::now();
                    let len = std::fs::metadata(&path_worker).map(|m| m.len()).unwrap_or(0);
                    progress_worker.store(0, Ordering::Relaxed);
                    let parsed = parser::load_file(&path_worker, Some(&progress_worker))
                        .map_err(|e| e.display())?;
                    let elapsed = started.elapsed();
                    Ok(Loaded {
                        doc: parsed.doc,
                        elapsed,
                        bytes: len,
                    })
                })();
                let _ = tx.send(result);
            });
        if let Err(err) = spawned {
            self.flash(format!("无法启动解析线程：{err}"));
            return;
        }
        self.error = None;
        self.load = Some(LoadJob {
            label: path.display().to_string(),
            path: Some(path),
            scratch: false,
            rx,
            progress,
            total,
            started: Instant::now(),
        });
    }

    fn request_paste(&mut self) {
        if self.dirty {
            self.modal = Modal::Discard(After::Paste);
        } else {
            self.paste_from_clipboard();
        }
    }

    fn paste_from_clipboard(&mut self) {
        let text = match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
            Ok(text) => normalize_paste(text),
            Err(err) => {
                self.flash(format!("无法读取剪贴板：{err}"));
                return;
            }
        };
        if text.is_empty() {
            self.flash("剪贴板是空的");
            return;
        }
        if text.len() > 512 * 1024 * 1024 {
            self.flash("剪贴板超过 512 MB，请先存成文件再打开");
            return;
        }
        let bytes = text.into_bytes();
        let total = bytes.len() as u64;
        let progress = Arc::new(AtomicU64::new(0));
        let progress_worker = progress.clone();
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("json-paste".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let result = (|| -> Result<Loaded, String> {
                    let started = Instant::now();
                    progress_worker.store(0, Ordering::Relaxed);
                    let parsed = parser::load_document(&bytes, Some(&progress_worker))
                        .map_err(|e| e.display())?;
                    let elapsed = started.elapsed();
                    let len = bytes.len() as u64;
                    Ok(Loaded {
                        doc: parsed.doc,
                        elapsed,
                        bytes: len,
                    })
                })();
                let _ = tx.send(result);
            });
        if let Err(err) = spawned {
            self.flash(format!("无法解析剪贴板：{err}"));
            return;
        }
        self.load = Some(LoadJob {
            label: "剪贴板".into(),
            path: None,
            scratch: true,
            rx,
            progress,
            total,
            started: Instant::now(),
        });
    }

    fn poll_load(&mut self, ctx: &Context) {
        let Some(job) = &self.load else {
            return;
        };
        match job.rx.try_recv() {
            Ok(Ok(loaded)) => {
                let scratch = job.scratch;
                let path = job.path.clone();
                let has_cjk = loaded.doc.has_non_ascii;
                let small_enough_for_split = loaded.bytes <= MAX_CODE_BYTES as u64
                    && loaded.doc.live_nodes <= MAX_CODE_NODES;
                self.path = path;
                self.scratch = scratch;
                self.file_bytes = loaded.bytes;
                self.parse_elapsed = Some(loaded.elapsed);
                self.doc = Some(loaded.doc);
                self.dirty = false;
                self.selected = self.doc.as_ref().map(|d| d.root);
                self.scroll_row = 0;
                self.scroll_fraction = 0.0;
                self.undo = Vec::new();
                self.redo = Vec::new();
                self.code_text = String::new();
                self.replace_text = String::new();
                self.inspector_for = None;
                self.inline_edit = None;
                self.invalidate_code_sync();
                self.view_mode = if small_enough_for_split {
                    ViewMode::Split
                } else {
                    ViewMode::Tree
                };
                self.restart_search();
                self.error = None;
                self.load = None;
                if has_cjk && !theme::ensure_cjk(ctx, &mut self.cjk_loaded) {
                    self.cjk_missing = true;
                }
                let nodes = self.doc.as_ref().map(|d| d.live_nodes).unwrap_or(0);
                if scratch {
                    self.flash(format!("已从剪贴板打开临时视图，{} 个节点", fmt_u64(nodes)));
                } else {
                    self.flash(format!("已打开，{} 个节点", fmt_u64(nodes)));
                }
            }
            Ok(Err(err)) => {
                self.load = None;
                if self.doc.is_none() {
                    self.error = Some(ParseError {
                        message: err,
                        line: 1,
                        column: 1,
                        snippet: String::new(),
                        kind: parser::ErrorKind::Syntax,
                    });
                } else {
                    self.flash(err);
                }
            }
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(40));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.load = None;
                self.flash("解析线程意外退出");
            }
        }
    }

    fn poll_search(&mut self, ctx: &Context) {
        if let Some(at) = self.search_at {
            if at.elapsed() >= Duration::from_millis(120) {
                self.search_at = None;
                self.restart_search();
            } else {
                ctx.request_repaint_after(Duration::from_millis(40));
            }
        }
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let Some(job) = self.search_job.as_mut() else {
            return;
        };
        if job.done {
            return;
        }
        doc.search_step(job, 40_000);
        if !job.done {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    fn restart_search(&mut self) {
        self.hit_cursor = None;
        let Some(doc) = self.doc.as_ref() else {
            self.search_job = None;
            return;
        };
        let query = self.search.trim();
        if query.is_empty() {
            self.search_job = None;
            return;
        }
        let keys = self.search_keys || !self.search_values;
        let values = self.search_values || !self.search_keys;
        self.search_job = Some(SearchJob::new(
            query,
            self.search_case,
            keys,
            values,
            doc.generation,
        ));
    }

    fn invalidate_code_sync(&mut self) {
        self.code_dirty = false;
        self.code_error = None;
        self.code_synced_gen = u64::MAX;
        self.code_synced_node = None;
    }

    fn commit(&mut self, tx: Transaction, undo: Transaction) {
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        doc.apply_transaction(&tx);
        self.undo.push(Hist { undo, redo: tx });
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
        self.inspector_for = None;
        self.code_dirty = false;
        self.code_synced_gen = u64::MAX;
    }

    fn undo(&mut self) {
        let Some(hist) = self.undo.pop() else {
            self.flash("没有可撤销的操作");
            return;
        };
        if let Some(doc) = self.doc.as_mut() {
            doc.apply_transaction(&hist.undo);
        }
        self.redo.push(hist);
        self.dirty = true;
        self.inspector_for = None;
        self.inline_edit = None;
        self.code_dirty = false;
        self.code_synced_gen = u64::MAX;
    }

    fn redo(&mut self) {
        let Some(hist) = self.redo.pop() else {
            self.flash("没有可重做的操作");
            return;
        };
        if let Some(doc) = self.doc.as_mut() {
            doc.apply_transaction(&hist.redo);
        }
        self.undo.push(hist);
        self.dirty = true;
        self.inspector_for = None;
        self.inline_edit = None;
        self.code_dirty = false;
        self.code_synced_gen = u64::MAX;
    }

    fn save(&mut self) {
        if self.doc.is_none() {
            return;
        }
        if let Some(path) = self.path.clone() {
            self.save_to(path, false);
        } else {
            self.save_as();
        }
    }

    fn save_as(&mut self) {
        if self.doc.is_none() {
            return;
        }
        let dialog = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .set_title("保存 JSON")
            .set_file_name("document.json");
        if let Some(path) = dialog.save_file() {
            self.save_to(path, true);
        }
    }

    fn save_to(&mut self, path: PathBuf, force_serialize: bool) {
        let result = if !self.dirty && !self.pretty_save && !force_serialize {
            match self.path.as_ref() {
                Some(src) if src == &path => Ok(()),
                Some(src) => std::fs::copy(src, &path)
                    .map(|_| ())
                    .map_err(|e| format!("复制失败：{e}")),
                None => self.write_doc(&path),
            }
        } else {
            self.write_doc(&path)
        };
        match result {
            Ok(()) => {
                self.path = Some(path);
                self.scratch = false;
                self.dirty = false;
                self.flash("已保存");
            }
            Err(err) => self.flash(err),
        }
    }

    fn write_doc(&self, path: &Path) -> Result<(), String> {
        let doc = self.doc.as_ref().ok_or("没有打开的文档")?;
        let pretty = self.pretty_save;
        atomic_write(path, |w| {
            let mut buf = BufWriter::with_capacity(1 << 20, w);
            doc.write_json(&mut buf, pretty)
                .map_err(|e| e.to_string())?;
            buf.flush().map_err(|e| e.to_string())
        })
    }

    fn export_selection(&mut self) {
        let Some(id) = self.selected else {
            self.flash("先选择一个节点");
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .set_file_name("subtree.json")
            .save_file()
        else {
            return;
        };
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let pretty = self.pretty_save;
        let result = atomic_write(&path, |w| {
            let mut buf = BufWriter::with_capacity(1 << 20, w);
            doc.write_node(&mut buf, id, pretty, 0)
                .map_err(|e| e.to_string())?;
            buf.flush().map_err(|e| e.to_string())
        });
        match result {
            Ok(()) => self.flash(format!("已导出到 {}", path.display())),
            Err(err) => self.flash(err),
        }
    }

    fn copy_text(&mut self, text: String) {
        if text.len() > 32 * 1024 * 1024 {
            self.flash("内容超过 32 MB，请改用导出");
            return;
        }
        match arboard::Clipboard::new().and_then(|mut c| c.set_text(text)) {
            Ok(()) => self.flash("已复制到剪贴板"),
            Err(err) => self.flash(format!("复制失败：{err}")),
        }
    }

    fn copy_view(&mut self) {
        let Some(doc) = self.doc.as_ref() else {
            self.flash("没有可复制的内容");
            return;
        };
        let id = self.selected.unwrap_or(doc.root);
        if doc.subtree_at_least(id, COPY_NODE_LIMIT) >= COPY_NODE_LIMIT {
            self.flash("内容过大，请导出而不是复制");
            return;
        }
        let Some(text) = doc.to_bounded_json(id, self.pretty_save, COPY_BYTE_LIMIT) else {
            self.flash("内容超过 32 MiB，请使用导出子树");
            return;
        };
        self.copy_text(text);
    }

    fn copy_selection_json(&mut self, pretty: bool) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let Some(id) = self.selected else {
            return;
        };
        if doc.subtree_at_least(id, COPY_NODE_LIMIT) >= COPY_NODE_LIMIT {
            self.flash("子树过大，请导出而不是复制");
            return;
        }
        let Some(text) = doc.to_bounded_json(id, pretty, COPY_BYTE_LIMIT) else {
            self.flash("子树超过 32 MiB，请使用导出子树");
            return;
        };
        self.copy_text(text);
    }

    fn copy_path(&mut self, pointer: bool) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let Some(id) = self.selected.or(Some(doc.root)) else {
            return;
        };
        let text = if pointer {
            let p = doc.json_pointer(id);
            if p.is_empty() {
                "/".into()
            } else {
                p
            }
        } else {
            doc.json_path(id)
        };
        self.copy_text(text);
    }

    fn jump_hit(&mut self, delta: isize) {
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        let Some(job) = self.search_job.as_ref() else {
            self.flash("没有搜索结果");
            return;
        };
        if job.hits.is_empty() {
            self.flash(if job.done {
                "没有匹配"
            } else {
                "仍在搜索"
            });
            return;
        }
        let len = job.hits.len() as isize;
        let cursor = self
            .hit_cursor
            .map(|index| (index as isize + delta).rem_euclid(len))
            .unwrap_or(if delta < 0 { len - 1 } else { 0 }) as usize;
        self.hit_cursor = Some(cursor);
        let id = job.hits[cursor];
        if let Some(row) = doc.reveal(id) {
            self.selected = Some(id);
            self.scroll_to = Some(row);
            self.inspector_for = None;
            self.inline_edit = None;
        }
    }

    fn goto_path(&mut self) {
        let text = self.goto.trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        match doc.resolve_path(&text) {
            Ok(id) => {
                if let Some(row) = doc.reveal(id) {
                    self.selected = Some(id);
                    self.scroll_to = Some(row);
                    self.inspector_for = None;
                    self.inline_edit = None;
                    self.flash("已跳转");
                } else {
                    self.flash("节点当前不可见");
                }
            }
            Err(err) => self.flash(err),
        }
    }

    fn delete_selected(&mut self) {
        let Some(id) = self.selected else {
            return;
        };
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        if doc.parent_of(id).is_none() {
            self.flash("不能删除根节点");
            return;
        }
        let count = doc.subtree_at_least(id, 1001);
        if count > 1000 {
            self.modal = Modal::Delete { id, count };
            return;
        }
        self.delete_id(id);
    }

    fn delete_id(&mut self, id: NodeId) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let parent = doc.parent_of(id);
        match doc.delete_node(id) {
            Ok((tx, undo)) => {
                self.commit(tx, undo);
                self.selected = parent.or(self.doc.as_ref().map(|d| d.root));
                self.inline_edit = None;
                self.flash("已删除，可撤销");
            }
            Err(err) => self.flash(err),
        }
    }

    fn apply_inspector_key(&mut self) {
        let Some(id) = self.selected else {
            return;
        };
        let key = self.inspector_key.clone();
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        match doc.rename_key(id, &key) {
            Ok((tx, undo)) => {
                self.commit(tx, undo);
                self.flash("已重命名键");
            }
            Err(err) => self.flash(err),
        }
    }

    fn apply_inspector_value(&mut self) {
        let Some(id) = self.selected else {
            return;
        };
        let value = self.inspector_value.clone();
        let kind = self.doc.as_ref().and_then(|d| d.node(id)).map(|n| n.kind());
        let Some(kind) = kind else {
            return;
        };
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        let result = match kind {
            Kind::String => doc.set_string(id, &value),
            Kind::Number => doc.set_number(id, value.trim()),
            Kind::Bool => {
                let v = matches!(value.trim(), "true" | "True" | "1");
                doc.set_bool(id, v)
            }
            Kind::Null => doc.set_null(id),
            Kind::Array | Kind::Object => Err("容器没有字面值，请添加子节点或替换 JSON".into()),
        };
        match result {
            Ok((tx, undo)) => {
                self.commit(tx, undo);
                self.flash("已应用值修改");
            }
            Err(err) => self.flash(err),
        }
    }

    fn change_selected_kind(&mut self, kind: Kind) {
        let Some(id) = self.selected else {
            return;
        };
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        match doc.change_kind_mut(id, kind) {
            Ok((tx, undo)) => {
                self.commit(tx, undo);
                self.flash("已更改类型，可撤销");
            }
            Err(err) => self.flash(err),
        }
    }

    fn add_child(&mut self) {
        let Some(parent) = self.selected else {
            return;
        };
        let key = self.add_key.clone();
        let kind = self.add_kind;
        let raw_val = self.add_value.trim().to_string();
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        let key_ref = if doc.node(parent).map(|n| n.kind()) == Some(Kind::Object) {
            Some(key.as_str())
        } else {
            None
        };
        let inserted = if !raw_val.is_empty() {
            match parser::parse_value_into(doc, raw_val.as_bytes()) {
                Ok(child) => doc.insert_child_with_value(parent, None, key_ref, child),
                Err(err) => {
                    self.flash(format!("初始值 JSON 无效：{}", err.message));
                    return;
                }
            }
        } else {
            doc.insert_child(parent, None, key_ref, kind)
        };

        match inserted {
            Ok((child, tx, undo)) => {
                self.commit(tx, undo);
                if let Some(doc) = self.doc.as_mut() {
                    if doc.node(parent).is_some_and(|n| n.is_collapsed()) {
                        let _ = doc.toggle_collapsed(parent);
                    }
                    if let Some(row) = doc.reveal(child) {
                        self.selected = Some(child);
                        self.scroll_to = Some(row);
                    }
                }
                self.add_key.clear();
                self.add_value.clear();
                self.flash("已添加子节点");
            }
            Err(err) => self.flash(err),
        }
    }

    fn duplicate_selected(&mut self) {
        let Some(id) = self.selected else {
            return;
        };
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        match doc.duplicate(id) {
            Ok((child, tx, undo)) => {
                self.commit(tx, undo);
                if let Some(doc) = self.doc.as_mut() {
                    if let Some(row) = doc.reveal(child) {
                        self.selected = Some(child);
                        self.scroll_to = Some(row);
                    }
                }
                self.flash("已复制节点");
            }
            Err(err) => self.flash(err),
        }
    }

    fn start_inline_edit(&mut self, id: NodeId, field: InlineField) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let Some(node) = doc.node(id) else {
            return;
        };
        match field {
            InlineField::Key => {
                let is_obj_child = doc
                    .parent_of(id)
                    .and_then(|p| doc.node(p))
                    .is_some_and(|p| p.kind() == Kind::Object);
                if !is_obj_child {
                    self.flash("只有对象字段可以重命名");
                    return;
                }
                let text = doc.key_str(id).unwrap_or("").to_string();
                self.inline_edit = Some(InlineEdit {
                    id,
                    field: InlineField::Key,
                    text,
                    request_focus: true,
                });
            }
            InlineField::Value => match node.kind() {
                Kind::Bool => {
                    let next = !node.bool_value();
                    if let Ok((tx, undo)) = doc.set_bool(id, next) {
                        self.commit(tx, undo);
                        self.flash(if next { "已切换为 true" } else { "已切换为 false" });
                    }
                }
                Kind::String | Kind::Number => {
                    let s = node.value().map(|v| doc.str(v)).unwrap_or("");
                    if s.len() > 10_000 {
                        self.flash("文本较长，请在检查器或源码视图中编辑");
                        return;
                    }
                    self.inline_edit = Some(InlineEdit {
                        id,
                        field: InlineField::Value,
                        text: s.to_string(),
                        request_focus: true,
                    });
                }
                Kind::Null => {
                    self.flash("null 值可在检查器或源码视图中修改类型");
                }
                Kind::Array | Kind::Object => {}
            },
        }
    }

    fn commit_inline_edit(&mut self) {
        let Some(edit) = self.inline_edit.take() else {
            return;
        };
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        let result = match edit.field {
            InlineField::Key => doc.rename_key(edit.id, &edit.text),
            InlineField::Value => match doc.node(edit.id).map(|n| n.kind()) {
                Some(Kind::String) => doc.set_string(edit.id, &edit.text),
                Some(Kind::Number) => doc.set_number(edit.id, edit.text.trim()),
                _ => return,
            },
        };
        match result {
            Ok((tx, undo)) => {
                self.commit(tx, undo);
                self.flash("已更新");
            }
            Err(err) => {
                self.flash(err);
                self.inline_edit = Some(InlineEdit {
                    request_focus: true,
                    ..edit
                });
            }
        }
    }

    fn open_replace(&mut self, id: NodeId) {
        let text = self
            .doc
            .as_ref()
            .filter(|doc| doc.subtree_at_least(id, MAX_CODE_NODES) < MAX_CODE_NODES)
            .and_then(|doc| doc.to_bounded_json(id, true, 200_000));
        if let Some(text) = text {
            self.replace_text = text;
            self.replace_error = None;
        } else {
            self.replace_text.clear();
            self.replace_error = Some("子树过大，不能装入替换框。请导出后编辑。".into());
        }
        self.modal = Modal::Replace;
    }

    fn replace_selected(&mut self) {
        let text = self.replace_text.clone();
        let Some(id) = self.selected.or(self.doc.as_ref().map(|d| d.root)) else {
            return;
        };
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        let new_id = match parser::parse_value_into(doc, text.as_bytes()) {
            Ok(id) => id,
            Err(err) => {
                self.replace_error = Some(err.display());
                return;
            }
        };
        let is_root = doc.root == id;
        let prepared = if is_root {
            Ok(doc.adopt_root(new_id))
        } else {
            doc.replace_child(id, new_id)
        };
        match prepared {
            Ok((tx, undo)) => {
                self.commit(tx, undo);
                self.selected = Some(new_id);
                self.modal = Modal::None;
                self.replace_error = None;
                self.flash("已替换节点");
            }
            Err(err) => self.replace_error = Some(err),
        }
    }

    fn open_json_string_editor(&mut self, target: NodeId, mode: JsonStringMode) {
        if self.code_dirty {
            self.flash("请先应用或还原源码修改");
            return;
        }
        if self.load.is_some() {
            return;
        }
        let Some(doc) = &self.doc else { return };
        let Some(node) = doc.node(target) else {
            return;
        };
        let (text, error) = match mode {
            JsonStringMode::Serialize => {
                let Some(text) = editable_json(doc, target, true)
                    .or_else(|| editable_json(doc, target, false))
                else {
                    self.flash("节点超过 JSON 字符串编辑器的大小限制");
                    return;
                };
                (text, None)
            }
            JsonStringMode::EditContents => {
                if node.kind() != Kind::String {
                    return;
                }
                let value = node.value().map_or("", |value| doc.str(value));
                if value.len() > MAX_CODE_BYTES {
                    self.flash("字符串超过 JSON 字符串编辑器的大小限制");
                    return;
                }
                match format_json_string_contents(value, true) {
                    Ok(text) => (text, None),
                    Err(error) => (value.to_owned(), Some(error)),
                }
            }
        };
        self.modal = Modal::JsonString(JsonStringEditor {
            target,
            generation: doc.generation,
            mode,
            text,
            error,
            focus: true,
        });
    }

    fn finish_json_string_editor(&mut self, action: JsonStringAction) {
        let Modal::JsonString(editor) = &mut self.modal else {
            return;
        };
        if matches!(action, JsonStringAction::Cancel) {
            self.modal = Modal::None;
            return;
        }
        let text = match format_json_string_contents(&editor.text, false) {
            Ok(text) => text,
            Err(error) => {
                editor.error = Some(error);
                return;
            }
        };
        editor.error = None;
        if matches!(action, JsonStringAction::Copy) {
            self.copy_text(quote_json(&text));
            return;
        }

        let target = editor.target;
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        if doc.generation != editor.generation || doc.node(target).is_none() {
            editor.error = Some("目标节点已变化，请重新打开编辑器".into());
            return;
        }
        let unchanged = editor.mode == JsonStringMode::EditContents
            && doc
                .node(target)
                .and_then(|node| node.value())
                .is_some_and(|id| doc.str(id) == text);
        if !unchanged {
            match doc.set_string(target, &text) {
                Ok((tx, undo)) => self.commit(tx, undo),
                Err(error) => {
                    editor.error = Some(error);
                    return;
                }
            }
        }
        self.modal = Modal::None;
        self.flash(if unchanged {
            "字符串内容未变化"
        } else {
            "已写回 JSON 字符串"
        });
    }

    fn sync_code_editor(&mut self) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        if self.code_dirty {
            return;
        }
        let target = match self.code_scope {
            CodeScope::Document => doc.root,
            CodeScope::Selection => self.selected.unwrap_or(doc.root),
        };
        let needs_sync = self.code_synced_gen != doc.generation
            || self.code_synced_scope != self.code_scope
            || (self.code_scope == CodeScope::Selection && self.code_synced_node != Some(target));
        if !needs_sync {
            return;
        }
        self.code_synced_gen = doc.generation;
        self.code_synced_scope = self.code_scope;
        self.code_synced_node = Some(target);
        self.code_error = None;
        let text = editable_json(doc, target, true);
        self.code_too_large = text.is_none();
        self.code_text = text.unwrap_or_default();
    }

    fn validate_code_text(&mut self) {
        let text = self.code_text.trim();
        if text.is_empty() {
            self.code_error = Some("内容为空，请输入有效 JSON".into());
            return;
        }
        match parser::parse_one(self.code_text.as_bytes(), None) {
            Ok(_) => self.code_error = None,
            Err(err) => self.code_error = Some(format!("第 {} 行第 {} 列：{}", err.line, err.column, err.message)),
        }
    }

    fn format_code_text(&mut self, pretty: bool) {
        match parser::parse_one(self.code_text.as_bytes(), None) {
            Ok(parsed) => {
                self.code_text = if pretty {
                    parsed.doc.to_pretty_string(parsed.doc.root)
                } else {
                    parsed.doc.to_compact_string(parsed.doc.root)
                };
                self.code_dirty = true;
                self.code_error = None;
                self.flash(if pretty { "已格式化" } else { "已压缩" });
            }
            Err(err) => {
                self.code_error = Some(format!(
                    "第 {} 行第 {} 列：{}",
                    err.line, err.column, err.message
                ));
                self.flash("JSON 语法有误，无法格式化");
            }
        }
    }

    fn apply_code_editor(&mut self) {
        let text = self.code_text.clone();
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        let target = match self.code_scope {
            CodeScope::Document => doc.root,
            CodeScope::Selection => self.selected.unwrap_or(doc.root),
        };
        let new_id = match parser::parse_value_into(doc, text.as_bytes()) {
            Ok(id) => id,
            Err(err) => {
                self.code_error = Some(format!(
                    "第 {} 行第 {} 列：{}",
                    err.line, err.column, err.message
                ));
                self.flash("JSON 解析失败，请检查语法");
                return;
            }
        };
        let is_root = doc.root == target;
        let prepared = if is_root {
            Ok(doc.adopt_root(new_id))
        } else {
            doc.replace_child(target, new_id)
        };
        match prepared {
            Ok((tx, undo)) => {
                self.commit(tx, undo);
                if let Some(doc) = self.doc.as_mut() {
                    if let Some(row) = doc.reveal(new_id) {
                        self.selected = Some(new_id);
                        self.scroll_to = Some(row);
                    }
                    // Keep root expanded when replacing root
                    if is_root && doc.node(new_id).is_some_and(|n| n.kind().is_container() && n.is_collapsed()) {
                        let _ = doc.toggle_collapsed(new_id);
                    }
                }
                self.code_dirty = false;
                self.code_error = None;
                self.code_synced_gen = u64::MAX;
                self.flash("已应用源码修改到树");
            }
            Err(err) => self.flash(err),
        }
    }

    fn revert_code_editor(&mut self) {
        self.code_dirty = false;
        self.code_error = None;
        self.code_synced_gen = u64::MAX;
        self.sync_code_editor();
        self.flash("已还原未应用的修改");
    }

    fn move_selection(&mut self, delta: i64) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let total = doc.visible_rows();
        if total == 0 {
            return;
        }
        let current = self.selected.and_then(|id| doc.row_of(id)).unwrap_or(0);
        let next = (current as i64 + delta).clamp(0, total as i64 - 1) as u64;
        self.select_row(next, delta > 0);
    }

    fn select_row(&mut self, row: u64, forward: bool) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let total = doc.visible_rows();
        if total == 0 {
            return;
        }
        let mut row = row.min(total - 1);
        let Some(mut loc) = doc.locate(row) else {
            return;
        };
        if forward {
            while loc.closing {
                let Some(next) = doc.next_row(loc) else {
                    break;
                };
                row += 1;
                loc = next;
            }
        }
        // A closing bracket is a display row. For Up/End, or when Down
        // reaches the end, select the last node inside that container.
        let mut id = loc.id;
        if loc.closing {
            while doc.is_expanded(id) {
                id = *doc.children(id).last().unwrap();
            }
            row = doc.row_of(id).unwrap_or(row);
        }
        self.selected = Some(id);
        self.scroll_to = Some(row);
        self.inspector_for = None;
        self.inline_edit = None;
    }

    fn nudge_horizontal(&mut self, right: bool) {
        let Some(id) = self.selected else {
            return;
        };
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        let Some(node) = doc.node(id) else {
            return;
        };
        if right {
            if node.kind().is_container() && node.is_collapsed() && !doc.children(id).is_empty() {
                doc.toggle_collapsed(id);
                return;
            }
            if doc.is_expanded(id) {
                if let Some(&child) = doc.children(id).first() {
                    if let Some(row) = doc.row_of(child) {
                        self.selected = Some(child);
                        self.scroll_to = Some(row);
                        self.inspector_for = None;
                    }
                }
            }
        } else if node.kind().is_container() && !node.is_collapsed() && !doc.children(id).is_empty() {
            doc.toggle_collapsed(id);
            if self
                .selected
                .and_then(|sel| self.doc.as_ref().unwrap().row_of(sel))
                .is_none()
            {
                self.selected = Some(id);
            }
        } else if let Some(parent) = doc.parent_of(id) {
            if let Some(row) = doc.row_of(parent) {
                self.selected = Some(parent);
                self.scroll_to = Some(row);
                self.inspector_for = None;
            }
        }
    }

    fn ensure_visible(&mut self, row: u64) {
        let fit = self.rows_fit.max(1);
        if row < self.scroll_row {
            self.scroll_row = row;
        } else if row >= self.scroll_row + fit {
            self.scroll_row = row + 1 - fit;
        }
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        if !matches!(self.modal, Modal::None) {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.modal = Modal::None;
                self.menu = None;
            }
            return;
        }
        if self.inline_edit.is_some() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.inline_edit = None;
            return;
        }
        let text = self.text_focused;
        let cmd = Modifiers::COMMAND;
        if ctx.input_mut(|i| i.consume_key(cmd, Key::O)) {
            self.request_open_dialog();
        }
        if ctx.input_mut(|i| i.consume_key(cmd, Key::N)) {
            self.request_new_empty();
        }
        if ctx.input_mut(|i| i.consume_key(cmd | Modifiers::SHIFT, Key::S)) {
            self.save_as();
        } else if ctx.input_mut(|i| i.consume_key(cmd, Key::S)) {
            self.save();
        }
        if ctx.input_mut(|i| i.consume_key(cmd, Key::F)) {
            self.focus_search = true;
        }
        if !text && ctx.input_mut(|i| i.consume_key(cmd, Key::V)) {
            self.request_paste();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1)) {
            self.modal = Modal::Help;
        }
        if !text && ctx.input_mut(|i| i.consume_key(cmd | Modifiers::SHIFT, Key::Z)) {
            self.redo();
        } else if !text && ctx.input_mut(|i| i.consume_key(cmd, Key::Z)) {
            self.undo();
        }
        if !text && ctx.input_mut(|i| i.consume_key(cmd, Key::Y)) {
            self.redo();
        }
        if !text && ctx.input_mut(|i| i.consume_key(cmd | Modifiers::SHIFT, Key::C)) {
            self.copy_path(false);
        } else if !text && ctx.input_mut(|i| i.consume_key(cmd, Key::C)) {
            self.copy_selection_json(false);
        }
        if !text && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F2)) {
            if let Some(id) = self.selected {
                if self.view_mode != ViewMode::Code {
                    self.start_inline_edit(id, InlineField::Key);
                } else {
                    self.focus_key = true;
                }
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F3))
            || ctx.input_mut(|i| i.consume_key(cmd, Key::G))
        {
            self.jump_hit(1);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F3)) {
            self.jump_hit(-1);
        }
        if text {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
            self.move_selection(1);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
            self.move_selection(-1);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowRight)) {
            self.nudge_horizontal(true);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowLeft)) {
            self.nudge_horizontal(false);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            if let Some(id) = self.selected {
                let is_container = self
                    .doc
                    .as_ref()
                    .and_then(|d| d.node(id))
                    .is_some_and(|n| n.kind().is_container());
                if is_container {
                    if let Some(doc) = self.doc.as_mut() {
                        let _ = doc.toggle_collapsed(id);
                    }
                } else {
                    self.start_inline_edit(id, InlineField::Value);
                }
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete))
            || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Backspace))
        {
            self.delete_selected();
        }
        let page = self.rows_fit.max(1) as i64;
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::PageDown)) {
            self.move_selection(page);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::PageUp)) {
            self.move_selection(-page);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Home)) {
            self.select_row(0, false);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::End)) {
            let total = self.doc.as_ref().map(|d| d.visible_rows()).unwrap_or(0);
            if total > 0 {
                self.select_row(total - 1, false);
            }
        }
    }

    fn handle_drop(&mut self, ctx: &Context) {
        if matches!(self.modal, Modal::JsonString(_)) {
            self.drop_hover = false;
            return;
        }
        self.drop_hover = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if let Some(path) = dropped.into_iter().next() {
            self.request_open_path(path);
        }
    }

    fn handle_close(&mut self, ctx: &Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        if let Modal::JsonString(editor) = &mut self.modal {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            editor.error = Some("请先写回字符串或取消编辑".into());
        } else if self.dirty && !self.allow_close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !matches!(self.modal, Modal::Discard(After::Quit)) {
                self.modal = Modal::Discard(After::Quit);
            }
        }
    }

    fn update_title(&mut self, ctx: &Context) {
        let name = if self.scratch {
            "临时文档"
        } else {
            self.path
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("未命名")
        };
        let dirty = if self.dirty { " •" } else { "" };
        let title = if self.doc.is_some() || self.path.is_some() {
            format!("{name}{dirty} — JSON Arbor")
        } else {
            "JSON Arbor".into()
        };
        if title != self.last_title {
            self.last_title = title.clone();
            ctx.send_viewport_cmd(ViewportCommand::Title(title));
        }
    }

    fn sync_inspector(&mut self) {
        if self.inspector_for == self.selected {
            return;
        }
        self.inspector_for = self.selected;
        self.inspector_key.clear();
        self.inspector_value.clear();
        self.large_value = false;
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let Some(id) = self.selected else {
            return;
        };
        let Some(node) = doc.node(id) else {
            return;
        };
        if let Some(k) = doc.key_str(id) {
            self.inspector_key = k.to_string();
        }
        match node.kind() {
            Kind::Number | Kind::String => {
                if let Some(v) = node.value() {
                    let s = doc.str(v);
                    if node.kind() == Kind::String && s.len() > 200_000 {
                        self.large_value = true;
                    } else {
                        self.inspector_value = s.to_string();
                    }
                }
            }
            Kind::Bool => {
                self.inspector_value = if node.bool_value() { "true" } else { "false" }.into();
            }
            Kind::Null => self.inspector_value = "null".into(),
            Kind::Array | Kind::Object => {}
        }
    }
}

impl eframe::App for ArborApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if !self.cjk_loaded && !self.cjk_missing && !theme::ensure_cjk(ctx, &mut self.cjk_loaded) {
            self.cjk_missing = true;
        }
        if let Some(startup) = self.startup.take() {
            match startup {
                Startup::None => {}
                Startup::Open(path) => self.start_load(path),
                Startup::Demo(n) => {
                    let started = Instant::now();
                    let doc = demo_document(n);
                    self.file_bytes = 0;
                    self.parse_elapsed = Some(started.elapsed());
                    self.selected = Some(doc.root);
                    self.doc = Some(doc);
                    self.path = None;
                    self.scratch = false;
                    self.dirty = true;
                    self.view_mode = ViewMode::Tree;
                    self.flash(format!(
                        "已生成 {} 条演示数据，未关联文件",
                        fmt_u64(n as u64)
                    ));
                }
            }
        }
        self.poll_load(ctx);
        self.poll_search(ctx);
        self.handle_drop(ctx);
        self.handle_close(ctx);
        if self.pending_close {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        self.handle_shortcuts(ctx);
        self.update_title(ctx);
        if let Some(until) = self.flash_until {
            if Instant::now() > until {
                self.flash.clear();
                self.flash_until = None;
            }
        }

        self.show_workspace(ctx);
        self.modals(ctx);
        self.context_menu(ctx);
        if self.drop_hover {
            paint_drop_overlay(ctx, self.theme);
        }
    }
}

impl ArborApp {
    fn show_workspace(&mut self, ctx: &Context) {
        let theme = self.theme;
        egui::TopBottomPanel::top("toolbar")
            .frame(
                egui::Frame::default()
                    .fill(theme.toolbar)
                    .inner_margin(egui::Margin::symmetric(20, 10))
                    .stroke(Stroke::new(1.0, theme.line)),
            )
            .show(ctx, |ui| self.toolbar(ui));
        if self.doc.is_some() && self.load.is_none() && self.view_mode != ViewMode::Code {
            egui::TopBottomPanel::top("navigation")
                .frame(
                    egui::Frame::default()
                        .fill(theme.toolbar)
                        .inner_margin(egui::Margin::symmetric(20, 8))
                        .stroke(Stroke::new(1.0, theme.line)),
                )
                .show(ctx, |ui| self.navigation(ui));
        }
        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::default()
                    .fill(theme.toolbar)
                    .inner_margin(egui::Margin::symmetric(20, 7))
                    .stroke(Stroke::new(1.0, theme.line)),
            )
            .show(ctx, |ui| self.status(ui));
        if self.doc.is_some() && self.load.is_none() && self.view_mode == ViewMode::Tree {
            egui::SidePanel::right("inspector")
                .resizable(true)
                .default_width(340.0)
                .width_range(280.0..=480.0)
                .frame(
                    egui::Frame::default()
                        .fill(theme.bg)
                        .inner_margin(egui::Margin {
                            left: 4,
                            right: 16,
                            top: 14,
                            bottom: 14,
                        }),
                )
                .show(ctx, |ui| {
                    view::workspace_frame(theme)
                        .inner_margin(egui::Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            self.inspector(ui);
                        });
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(theme.bg).inner_margin(14))
            .show(ctx, |ui| self.center(ui));
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        let has_doc = self.doc.is_some() && self.load.is_none();
        self.text_focused = false;
        ui.horizontal(|ui| {
            let (mark, _) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), Sense::hover());
            ui.painter().rect(
                mark,
                8.0,
                theme.selection,
                Stroke::new(1.0, theme.accent.gamma_multiply(0.45)),
                egui::StrokeKind::Inside,
            );
            Icon::Tree.paint(ui.painter(), mark.center(), theme.accent, 1.2);
            ui.label(egui::RichText::new("JSON Arbor").font(theme::display_font(20.0)));
            ui.add_space(6.0);
            hairline(ui, theme);

            if primary_button(ui, theme, "打开文件")
                .on_hover_text(shortcut("O"))
                .clicked()
            {
                self.request_open_dialog();
            }
            if view::icon_text_button(
                ui,
                theme,
                Icon::Plus,
                "新建",
                theme.accent,
                theme.card,
                theme.line,
            )
            .on_hover_text(format!("新建空白 JSON  {}", shortcut("N")))
            .clicked()
            {
                self.request_new_empty();
            }
            if ghost_button(ui, theme, "粘贴")
                .on_hover_text(format!("从剪贴板载入  {}", shortcut("V")))
                .clicked()
            {
                self.request_paste();
            }
            if has_doc {
                ui.add_space(2.0);
                if ghost_button(ui, theme, "保存")
                    .on_hover_text(shortcut("S"))
                    .clicked()
                {
                    self.save();
                }
                ui.menu_button("文件选项", |ui| {
                    if ui.button("另存为…").on_hover_text(shortcut("⇧S")).clicked() {
                        ui.close();
                        self.save_as();
                    }
                    if ui.button("复制选中 JSON").clicked() {
                        ui.close();
                        self.copy_view();
                    }
                    if ui.button("载入示例数据").clicked() {
                        ui.close();
                        self.request_sample();
                    }
                    ui.separator();
                    ui.checkbox(&mut self.pretty_save, "缩进保存 (2空格)");
                });
                hairline(ui, theme);
                if ui
                    .add_enabled_ui(!self.undo.is_empty(), |ui| {
                        view::icon_button(ui, Icon::Undo, &format!("撤销  {}", shortcut("Z")))
                    })
                    .inner
                    .clicked()
                {
                    self.undo();
                }
                if ui
                    .add_enabled_ui(!self.redo.is_empty(), |ui| {
                        view::icon_button(ui, Icon::Redo, &format!("重做  {}", shortcut("⇧Z")))
                    })
                    .inner
                    .clicked()
                {
                    self.redo();
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if view::icon_button(ui, Icon::Help, "快捷键  F1").clicked() {
                    self.modal = Modal::Help;
                }
                let (icon, hint) = if theme.dark {
                    (Icon::Sun, "切换到浅色主题")
                } else {
                    (Icon::Moon, "切换到深色主题")
                };
                if view::icon_button(ui, icon, hint).clicked() {
                    self.theme = if theme.dark {
                        Theme::light()
                    } else {
                        Theme::dark()
                    };
                    self.theme.apply(ui.ctx());
                    ui.ctx().request_repaint();
                }
                if has_doc {
                    ui.add_space(6.0);
                    egui::Frame::default()
                        .fill(theme.field)
                        .stroke(Stroke::new(1.0, theme.line))
                        .corner_radius(8)
                        .inner_margin(egui::Margin::same(3))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            if view::segmented_tab(
                                ui,
                                theme,
                                self.view_mode == ViewMode::Code,
                                Some(Icon::Code),
                                "源码",
                            )
                            .on_hover_text("纯 JSON 源码查看与编辑")
                            .clicked()
                            {
                                self.view_mode = ViewMode::Code;
                            }
                            if view::segmented_tab(
                                ui,
                                theme,
                                self.view_mode == ViewMode::Split,
                                Some(Icon::Split),
                                "双栏",
                            )
                            .on_hover_text("树形结构 + JSON 源码双栏联动")
                            .clicked()
                            {
                                self.view_mode = ViewMode::Split;
                            }
                            if view::segmented_tab(
                                ui,
                                theme,
                                self.view_mode == ViewMode::Tree,
                                Some(Icon::Tree),
                                "树形",
                            )
                            .on_hover_text("树形视图 + 节点检查器")
                            .clicked()
                            {
                                self.view_mode = ViewMode::Tree;
                            }
                        });
                }
            });
        });
    }

    fn navigation(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        ui.horizontal(|ui| {
            let (icon, _) = ui.allocate_exact_size(egui::vec2(18.0, 28.0), Sense::hover());
            Icon::Search.paint(ui.painter(), icon.center(), theme.muted, 1.0);
            let search_width = (ui.available_width() * 0.28).clamp(150.0, 340.0);
            let search = ui
                .add(field(theme, &mut self.search, search_width, "搜索键或值").id_salt("search"));
            if search.changed() {
                self.search_at = Some(Instant::now());
            }
            if self.focus_search {
                search.request_focus();
                self.focus_search = false;
            }
            if search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                self.jump_hit(1);
                search.request_focus();
            }
            self.text_focused |= search.has_focus();
            let filter_active = self.search_case || !self.search_keys || !self.search_values;
            ui.menu_button(if filter_active { "筛选 ·" } else { "筛选" }, |ui| {
                let mut changed = ui.checkbox(&mut self.search_case, "区分大小写").changed();
                changed |= ui.checkbox(&mut self.search_keys, "搜索键").changed();
                changed |= ui.checkbox(&mut self.search_values, "搜索值").changed();
                if changed {
                    self.search_at = Some(Instant::now());
                }
            });
            let has_hits = self
                .search_job
                .as_ref()
                .is_some_and(|job| !job.hits.is_empty());
            ui.add_enabled_ui(has_hits, |ui| {
                if view::icon_button(ui, Icon::Up, "上一个匹配  Shift+F3").clicked() {
                    self.jump_hit(-1);
                }
                if view::icon_button(ui, Icon::Down, "下一个匹配  F3").clicked() {
                    self.jump_hit(1);
                }
            });
            ui.allocate_ui(egui::vec2(102.0, 0.0), |ui| {
                if let Some(job) = &self.search_job {
                    let count = fmt_u64(job.hits.len() as u64);
                    let label = if !job.done {
                        format!("搜索中 · {count}")
                    } else if job.capped {
                        format!("{count}+ 处匹配")
                    } else if let Some(index) = self.hit_cursor {
                        format!("{} / {count}", fmt_u64(index as u64 + 1))
                    } else {
                        format!("{count} 处匹配")
                    };
                    ui.label(egui::RichText::new(label).color(theme.muted).size(12.0));
                }
            });
            hairline(ui, theme);
            ui.label(egui::RichText::new("路径").color(theme.muted));
            let goto = ui.add(
                field(
                    theme,
                    &mut self.goto,
                    (ui.available_width() - 68.0).max(100.0),
                    "$.a[0].b 或 /a/0/b",
                )
                .id_salt("goto"),
            );
            self.text_focused |= goto.has_focus();
            if outline_button(ui, theme, "转到").clicked()
                || (goto.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
            {
                self.goto_path();
            }
        });
    }

    fn document_name(&self) -> &str {
        if self.scratch && self.path.is_none() {
            "临时 JSON 文档"
        } else {
            self.path
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("未命名文档")
        }
    }

    fn status(&self, ui: &mut egui::Ui) {
        let theme = self.theme;
        ui.horizontal(|ui| {
            let left_width = ui.available_width() * 0.58;
            ui.allocate_ui_with_layout(
                egui::vec2(left_width, 16.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    let status = if !self.flash.is_empty() {
                        &self.flash
                    } else if self.load.is_some() {
                        "正在读取文档"
                    } else if self.error.is_some() && self.doc.is_none() {
                        "打开失败"
                    } else if self.dirty {
                        "有未保存的修改"
                    } else if self.doc.is_some() {
                        "就绪 · 双击树节点可直接编辑，或在源码视图修改 JSON"
                    } else {
                        "未打开文档"
                    };
                    let (dot, _) = ui.allocate_exact_size(egui::vec2(7.0, 7.0), Sense::hover());
                    let color = if self.dirty {
                        theme.warning
                    } else if self.doc.is_some() {
                        theme.accent
                    } else {
                        theme.muted
                    };
                    ui.painter().circle_filled(dot.center(), 2.8, color);
                    view::clipped_label(
                        ui,
                        egui::RichText::new(status).color(theme.muted).size(12.0),
                    )
                    .on_hover_text(status);
                },
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(doc) = &self.doc {
                    let mut stats = vec![format!("{} 个节点", fmt_u64(doc.live_nodes))];
                    if self.file_bytes > 0 {
                        stats.push(fmt_bytes(self.file_bytes));
                    }
                    if let Some(elapsed) = self.parse_elapsed {
                        stats.push(fmt_ms(elapsed));
                    }
                    ui.label(
                        egui::RichText::new(stats.join("   ·   "))
                            .color(theme.muted)
                            .size(12.0),
                    );
                } else {
                    ui.label(
                        egui::RichText::new("JSON / JSONL")
                            .color(theme.muted)
                            .size(12.0),
                    );
                }
            });
        });
    }

    fn center(&mut self, ui: &mut egui::Ui) {
        if self.load.is_some() {
            self.loading_view(ui);
        } else if self.doc.is_some() {
            let theme = self.theme;
            match self.view_mode {
                ViewMode::Tree => {
                    view::workspace_frame(theme).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.document_header(ui);
                        view::divider(ui, theme);
                        self.tree_header(ui);
                        view::divider(ui, theme);
                        self.tree(ui);
                    });
                }
                ViewMode::Code => {
                    self.sync_code_editor();
                    view::workspace_frame(theme).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.document_header(ui);
                        view::divider(ui, theme);
                        self.code_editor_panel(ui);
                    });
                }
                ViewMode::Split => {
                    self.sync_code_editor();
                    let total_rect = ui.available_rect_before_wrap();
                    let gap = 12.0;
                    let left_w = ((total_rect.width() - gap) * 0.52).max(280.0);
                    let right_w = (total_rect.width() - gap - left_w).max(260.0);
                    let left_rect =
                        Rect::from_min_size(total_rect.min, Vec2::new(left_w, total_rect.height()));
                    let right_rect = Rect::from_min_size(
                        Pos2::new(left_rect.right() + gap, total_rect.top()),
                        Vec2::new(right_w, total_rect.height()),
                    );

                    let mut left_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("split-tree")
                            .max_rect(left_rect),
                    );
                    left_ui.shrink_clip_rect(left_rect);
                    view::workspace_frame(theme).show(&mut left_ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.document_header(ui);
                        view::divider(ui, theme);
                        self.tree_header(ui);
                        view::divider(ui, theme);
                        self.tree(ui);
                    });

                    let mut right_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("split-code")
                            .max_rect(right_rect),
                    );
                    right_ui.shrink_clip_rect(right_rect);
                    view::workspace_frame(theme).show(&mut right_ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.code_editor_panel(ui);
                    });
                    ui.advance_cursor_after_rect(total_rect);
                }
            }
        } else if let Some(err) = self.error.clone() {
            self.error_view(ui, &err);
        } else {
            self.empty_state(ui);
        }
    }

    fn document_header(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        egui::Frame::default()
            .inner_margin(egui::Margin::symmetric(14, 9))
            .show(ui, |ui| {
                let row_size = Vec2::new(ui.available_width(), ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(
                    row_size,
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        if self.view_mode != ViewMode::Code {
                            let mut depth = None;
                            ui.menu_button("展开", |ui| {
                                if ui.button("展开全部").clicked() {
                                    depth = Some(None);
                                    ui.close();
                                }
                                ui.horizontal(|ui| {
                                    if ui.button("展开到层级").clicked() {
                                        depth = Some(Some(self.expand_depth));
                                        ui.close();
                                    }
                                    ui.add(
                                        egui::DragValue::new(&mut self.expand_depth)
                                            .range(1..=24)
                                            .speed(0.05),
                                    );
                                });
                            });
                            let collapse = ghost_button(ui, theme, "全部折叠").clicked();
                            let doc = self.doc.as_mut().unwrap();
                            if collapse {
                                doc.collapse_all();
                                self.scroll_row = 0;
                                self.selected = Some(doc.root);
                            }
                            match depth {
                                Some(Some(level)) => doc.expand_to_depth(level),
                                Some(None) => doc.expand_all(),
                                None => {}
                            }
                        }
                        let doc = self.doc.as_ref().unwrap();
                        let source = doc.source.label();
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            view::badge_pill(ui, source, theme.accent, theme.accent_soft);
                            let name = self.document_name();
                            let label = if self.dirty {
                                format!("{name}  •")
                            } else {
                                name.to_owned()
                            };
                            view::clipped_label(ui, egui::RichText::new(label).size(15.0).strong())
                                .on_hover_text(
                                    self.path
                                        .as_deref()
                                        .map(|path| path.display().to_string())
                                        .unwrap_or_else(|| name.to_owned()),
                                );
                        });
                    },
                );
            });
    }

    fn tree_header(&self, ui: &mut egui::Ui) {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, self.theme.toolbar);
        let text = |x, label| {
            ui.painter().text(
                Pos2::new(x, rect.center().y),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(12.0),
                self.theme.muted,
            );
        };
        text(rect.left() + 14.0, "行");
        text(rect.left() + GUTTER + 12.0, "键 / 值");
        text(rect.right() - SCROLLBAR - TYPE_COL, "类型");
    }

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        let area = ui.max_rect();
        let width = area.width().min(1020.0);
        let height = area.height().min(430.0);
        let content = Rect::from_center_size(area.center(), egui::vec2(width, height));

        let mut card_ui = ui.new_child(egui::UiBuilder::new().max_rect(content));
        view::workspace_frame(theme)
            .inner_margin(egui::Margin::symmetric(28, 24))
            .show(&mut card_ui, |ui| {
                let inner = ui.max_rect();
                ui.set_min_size(inner.size());
                let art_w = (inner.width() * 0.43).clamp(240.0, 410.0);
                let art_card = Rect::from_min_max(
                    Pos2::new(inner.right() - art_w, inner.top() + 8.0),
                    Pos2::new(inner.right() - 4.0, inner.bottom() - 8.0),
                );
                ui.painter().rect(
                    art_card,
                    12.0,
                    theme.card,
                    Stroke::new(1.0, theme.line),
                    egui::StrokeKind::Inside,
                );
                view::tree_illustration(ui.painter(), art_card.shrink(10.0), theme);

                let copy = Rect::from_min_max(
                    Pos2::new(inner.left() + 4.0, inner.top() + 18.0),
                    Pos2::new(art_card.left() - 28.0, inner.bottom() - 8.0),
                );
                let mut intro = ui.new_child(egui::UiBuilder::new().max_rect(copy));
                intro.spacing_mut().item_spacing.y = 12.0;
                view::badge_pill(&mut intro, "JSON / JSONL WORKBENCH", theme.accent, theme.accent_soft);
                intro.label(
                    egui::RichText::new("查看与编辑 JSON 数据").font(theme::display_font(34.0)),
                );
                intro.label(
                    egui::RichText::new(
                        "支持树形虚拟滚动浏览、源码语法高亮编辑与双栏实时同步。\n拖入文件即可解析，或直接新建 / 载入示例开始编辑。",
                    )
                    .size(15.0)
                    .color(theme.muted),
                );
                intro.add_space(6.0);
                intro.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                    ui.spacing_mut().interact_size.y = 36.0;
                    if primary_button(ui, theme, "新建 / 编写 JSON")
                        .on_hover_text(shortcut("N"))
                        .clicked()
                    {
                        self.request_new_empty();
                    }
                    if outline_button(ui, theme, "打开文件")
                        .on_hover_text(shortcut("O"))
                        .clicked()
                    {
                        self.request_open_dialog();
                    }
                    if outline_button(ui, theme, "从剪贴板粘贴")
                        .on_hover_text(shortcut("V"))
                        .clicked()
                    {
                        self.request_paste();
                    }
                    if ghost_button(ui, theme, "载入示例数据").clicked() {
                        self.request_sample();
                    }
                });
                intro.add_space(10.0);
                view::divider(&mut intro, theme);
                intro.add_space(2.0);
                intro.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                    for (keys, desc) in [
                        (shortcut("N"), "新建"),
                        (shortcut("O"), "打开"),
                        (shortcut("V"), "粘贴"),
                        ("双击节点".into(), "行内编辑"),
                    ] {
                        view::keycap(ui, theme, &keys);
                        ui.label(egui::RichText::new(desc).color(theme.muted).size(12.0));
                        ui.add_space(4.0);
                    }
                });
            });
    }

    fn loading_view(&self, ui: &mut egui::Ui) {
        let job = self.load.as_ref().unwrap();
        let done = job.progress.load(Ordering::Relaxed);
        let frac = if job.total == 0 {
            0.0
        } else {
            (done as f32 / job.total as f32).clamp(0.0, 1.0)
        };
        ui.vertical_centered(|ui| {
            ui.add_space(140.0);
            ui.label(egui::RichText::new("正在解析").size(22.0));
            ui.label(egui::RichText::new(&job.label).color(self.theme.muted));
            ui.add_space(12.0);
            ui.add(
                egui::ProgressBar::new(frac)
                    .show_percentage()
                    .desired_width(420.0)
                    .text(format!("{} / {}", fmt_bytes(done), fmt_bytes(job.total))),
            );
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(format!("已用时 {}", fmt_ms(job.started.elapsed())))
                    .color(self.theme.muted),
            );
        });
    }

    fn error_view(&mut self, ui: &mut egui::Ui, err: &ParseError) {
        ui.vertical_centered(|ui| {
            ui.add_space(100.0);
            ui.label(
                egui::RichText::new("无法解析")
                    .size(22.0)
                    .color(self.theme.danger),
            );
            ui.add_space(8.0);
            ui.label(err.message.clone());
            ui.label(
                egui::RichText::new(format!("第 {} 行，第 {} 列", err.line, err.column))
                    .color(self.theme.muted),
            );
            if !err.snippet.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(&err.snippet)
                        .font(FontId::monospace(13.0))
                        .color(self.theme.string),
                );
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if primary_button(ui, self.theme, "重新打开").clicked() {
                    self.request_open_dialog();
                }
                if outline_button(ui, self.theme, "再贴一次").clicked() {
                    self.request_paste();
                }
                if ghost_button(ui, self.theme, "新建空白 JSON").clicked() {
                    self.load_new_empty();
                }
            });
        });
    }

    fn code_editor_panel(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        egui::Frame::default()
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    egui::Frame::default()
                        .fill(theme.field)
                        .stroke(Stroke::new(1.0, theme.line))
                        .corner_radius(7)
                        .inner_margin(egui::Margin::same(2))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            if view::segmented_tab(
                                ui,
                                theme,
                                self.code_scope == CodeScope::Document,
                                None,
                                "整篇文档",
                            )
                            .clicked()
                                && self.code_scope != CodeScope::Document
                            {
                                self.code_scope = CodeScope::Document;
                                self.code_dirty = false;
                                self.sync_code_editor();
                            }
                            if view::segmented_tab(
                                ui,
                                theme,
                                self.code_scope == CodeScope::Selection,
                                None,
                                "选中节点",
                            )
                            .clicked()
                                && self.code_scope != CodeScope::Selection
                            {
                                self.code_scope = CodeScope::Selection;
                                self.code_dirty = false;
                                self.sync_code_editor();
                            }
                        });

                    if !self.code_too_large {
                        if view::icon_text_button(
                            ui,
                            theme,
                            Icon::Format,
                            "格式化",
                            theme.accent,
                            theme.card,
                            theme.line,
                        )
                        .on_hover_text("2 空格缩进美化")
                        .clicked()
                        {
                            self.format_code_text(true);
                        }
                        if ghost_button(ui, theme, "压缩")
                            .on_hover_text("压缩为单行 JSON")
                            .clicked()
                        {
                            self.format_code_text(false);
                        }
                        if view::icon_text_button(
                            ui,
                            theme,
                            Icon::Copy,
                            "复制",
                            theme.text,
                            Color32::TRANSPARENT,
                            Color32::TRANSPARENT,
                        )
                        .clicked()
                        {
                            self.copy_text(self.code_text.clone());
                        }
                        if self.code_dirty {
                            if ghost_button(ui, theme, "还原").clicked() {
                                self.revert_code_editor();
                            }
                            let can_apply = self.code_error.is_none();
                            if ui
                                .add_enabled_ui(can_apply, |ui| {
                                    primary_button(ui, theme, "应用修改")
                                })
                                .inner
                                .on_hover_text(format!("同步到树  {}", shortcut("↵")))
                                .clicked()
                            {
                                self.apply_code_editor();
                            }
                        }
                    }
                    if let Some(doc) = &self.doc {
                        let target = match self.code_scope {
                            CodeScope::Document => doc.root,
                            CodeScope::Selection => self.selected.unwrap_or(doc.root),
                        };
                        self.json_string_menu(ui, target);
                    }
                });
            });
        view::divider(ui, theme);

        if self.code_too_large {
            egui::Frame::default()
                .inner_margin(egui::Margin::same(24))
                .show(ui, |ui| {
                    view::section_card(theme).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.label(
                            egui::RichText::new("当前范围数据量较大")
                                .size(16.0)
                                .strong(),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "为保证界面流畅，源码编辑器仅自动加载 {} 字节 / {} 个节点以内的 JSON。\n你可以在左侧树中选择较小的子节点并切换到「选中节点」查看或编辑，或使用「导出子树」。",
                                fmt_bytes(MAX_CODE_BYTES as u64),
                                fmt_u64(MAX_CODE_NODES)
                            ))
                            .color(theme.muted),
                        );
                        ui.horizontal(|ui| {
                            if self.code_scope == CodeScope::Document
                                && self.selected.is_some()
                                && outline_button(ui, theme, "查看选中节点源码").clicked()
                            {
                                self.code_scope = CodeScope::Selection;
                                self.code_dirty = false;
                                self.sync_code_editor();
                            }
                            if ghost_button(ui, theme, "导出当前节点").clicked() {
                                self.export_selection();
                            }
                        });
                    });
                });
            return;
        }

        // Status / Validation strip
        egui::Frame::default()
            .fill(theme.toolbar)
            .inner_margin(egui::Margin::symmetric(14, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(err) = &self.code_error {
                        view::badge_pill(ui, "语法错误", theme.danger, theme.danger_soft);
                        view::clipped_label(
                            ui,
                            egui::RichText::new(err).color(theme.danger).size(12.0),
                        )
                        .on_hover_text(err);
                    } else if self.code_dirty {
                        view::badge_pill(ui, "未应用", theme.warning, theme.hit);
                        ui.label(
                            egui::RichText::new("JSON 有效，点击「应用修改」或按 Cmd/Ctrl+Enter 同步到树")
                                .color(theme.muted)
                                .size(12.0),
                        );
                    } else {
                        view::badge_pill(ui, "已同步", theme.success, theme.accent_soft);
                        let lines = self.code_text.lines().count().max(1);
                        ui.label(
                            egui::RichText::new(format!(
                                "{} 行  ·  {}",
                                fmt_u64(lines as u64),
                                fmt_bytes(self.code_text.len() as u64)
                            ))
                            .color(theme.muted)
                            .size(12.0),
                        );
                    }
                });
            });
        view::divider(ui, theme);

        let avail = ui.available_rect_before_wrap();
        ui.painter().rect_filled(avail, 0.0, theme.field);
        egui::ScrollArea::both()
            .id_salt("code-editor-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let line_count = self.code_text.split('\n').count().max(1);
                let gutter_chars = line_count.to_string().len().max(2);
                let gutter_w = gutter_chars as f32 * 8.5 + 18.0;
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap_width: f32| {
                    let job = view::highlight_json_layout(
                        buf.as_str(),
                        theme,
                        FontId::monospace(13.0),
                        f32::INFINITY,
                    );
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    // Line number column
                    let mut nums = String::with_capacity(line_count * 4);
                    for i in 1..=line_count {
                        if i > 1 {
                            nums.push('\n');
                        }
                        nums.push_str(&i.to_string());
                    }
                    egui::Frame::default()
                        .fill(theme.toolbar)
                        .inner_margin(egui::Margin {
                            left: 8,
                            right: 8,
                            top: 10,
                            bottom: 10,
                        })
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(gutter_w, 0.0),
                                egui::Layout::top_down(egui::Align::Max),
                                |ui| {
                                    ui.set_min_width(gutter_w);
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(nums)
                                                .font(FontId::monospace(13.0))
                                                .color(theme.muted),
                                        )
                                        .selectable(false),
                                    );
                                },
                            );
                        });
                    let editor_w = (avail.width() - gutter_w - 16.0).max(0.0);
                    let resp = ui.add_sized(
                        Vec2::new(editor_w, (avail.height() - 16.0).max(200.0)),
                        TextEdit::multiline(&mut self.code_text)
                            .id_salt("json-code-editor")
                            .font(FontId::monospace(13.0))
                            .code_editor()
                            .margin(egui::Margin::same(10))
                            .frame(false)
                            .layouter(&mut layouter),
                    );
                    self.text_focused |= resp.has_focus();
                    if resp.changed() {
                        self.code_dirty = true;
                        self.validate_code_text();
                    }
                    if resp.has_focus()
                        && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter))
                        && self.code_error.is_none()
                    {
                        self.apply_code_editor();
                    }
                });
            });
    }

    fn tree(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        let sb = Rect::from_min_max(
            Pos2::new(rect.right() - SCROLLBAR, rect.top()),
            rect.right_bottom(),
        );
        let content = Rect::from_min_max(rect.left_top(), Pos2::new(sb.left(), rect.bottom()));
        let rows_fit = (content.height() / ROW_H).floor().max(1.0) as u64;
        self.rows_fit = rows_fit;
        let total = self.doc.as_ref().map(|d| d.visible_rows()).unwrap_or(0);
        let max_offset = total.saturating_sub(rows_fit);
        if let Some(row) = self.scroll_to.take() {
            self.ensure_visible(row);
        }
        self.scroll_row = self.scroll_row.min(max_offset);

        let pointer = ui.input(|i| i.pointer.interact_pos());
        let hovered = response.hovered();
        if self.sb_drag.is_none() && hovered {
            let delta = ui.input(|i| i.smooth_scroll_delta.y);
            if delta != 0.0 {
                let scroll = self.scroll_fraction - delta / ROW_H;
                let lines = scroll.trunc() as i64;
                self.scroll_fraction = scroll.fract();
                self.scroll_row =
                    (self.scroll_row as i64 + lines).clamp(0, max_offset as i64) as u64;
                if (self.scroll_row == 0 && scroll < 0.0)
                    || (self.scroll_row == max_offset && scroll > 0.0)
                {
                    self.scroll_fraction = 0.0;
                }
            }
        }
        self.hover_row = None;
        if let Some(pos) = pointer {
            if content.contains(pos) {
                let local = ((pos.y - content.top()) / ROW_H).floor().max(0.0) as u64;
                let row = self.scroll_row + local;
                if row < total {
                    self.hover_row = Some(row);
                }
            }
        }
        let thumb = thumb_rect(sb, self.scroll_row, max_offset, rows_fit, total);
        if response.drag_started() {
            if let Some(pos) = pointer {
                if max_offset > 0 && thumb.contains(pos) {
                    self.sb_drag = Some(SbDrag {
                        grab: pos.y - thumb.top(),
                    });
                }
            }
        }
        if let Some(drag) = &self.sb_drag {
            if response.dragged() {
                if let Some(pos) = pointer {
                    let travel = (sb.height() - thumb.height()).max(1.0);
                    let top = pos.y - drag.grab;
                    let frac = ((top - sb.top()) / travel).clamp(0.0, 1.0);
                    self.scroll_row = (frac as f64 * max_offset as f64).round() as u64;
                }
            } else {
                self.sb_drag = None;
            }
        }
        if response.clicked() {
            if let Some(pos) = pointer {
                if sb.contains(pos) && !thumb.contains(pos) {
                    let page = rows_fit.max(1);
                    if pos.y < thumb.top() {
                        self.scroll_row = self.scroll_row.saturating_sub(page);
                    } else {
                        self.scroll_row = (self.scroll_row + page).min(max_offset);
                    }
                } else if content.contains(pos) {
                    response.request_focus();
                    self.hit_row(pos, content, false, response.double_clicked());
                }
            }
        }
        if response.secondary_clicked() {
            if let Some(pos) = pointer {
                if content.contains(pos) {
                    self.hit_row(pos, content, true, false);
                }
            }
        }
        let total = self.doc.as_ref().map(|d| d.visible_rows()).unwrap_or(0);
        let max_offset = total.saturating_sub(rows_fit);
        self.scroll_row = self.scroll_row.min(max_offset);
        let thumb = thumb_rect(sb, self.scroll_row, max_offset, rows_fit, total);
        self.paint_tree(ui, content, sb, thumb, total);
    }

    fn hit_row(&mut self, pos: Pos2, content: Rect, secondary: bool, double: bool) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let local = ((pos.y - content.top()) / ROW_H).floor().max(0.0) as u64;
        let row = self.scroll_row + local;
        let Some(loc) = doc.locate(row) else {
            return;
        };
        if self.inline_edit.as_ref().is_some_and(|e| e.id != loc.id) {
            self.inline_edit = None;
        }
        self.selected = Some(loc.id);
        self.inspector_for = None;
        if secondary {
            self.menu = Some((loc.id, pos));
            return;
        }
        if loc.closing {
            return;
        }
        let center_x = chevron_x(content, loc.depth);
        let twistie = Rect::from_min_size(
            Pos2::new(center_x - 9.0, content.top() + local as f32 * ROW_H),
            Vec2::new(18.0, ROW_H),
        );
        let is_container = doc
            .node(loc.id)
            .map(|n| n.kind().is_container())
            .unwrap_or(false);
        let has_children = !doc.children(loc.id).is_empty();
        if is_container && has_children && (double || twistie.contains(pos)) {
            if let Some(doc) = self.doc.as_mut() {
                let _ = doc.toggle_collapsed(loc.id);
                if self.selected.and_then(|sel| doc.row_of(sel)).is_none() {
                    self.selected = Some(loc.id);
                }
            }
        } else if double && !is_container {
            self.start_inline_edit(loc.id, InlineField::Value);
        }
    }

    fn paint_tree(&mut self, ui: &mut egui::Ui, content: Rect, sb: Rect, thumb: Rect, total: u64) {
        let theme = self.theme;
        let painter = ui.painter_at(content.union(sb));
        let gutter = Rect::from_min_size(content.min, egui::vec2(GUTTER, content.height()));
        painter.rect_filled(gutter, 0.0, theme.toolbar);
        let mut inline_slot: Option<(Rect, InlineField)> = None;
        {
            let Some(doc) = &self.doc else {
                return;
            };
            let font = FontId::monospace(13.0);
            let Some(mut loc) = doc.locate(self.scroll_row) else {
                return;
            };
            let hits = self.search_job.as_ref().map(|job| &job.hits);
            let current_hit = self
                .hit_cursor
                .and_then(|cursor| hits?.get(cursor))
                .copied();
            for i in 0..self.rows_fit {
                let row = self.scroll_row + i;
                if row >= total {
                    break;
                }
                let y = content.top() + i as f32 * ROW_H;
                let row_rect = Rect::from_min_size(
                    Pos2::new(content.left(), y),
                    egui::vec2(content.width(), ROW_H),
                );
                let selected = self.selected == Some(loc.id);
                let bg = if selected {
                    theme.selection
                } else if current_hit == Some(loc.id) {
                    theme.hit
                } else if self.hover_row == Some(row) {
                    theme.hover
                } else {
                    Color32::TRANSPARENT
                };
                if bg != Color32::TRANSPARENT {
                    let pill = row_rect.shrink2(egui::vec2(3.0, 1.0));
                    let border = if selected {
                        Stroke::new(1.0, theme.accent)
                    } else {
                        Stroke::NONE
                    };
                    painter.rect(pill, 5.0, bg, border, egui::StrokeKind::Inside);
                }
                if !loc.closing && hits.is_some_and(|h| h.binary_search(&loc.id).is_ok()) {
                    painter.circle_filled(
                        row_rect.left_center() + egui::vec2(10.0, 0.0),
                        2.8,
                        theme.number,
                    );
                }
                painter.text(
                    Pos2::new(gutter.right() - 9.0, row_rect.center().y),
                    Align2::RIGHT_CENTER,
                    (row + 1).to_string(),
                    FontId::monospace(11.0),
                    if selected { theme.accent } else { theme.muted },
                );
                let editing_field = self
                    .inline_edit
                    .as_ref()
                    .filter(|e| !loc.closing && e.id == loc.id)
                    .map(|e| e.field);
                let (key_rect, val_rect) =
                    paint_row(&painter, doc, loc, row_rect, theme, &font, editing_field);
                if let Some(f) = editing_field {
                    inline_slot = Some((
                        match f {
                            InlineField::Key => key_rect,
                            InlineField::Value => val_rect,
                        },
                        f,
                    ));
                }
                if let Some(next) = doc.next_row(loc) {
                    loc = next;
                } else {
                    break;
                }
            }
            painter.vline(
                gutter.right(),
                content.y_range(),
                Stroke::new(1.0, theme.grid),
            );
            if total > self.rows_fit {
                let fill = if hovered_sb(ui, sb) || self.sb_drag.is_some() {
                    theme.muted
                } else {
                    theme.outline
                };
                painter.rect_filled(thumb, 4.0, fill);
            }
            if hovered_sb(ui, sb) {
                ui.ctx().set_cursor_icon(CursorIcon::Default);
            }
        }

        if let (Some((edit_rect, _)), Some(edit)) = (inline_slot, self.inline_edit.as_mut()) {
            let mut commit = false;
            let mut cancel = false;
            let resp = ui
                .put(
                    edit_rect.shrink2(Vec2::new(0.0, 2.0)),
                    TextEdit::singleline(&mut edit.text)
                        .id_salt(("inline-tree-edit", edit.id))
                        .font(FontId::monospace(13.0))
                        .background_color(theme.field)
                        .text_color(theme.text)
                        .margin(egui::Margin::symmetric(6, 2)),
                );
            if edit.request_focus {
                resp.request_focus();
                edit.request_focus = false;
            }
            self.text_focused |= resp.has_focus();
            if resp.has_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                commit = true;
            } else if resp.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                cancel = true;
            } else if resp.lost_focus() {
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    commit = true;
                } else {
                    cancel = true;
                }
            }
            if commit {
                self.commit_inline_edit();
            } else if cancel {
                self.inline_edit = None;
            }
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        self.sync_inspector();
        let theme = self.theme;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("节点检查器").size(17.0).strong());
            if let Some(id) = self.selected {
                if let Some(node) = self.doc.as_ref().and_then(|d| d.node(id)) {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        view::badge_pill(
                            ui,
                            node.kind().label(),
                            theme.kind_color(node.kind()),
                            theme.kind_bg(node.kind()),
                        );
                    });
                }
            }
        });
        ui.add_space(6.0);
        view::divider(ui, theme);
        ui.add_space(6.0);

        let snap = self.doc.as_ref().and_then(|doc| {
            let id = self.selected?;
            let node = doc.node(id)?;
            let preview = if node.kind().is_container()
                && doc.subtree_at_least(id, MAX_PREVIEW_NODES) < MAX_PREVIEW_NODES
            {
                doc.to_bounded_json(id, true, MAX_PREVIEW_BYTES)
            } else {
                None
            };
            Some(InspectorSnap {
                id,
                kind: node.kind(),
                child_count: doc.child_count(id),
                bool_value: node.bool_value(),
                path: doc.json_path(id),
                pointer: doc.json_pointer(id),
                value_len: node.value().map(|v| doc.str(v).len()).unwrap_or(0),
                depth: doc.depth_of(id),
                parent_object: doc
                    .parent_of(id)
                    .and_then(|p| doc.node(p))
                    .is_some_and(|p| p.kind() == Kind::Object),
                counts: doc.counts,
                preview,
            })
        });
        let Some(snap) = snap else {
            ui.label(egui::RichText::new("在树中选择一个节点。").color(theme.muted));
            return;
        };
        let kind = snap.kind;

        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;

            view::section_card(theme).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("节点路径")
                            .color(theme.muted)
                            .size(12.0),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(format!("深度 {}", snap.depth))
                                .size(11.0)
                                .color(theme.muted),
                        );
                    });
                });
                egui::Frame::default()
                    .fill(theme.field)
                    .stroke(Stroke::new(1.0, theme.line))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::symmetric(9, 6))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        view::clipped_label(
                            ui,
                            egui::RichText::new(&snap.path)
                                .font(FontId::monospace(12.5))
                                .color(theme.key),
                        )
                        .on_hover_text(&snap.path);
                    });
                ui.horizontal_wrapped(|ui| {
                    if ghost_button(ui, theme, "复制路径").clicked() {
                        self.copy_path(false);
                    }
                    if ghost_button(ui, theme, "复制指针")
                        .on_hover_text(if snap.pointer.is_empty() {
                            "/"
                        } else {
                            &snap.pointer
                        })
                        .clicked()
                    {
                        self.copy_path(true);
                    }
                });
            });

            view::section_card(theme).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("类型").color(theme.muted));
                    let mut chosen = kind;
                    egui::ComboBox::from_id_salt("kind")
                        .selected_text(
                            egui::RichText::new(kind.label())
                                .monospace()
                                .color(theme.kind_color(kind)),
                        )
                        .width(100.0)
                        .show_ui(ui, |ui| {
                            for item in Kind::all() {
                                ui.selectable_value(&mut chosen, item, item.label());
                            }
                        });
                    if chosen != kind {
                        self.change_selected_kind(chosen);
                    }
                });
                if snap.parent_object {
                    ui.label(egui::RichText::new("键名").color(theme.muted).size(12.0));
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 72.0).max(60.0);
                        let resp =
                            ui.add(field(theme, &mut self.inspector_key, width, "").id_salt("key"));
                        if self.focus_key {
                            resp.request_focus();
                            self.focus_key = false;
                        }
                        self.text_focused |= resp.has_focus();
                        if outline_button(ui, theme, "重命名").clicked()
                            || (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                        {
                            self.apply_inspector_key();
                        }
                    });
                } else {
                    self.focus_key = false;
                }

                match kind {
                    Kind::Null => {
                        view::badge_pill(ui, "null", theme.keyword, theme.kind_bg(Kind::Null));
                    }
                    Kind::Bool => {
                        let mut value = snap.bool_value;
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("值").color(theme.muted));
                            if view::segmented_tab(ui, theme, value, None, "true").clicked() {
                                value = true;
                            }
                            if view::segmented_tab(ui, theme, !value, None, "false").clicked() {
                                value = false;
                            }
                        });
                        if value != snap.bool_value {
                            let prepared = self
                                .doc
                                .as_mut()
                                .and_then(|doc| doc.set_bool(snap.id, value).ok());
                            if let Some((tx, undo)) = prepared {
                                self.commit(tx, undo);
                            }
                        }
                    }
                    Kind::Number | Kind::String => {
                        if self.large_value {
                            ui.label(format!(
                                "字符串过长（{} 字节）。可导出子树或替换 JSON。",
                                fmt_u64(snap.value_len as u64)
                            ));
                        } else {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(if kind == Kind::String {
                                        "值 · 无需引号"
                                    } else {
                                        "数值字面量"
                                    })
                                    .color(theme.muted)
                                    .size(12.0),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{} 字符",
                                                self.inspector_value.chars().count()
                                            ))
                                            .size(11.0)
                                            .color(theme.muted),
                                        );
                                    },
                                );
                            });
                            let edit = if kind == Kind::String {
                                TextEdit::multiline(&mut self.inspector_value)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_rows(4)
                                    .desired_width(f32::INFINITY)
                                    .margin(egui::Margin::same(8))
                            } else {
                                field(theme, &mut self.inspector_value, f32::INFINITY, "")
                            };
                            let resp = ui.add(edit.id_salt("value"));
                            self.text_focused |= resp.has_focus();
                            let num_valid =
                                kind != Kind::Number || is_json_number(self.inspector_value.trim());
                            if !num_valid {
                                ui.label(
                                    egui::RichText::new("不是有效的 JSON 数字格式")
                                        .color(theme.danger)
                                        .size(12.0),
                                );
                            }
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled_ui(num_valid, |ui| {
                                        primary_button(ui, theme, "应用值")
                                    })
                                    .inner
                                    .clicked()
                                    || (num_valid
                                        && kind == Kind::Number
                                        && resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(Key::Enter)))
                                    || (kind == Kind::String
                                        && resp.has_focus()
                                        && ui.input_mut(|i| {
                                            i.consume_key(Modifiers::COMMAND, Key::Enter)
                                        }))
                                {
                                    self.apply_inspector_value();
                                }
                                if ghost_button(ui, theme, "重置").clicked() {
                                    self.inspector_for = None;
                                    self.sync_inspector();
                                }
                            });
                        }
                    }
                    Kind::Array | Kind::Object => {
                        ui.label(
                            egui::RichText::new(format!(
                                "包含 {} 个{}",
                                fmt_u64(snap.child_count as u64),
                                if kind == Kind::Array {
                                    "元素"
                                } else {
                                    "字段"
                                }
                            ))
                            .color(theme.muted)
                            .size(12.0),
                        );
                    }
                }
            });

            if kind.is_container() {
                view::section_card(theme).show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(if kind == Kind::Object {
                            "添加字段"
                        } else {
                            "追加元素"
                        })
                        .strong(),
                    );
                    if kind == Kind::Object {
                        let resp = ui.add(
                            field(theme, &mut self.add_key, f32::INFINITY, "键名（留空自动生成）")
                                .id_salt("add-key"),
                        );
                        self.text_focused |= resp.has_focus();
                    }
                    let val_resp = ui.add(
                        field(
                            theme,
                            &mut self.add_value,
                            f32::INFINITY,
                            "初始 JSON 值（可选，如 \"abc\" / 42 / true）",
                        )
                        .id_salt("add-value"),
                    );
                    self.text_focused |= val_resp.has_focus();
                    ui.horizontal(|ui| {
                        let mut add_enabled = true;
                        if !self.add_value.trim().is_empty() {
                            add_enabled = true;
                            ui.label(
                                egui::RichText::new("按初始 JSON 解析")
                                    .color(theme.accent)
                                    .size(11.0),
                            );
                        } else {
                            egui::ComboBox::from_id_salt("add-kind")
                                .selected_text(egui::RichText::new(self.add_kind.label()).monospace())
                                .width(92.0)
                                .show_ui(ui, |ui| {
                                    for item in Kind::all() {
                                        ui.selectable_value(&mut self.add_kind, item, item.label());
                                    }
                                });
                        }
                        if add_enabled && outline_button(ui, theme, "添加").clicked() {
                            self.add_child();
                        }
                    });
                });
            }

            if let Some(preview) = &snap.preview {
                view::section_card(theme).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("子树 JSON 预览").strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ghost_button(ui, theme, "编辑源码").clicked() {
                                self.code_scope = CodeScope::Selection;
                                self.code_dirty = false;
                                self.code_synced_gen = u64::MAX;
                                self.view_mode = ViewMode::Split;
                            }
                            if ghost_button(ui, theme, "复制").clicked() {
                                self.copy_selection_json(true);
                            }
                        });
                    });
                    egui::Frame::default()
                        .fill(theme.field)
                        .stroke(Stroke::new(1.0, theme.line))
                        .corner_radius(6)
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("inspector-json-preview")
                                .max_height(180.0)
                                .show(ui, |ui| {
                                    let job = view::highlight_json_layout(
                                        preview,
                                        theme,
                                        FontId::monospace(12.0),
                                        ui.available_width(),
                                    );
                                    ui.add(egui::Label::new(job).selectable(true));
                                });
                        });
                });
            }

            view::section_card(theme).show(ui, |ui| {
                ui.label(egui::RichText::new("节点操作").strong());
                ui.horizontal_wrapped(|ui| {
                    if view::icon_text_button(
                        ui,
                        theme,
                        Icon::Copy,
                        "复制 JSON",
                        theme.accent,
                        theme.card,
                        theme.line,
                    )
                    .clicked()
                    {
                        self.copy_selection_json(false);
                    }
                    if outline_button(ui, theme, "导出子树").clicked() {
                        self.export_selection();
                    }
                    self.json_string_menu(ui, snap.id);
                });
                ui.horizontal_wrapped(|ui| {
                    if ghost_button(ui, theme, "克隆节点").clicked() {
                        self.duplicate_selected();
                    }
                    if ghost_button(ui, theme, "替换 JSON…")
                        .on_hover_text("替换为新的 JSON 子树")
                        .clicked()
                    {
                        self.open_replace(snap.id);
                    }
                    if view::icon_text_button(
                        ui,
                        theme,
                        Icon::Trash,
                        "删除",
                        theme.danger,
                        Color32::TRANSPARENT,
                        Color32::TRANSPARENT,
                    )
                    .clicked()
                    {
                        self.delete_selected();
                    }
                });
            });

            egui::CollapsingHeader::new("文档统计").show(ui, |ui| {
                egui::Grid::new("counts")
                    .num_columns(2)
                    .spacing([20.0, 6.0])
                    .show(ui, |ui| {
                        for (label, count, kind_c) in [
                            ("对象", snap.counts.objects, Kind::Object),
                            ("数组", snap.counts.arrays, Kind::Array),
                            ("字符串", snap.counts.strings, Kind::String),
                            ("数字", snap.counts.numbers, Kind::Number),
                            ("布尔值", snap.counts.bools, Kind::Bool),
                            ("空值", snap.counts.nulls, Kind::Null),
                        ] {
                            ui.label(egui::RichText::new(label).color(theme.kind_color(kind_c)));
                            ui.monospace(fmt_u64(count));
                            ui.end_row();
                        }
                    });
            });
            if let Some(doc) = &self.doc {
                for warning in &doc.warnings {
                    ui.label(egui::RichText::new(warning).color(theme.warning).size(12.0));
                }
            }
        });
    }

    fn modals(&mut self, ctx: &Context) {
        let theme = self.theme;
        match &self.modal {
            Modal::None => {}
            Modal::JsonString(_) => self.json_string_modal(ctx),
            Modal::Discard(_) => {
                let mut open = true;
                egui::Window::new("未保存的更改")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 12.0;
                        ui.label("当前文档有未保存修改。继续会丢掉这些修改。");
                        ui.horizontal(|ui| {
                            if danger_button(ui, theme, "放弃并继续").clicked() {
                                self.confirm_discard();
                            }
                            if outline_button(ui, theme, "取消").clicked() {
                                self.modal = Modal::None;
                            }
                        });
                    });
                if !open {
                    self.modal = Modal::None;
                }
            }
            Modal::Delete { id, count } => {
                let id = *id;
                let count = *count;
                egui::Window::new("删除大子树")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 12.0;
                        ui.label(format!("将删除至少 {} 个节点。删除后可按撤销恢复。", fmt_u64(count)));
                        ui.horizontal(|ui| {
                            if danger_button(ui, theme, "确认删除").clicked() {
                                self.modal = Modal::None;
                                self.delete_id(id);
                            }
                            if outline_button(ui, theme, "取消").clicked() {
                                self.modal = Modal::None;
                            }
                        });
                    });
            }
            Modal::Help => {
                let mut open = true;
                egui::Window::new("快捷键与使用指南")
                    .collapsible(false)
                    .resizable(false)
                    .open(&mut open)
                    .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.set_min_width(460.0);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        egui::Grid::new("help-grid")
                            .num_columns(2)
                            .spacing([18.0, 8.0])
                            .show(ui, |ui| {
                                for (keys, action) in [
                                    (shortcut("N"), "新建空白 JSON"),
                                    (shortcut("O"), "打开文件"),
                                    (shortcut("S"), "保存"),
                                    (shortcut("⇧S"), "另存为"),
                                    (shortcut("Z"), "撤销"),
                                    (shortcut("⇧Z"), "重做"),
                                    (shortcut("F"), "搜索键或值"),
                                    ("F3 / ⇧F3".into(), "下一个 / 上一个匹配"),
                                    (shortcut("V"), "从剪贴板导入查看"),
                                    (shortcut("C"), "复制选中 JSON"),
                                    (shortcut("⇧C"), "复制路径"),
                                    ("↑ ↓ ← →".into(), "移动 / 折叠 / 展开"),
                                    ("Enter / 双击".into(), "折叠容器或行内编辑值"),
                                    ("F2".into(), "行内重命名键"),
                                    ("Delete".into(), "删除节点"),
                                ] {
                                    view::keycap(ui, theme, &keys);
                                    ui.label(action);
                                    ui.end_row();
                                }
                            });
                        ui.add_space(4.0);
                        view::divider(ui, theme);
                        ui.label(
                            egui::RichText::new(
                                "大数组仅渲染视口可见行；超过 32 MB 的文件在修改后保存会重新序列化。",
                            )
                            .color(theme.muted)
                            .size(12.0),
                        );
                    });
                if !open {
                    self.modal = Modal::None;
                }
            }
            Modal::Replace => {
                let mut open = true;
                let mut format_req = false;
                let mut apply_req = false;
                egui::Window::new("替换为 JSON")
                    .collapsible(false)
                    .open(&mut open)
                    .resizable(true)
                    .default_size(Vec2::new(560.0, 400.0))
                    .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.horizontal(|ui| {
                            ui.label("用一个有效 JSON 值替换当前节点（键名保留）。");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ghost_button(ui, theme, "格式化").clicked() {
                                    format_req = true;
                                }
                            });
                        });
                        let mut layouter =
                            |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                                let job = view::highlight_json_layout(
                                    buf.as_str(),
                                    theme,
                                    FontId::monospace(13.0),
                                    wrap_width,
                                );
                                ui.fonts_mut(|f| f.layout_job(job))
                            };
                        egui::ScrollArea::vertical()
                            .max_height(260.0)
                            .show(ui, |ui| {
                                ui.add(
                                    TextEdit::multiline(&mut self.replace_text)
                                        .font(FontId::monospace(13.0))
                                        .code_editor()
                                        .desired_rows(12)
                                        .desired_width(f32::INFINITY)
                                        .margin(egui::Margin::same(10))
                                        .layouter(&mut layouter),
                                );
                            });
                        if let Some(err) = &self.replace_error {
                            ui.label(egui::RichText::new(err).color(theme.danger).size(12.0));
                        }
                        ui.horizontal(|ui| {
                            if primary_button(ui, theme, "替换").clicked() {
                                apply_req = true;
                            }
                            if outline_button(ui, theme, "取消").clicked() {
                                self.modal = Modal::None;
                            }
                        });
                    });
                if format_req {
                    match parser::parse_one(self.replace_text.as_bytes(), None) {
                        Ok(parsed) => {
                            self.replace_text = parsed.doc.to_pretty_string(parsed.doc.root);
                            self.replace_error = None;
                        }
                        Err(err) => {
                            self.replace_error = Some(err.display());
                        }
                    }
                }
                if apply_req {
                    self.replace_selected();
                }
                if !open {
                    self.modal = Modal::None;
                }
            }
        }
    }

    fn json_string_modal(&mut self, ctx: &Context) {
        let Modal::JsonString(editor) = &mut self.modal else {
            return;
        };
        let theme = self.theme;
        let title = match editor.mode {
            JsonStringMode::Serialize => "序列化为 JSON 字符串",
            JsonStringMode::EditContents => "编辑字符串中的 JSON",
        };
        let response = egui::Modal::new(Id::new("json-string-editor")).show(ctx, |ui| {
            ui.set_width(580.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.heading(title);
            ui.label(
                egui::RichText::new("写回时会将 JSON 压缩为单行，存入原节点的字符串值。")
                    .color(theme.muted),
            );
            ui.horizontal(|ui| {
                for (label, pretty) in [("格式化", true), ("压缩", false)] {
                    if ghost_button(ui, theme, label).clicked() {
                        match format_json_string_contents(&editor.text, pretty) {
                            Ok(text) => {
                                editor.text = text;
                                editor.error = None;
                            }
                            Err(error) => editor.error = Some(error),
                        }
                    }
                }
            });

            let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                let job = view::highlight_json_layout(
                    buf.as_str(),
                    theme,
                    FontId::monospace(13.0),
                    wrap_width,
                );
                ui.fonts_mut(|f| f.layout_job(job))
            };
            let edit = egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.50)
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(&mut editor.text)
                            .id_salt("embedded-json")
                            .code_editor()
                            .desired_rows(12)
                            .desired_width(f32::INFINITY)
                            .margin(egui::Margin::same(10))
                            .layouter(&mut layouter),
                    )
                })
                .inner;
            if std::mem::take(&mut editor.focus) {
                edit.request_focus();
            }
            if edit.changed() {
                editor.error = None;
            }
            if let Some(error) = &editor.error {
                ui.label(egui::RichText::new(error).color(theme.danger));
            }

            ui.horizontal(|ui| {
                if primary_button(ui, theme, "写回字符串")
                    .on_hover_text(shortcut("↵"))
                    .clicked()
                    || (edit.has_focus()
                        && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)))
                {
                    Some(JsonStringAction::Apply)
                } else if outline_button(ui, theme, "复制转义结果")
                    .on_hover_text("复制带引号和转义的 JSON 字符串")
                    .clicked()
                {
                    Some(JsonStringAction::Copy)
                } else if ghost_button(ui, theme, "取消").clicked() {
                    Some(JsonStringAction::Cancel)
                } else {
                    None
                }
            })
            .inner
        });
        if let Some(action) = response.inner {
            self.finish_json_string_editor(action);
        }
    }

    fn json_string_menu(&mut self, ui: &mut egui::Ui, target: NodeId) {
        ui.menu_button("JSON 字符串", |ui| {
            if let Some(mode) = self.json_string_actions(ui, target) {
                ui.close();
                self.open_json_string_editor(target, mode);
            }
        });
    }

    fn json_string_actions(&self, ui: &mut egui::Ui, target: NodeId) -> Option<JsonStringMode> {
        let node = self.doc.as_ref()?.node(target)?;
        if node.kind() == Kind::String && ui.button("编辑字符串中的 JSON…").clicked() {
            return Some(JsonStringMode::EditContents);
        }
        ui.button("序列化为字符串…")
            .clicked()
            .then_some(JsonStringMode::Serialize)
    }

    fn confirm_discard(&mut self) {
        let after = match std::mem::replace(&mut self.modal, Modal::None) {
            Modal::Discard(after) => after,
            other => {
                self.modal = other;
                return;
            }
        };
        self.dirty = false;
        self.undo.clear();
        self.redo.clear();
        match after {
            After::OpenDialog => self.open_dialog(),
            After::OpenPath(path) => self.start_load(path),
            After::Paste => self.paste_from_clipboard(),
            After::NewEmpty => self.load_new_empty(),
            After::LoadSample => self.load_sample(),
            After::Quit => {
                self.allow_close = true;
                self.pending_close = true;
            }
        }
    }

    fn context_menu(&mut self, ctx: &Context) {
        let Some((id, pos)) = self.menu else {
            return;
        };
        let (is_container, is_obj_child) = self
            .doc
            .as_ref()
            .and_then(|d| {
                let n = d.node(id)?;
                let obj_child = d
                    .parent_of(id)
                    .and_then(|p| d.node(p))
                    .is_some_and(|p| p.kind() == Kind::Object);
                Some((n.kind().is_container(), obj_child))
            })
            .unwrap_or((false, false));

        let mut close = false;
        let area = egui::Area::new(Id::new("node-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(172.0);
                    if !is_container && ui.button("编辑值").clicked() {
                        self.selected = Some(id);
                        self.start_inline_edit(id, InlineField::Value);
                        close = true;
                    }
                    if is_obj_child && ui.button("重命名键").clicked() {
                        self.selected = Some(id);
                        self.start_inline_edit(id, InlineField::Key);
                        close = true;
                    }
                    if is_container && ui.button("添加子节点").clicked() {
                        self.selected = Some(id);
                        self.add_child();
                        close = true;
                    }
                    if ui.button("替换为 JSON…").clicked() {
                        self.selected = Some(id);
                        self.open_replace(id);
                        close = true;
                    }
                    if let Some(mode) = self.json_string_actions(ui, id) {
                        self.open_json_string_editor(id, mode);
                        close = true;
                        ctx.request_repaint();
                    }
                    if ui.button("克隆节点").clicked() {
                        self.selected = Some(id);
                        self.duplicate_selected();
                        close = true;
                    }
                    ui.separator();
                    if ui.button("复制路径").clicked() {
                        self.selected = Some(id);
                        self.copy_path(false);
                        close = true;
                    }
                    if ui.button("复制 JSON").clicked() {
                        self.selected = Some(id);
                        self.copy_selection_json(false);
                        close = true;
                    }
                    if ui.button("导出子树").clicked() {
                        self.selected = Some(id);
                        self.export_selection();
                        close = true;
                    }
                    ui.separator();
                    if ui
                        .button(egui::RichText::new("删除").color(self.theme.danger))
                        .clicked()
                    {
                        self.selected = Some(id);
                        self.delete_selected();
                        close = true;
                    }
                });
            });
        let clicked_outside = ctx.input(|i| i.pointer.any_click())
            && !area
                .response
                .rect
                .contains(ctx.input(|i| i.pointer.interact_pos().unwrap_or(Pos2::ZERO)));
        if close || clicked_outside || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.menu = None;
        }
    }
}

fn editable_json(doc: &Document, target: NodeId, pretty: bool) -> Option<String> {
    if doc.subtree_at_least(target, MAX_CODE_NODES) >= MAX_CODE_NODES {
        return None;
    }
    doc.to_bounded_json(target, pretty, MAX_CODE_BYTES)
}

fn format_json_string_contents(text: &str, pretty: bool) -> Result<String, String> {
    if text.len() > MAX_CODE_BYTES {
        return Err(format!(
            "内容超过 {}，无法在此编辑",
            fmt_bytes(MAX_CODE_BYTES as u64)
        ));
    }
    let doc = parser::parse_one(text.as_bytes(), None)
        .map_err(|err| format!("{}（第 {} 行，第 {} 列）", err.message, err.line, err.column))?
        .doc;
    editable_json(&doc, doc.root, pretty).ok_or_else(|| "结果超过 JSON 字符串编辑器的大小限制".into())
}

fn outline_button(ui: &mut egui::Ui, theme: Theme, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).color(theme.accent))
            .fill(theme.card)
            .stroke(Stroke::new(1.0, theme.line))
            .corner_radius(6)
            .min_size(Vec2::new(0.0, 28.0)),
    )
}

fn primary_button(ui: &mut egui::Ui, theme: Theme, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).color(theme.on_accent).strong())
            .fill(theme.accent)
            .stroke(Stroke::NONE)
            .corner_radius(6)
            .min_size(Vec2::new(0.0, 28.0)),
    )
}

fn danger_button(ui: &mut egui::Ui, theme: Theme, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).color(theme.danger).strong())
            .fill(theme.danger_soft)
            .stroke(Stroke::new(1.0, theme.danger.gamma_multiply(0.5)))
            .corner_radius(6)
            .min_size(Vec2::new(0.0, 28.0)),
    )
}

fn ghost_button(ui: &mut egui::Ui, theme: Theme, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).color(theme.text))
            .frame_when_inactive(false)
            .corner_radius(6)
            .min_size(Vec2::new(0.0, 28.0)),
    )
}

fn field<'a>(theme: Theme, text: &'a mut String, width: f32, hint: &str) -> TextEdit<'a> {
    TextEdit::singleline(text)
        .desired_width(width)
        .hint_text(hint)
        .font(egui::TextStyle::Monospace)
        .background_color(theme.field)
        .text_color(theme.text)
        .margin(egui::Margin::symmetric(8, 6))
}

fn hairline(ui: &mut egui::Ui, theme: Theme) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(1.0, 16.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme.line);
    ui.add_space(4.0);
}

fn chevron_x(rect: Rect, depth: u32) -> f32 {
    let indent = (depth as f32 * INDENT).min((rect.width() - GUTTER - TYPE_COL - 110.0).max(0.0));
    rect.left() + GUTTER + 12.0 + indent
}

fn paint_row(
    painter: &egui::Painter,
    doc: &Document,
    loc: crate::model::Located,
    rect: Rect,
    theme: Theme,
    font: &FontId,
    editing: Option<InlineField>,
) -> (Rect, Rect) {
    let Some(node) = doc.node(loc.id) else {
        return (Rect::NOTHING, Rect::NOTHING);
    };
    let cy = rect.center().y;
    let branch_x = chevron_x(rect, loc.depth);
    let right = rect.right() - TYPE_COL;
    let cell_right = right - 10.0;
    let cell = painter.with_clip_rect(Rect::from_min_max(
        Pos2::new(rect.left() + GUTTER, rect.top()),
        Pos2::new(cell_right, rect.bottom()),
    ));
    let mut guide_x = chevron_x(rect, 0);
    while guide_x + 0.5 < branch_x {
        cell.vline(guide_x, rect.y_range(), Stroke::new(1.0, theme.grid));
        guide_x += INDENT;
    }
    if loc.closing {
        cell.text(
            Pos2::new(branch_x + 12.0, cy),
            Align2::LEFT_CENTER,
            if node.kind() == Kind::Array { "]" } else { "}" },
            font.clone(),
            theme.punct,
        );
        return (Rect::NOTHING, Rect::NOTHING);
    }
    let children = doc.children(loc.id);
    if node.kind().is_container() && !children.is_empty() {
        paint_twistie(&cell, Pos2::new(branch_x, cy), !node.is_collapsed(), theme.muted);
    }
    let mut x = branch_x + 12.0;
    let mut key_rect = Rect::NOTHING;
    let parent_kind = doc
        .parent_of(loc.id)
        .and_then(|p| doc.node(p))
        .map(|p| p.kind());
    if parent_kind == Some(Kind::Array) {
        let label = format!("[{}]", node.child_index);
        let r = cell.text(
            Pos2::new(x, cy),
            Align2::LEFT_CENTER,
            label,
            font.clone(),
            theme.muted,
        );
        x = r.right() + 8.0;
    } else if loc.depth == 0 {
        let label = cell.text(
            Pos2::new(x, cy),
            Align2::LEFT_CENTER,
            "$",
            font.clone(),
            theme.accent,
        );
        x = label.right() + 10.0;
    } else if let Some(key) = doc.key_str(loc.id) {
        let key_w = ((cell_right - x - 14.0) * 0.55).clamp(0.0, 220.0);
        key_rect = Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(key_w, ROW_H));
        if editing == Some(InlineField::Key) {
            x += key_w + 14.0;
        } else {
            x = paint_tree_text(
                &cell,
                Pos2::new(x, cy),
                truncate_preview(key, 48),
                font,
                theme.key,
                key_w,
            ) + 2.0;
            cell.text(
                Pos2::new(x, cy),
                Align2::LEFT_CENTER,
                ":",
                font.clone(),
                theme.punct,
            );
            x += 10.0;
        }
    }

    let val_rect = Rect::from_min_max(
        Pos2::new(x, rect.top()),
        Pos2::new(cell_right.max(x), rect.bottom()),
    );
    if editing != Some(InlineField::Value) {
        let max_chars = ((cell_right - x) / 7.2).ceil().max(4.0) as usize;
        let (value, color) = match node.kind() {
            Kind::Null => ("null".to_string(), theme.keyword),
            Kind::Bool => (
                if node.bool_value() { "true" } else { "false" }.to_string(),
                theme.keyword,
            ),
            Kind::Number => (
                node.value()
                    .map(|v| truncate_preview(doc.str(v), max_chars))
                    .unwrap_or_else(|| "0".into()),
                theme.number,
            ),
            Kind::String => {
                let raw = node.value().map(|v| doc.str(v)).unwrap_or("");
                (
                    format!("\"{}\"", truncate_preview(raw, max_chars.saturating_sub(2))),
                    theme.string,
                )
            }
            Kind::Array | Kind::Object => (
                match (node.kind(), children.is_empty(), node.is_collapsed()) {
                    (Kind::Array, true, _) => "[]",
                    (Kind::Array, false, true) => "[…]",
                    (Kind::Array, false, false) => "[",
                    (_, true, _) => "{}",
                    (_, false, true) => "{…}",
                    (_, false, false) => "{",
                }
                .into(),
                theme.punct,
            ),
        };
        paint_tree_text(
            &cell,
            Pos2::new(x, cy),
            value,
            font,
            color,
            val_rect.width(),
        );
    }

    // Type pill badge on right column
    let kind = node.kind();
    let type_label = kind.label();
    let badge_w = 56.0;
    let badge_rect = Rect::from_center_size(
        Pos2::new(right + badge_w * 0.5, cy),
        Vec2::new(badge_w, 19.0),
    );
    let kind_fg = theme.kind_color(kind);
    painter.rect_filled(badge_rect, 4.0, theme.kind_bg(kind));
    painter.text(
        badge_rect.center(),
        Align2::CENTER_CENTER,
        type_label,
        FontId::monospace(11.0),
        kind_fg,
    );
    if kind.is_container() {
        painter.text(
            Pos2::new(badge_rect.right() + 10.0, cy),
            Align2::LEFT_CENTER,
            fmt_u64(children.len() as u64),
            FontId::monospace(11.0),
            theme.muted,
        );
    }

    (key_rect, val_rect)
}

fn paint_tree_text(
    painter: &egui::Painter,
    center_left: Pos2,
    text: String,
    font: &FontId,
    color: Color32,
    width: f32,
) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(text, font.clone(), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = painter.layout_job(job);
    let rect = Align2::LEFT_CENTER.anchor_size(center_left, galley.size());
    painter.galley(rect.min, galley, color);
    rect.right()
}

fn paint_twistie(painter: &egui::Painter, center: Pos2, expanded: bool, color: Color32) {
    let offsets = if expanded {
        [
            egui::vec2(-3.5, -2.0),
            egui::vec2(0.0, 1.5),
            egui::vec2(3.5, -2.0),
        ]
    } else {
        [
            egui::vec2(-1.5, -3.5),
            egui::vec2(2.0, 0.0),
            egui::vec2(-1.5, 3.5),
        ]
    };
    let [a, b, c] = offsets.map(|offset| center + offset);
    let stroke = Stroke::new(1.35, color);
    painter.line_segment([a, b], stroke);
    painter.line_segment([b, c], stroke);
}

fn thumb_rect(sb: Rect, scroll: u64, max_offset: u64, rows_fit: u64, total: u64) -> Rect {
    let ratio = if total == 0 {
        1.0
    } else {
        (rows_fit as f64 / total as f64).min(1.0) as f32
    };
    let thumb_h = (sb.height() * ratio).max(28.0).min(sb.height());
    let travel = (sb.height() - thumb_h).max(0.0);
    let frac = if max_offset == 0 {
        0.0
    } else {
        (scroll as f64 / max_offset as f64) as f32
    };
    let top = sb.top() + travel * frac.clamp(0.0, 1.0);
    Rect::from_min_max(
        Pos2::new(sb.left() + 2.0, top),
        Pos2::new(sb.right() - 2.0, top + thumb_h),
    )
}

fn hovered_sb(ui: &egui::Ui, sb: Rect) -> bool {
    ui.input(|i| i.pointer.hover_pos().is_some_and(|p| sb.contains(p)))
}

fn paint_drop_overlay(ctx: &Context, theme: Theme) {
    let rect = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::new("drop")));
    painter.rect_filled(rect, 0.0, Color32::from_black_alpha(120));
    let card = Rect::from_center_size(rect.center(), Vec2::new(360.0, 120.0));
    painter.rect(
        card,
        12.0,
        theme.panel,
        Stroke::new(1.5, theme.accent),
        egui::StrokeKind::Inside,
    );
    painter.text(
        card.center(),
        Align2::CENTER_CENTER,
        "松开以打开 JSON / JSONL",
        FontId::proportional(22.0),
        theme.text,
    );
}

fn atomic_write(
    path: &Path,
    write: impl FnOnce(&mut File) -> Result<(), String>,
) -> Result<(), String> {
    let mut tmp = path.to_path_buf();
    let mut name = tmp.file_name().unwrap_or_default().to_os_string();
    name.push(".arbor-tmp");
    tmp.set_file_name(name);
    {
        let mut file = File::create(&tmp).map_err(|e| format!("创建临时文件失败：{e}"))?;
        write(&mut file)?;
        file.sync_all().map_err(|e| format!("写入失败：{e}"))?;
    }
    if std::fs::rename(&tmp, path).is_err() {
        std::fs::copy(&tmp, path).map_err(|e| format!("保存失败：{e}"))?;
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(())
}

fn normalize_paste(mut text: String) -> String {
    let trimmed = text.trim();
    let json = if let Some(rest) = trimmed.strip_prefix("```") {
        let rest = rest.trim_start();
        let rest = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest)
            .trim_start_matches(['\n', '\r']);
        rest.rfind("```").map_or(trimmed, |end| rest[..end].trim())
    } else {
        trimmed
    };
    if json.is_empty() {
        return String::new();
    }
    // Both slices borrow the clipboard buffer. Trim it in place so loading
    // a pasted document does not hold a second full copy of the input.
    let start = json.as_ptr() as usize - text.as_ptr() as usize;
    text.truncate(start + json.len());
    drop(text.drain(..start));
    text
}

fn fmt_ms(d: Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.2} s", ms / 1000.0)
    }
}

fn shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_string_round_trip_preserves_escaping_precision_and_undo() {
        let original = r#"{"payload":{"id":900719925474099312345,"msg":"中文\n\"原值\""},"keep":true}"#;
        let doc = parser::parse_one(original.as_bytes(), None).unwrap().doc;
        let payload = doc.resolve_path("$.payload").unwrap();
        let keep = doc.resolve_path("$.keep").unwrap();
        let mut app = ArborApp::new(Startup::None);
        app.install_in_memory_doc(doc, false, "", ViewMode::Split);
        app.open_json_string_editor(payload, JsonStringMode::Serialize);
        app.finish_json_string_editor(JsonStringAction::Apply);

        let doc = app.doc.as_ref().unwrap();
        assert_eq!(doc.node(payload).unwrap().kind(), Kind::String);
        let first = doc.to_compact_string(doc.root);
        let parsed: serde_json::Value = serde_json::from_str(&first).unwrap();
        assert_eq!(
            parsed["payload"].as_str(),
            Some(r#"{"id":900719925474099312345,"msg":"中文\n\"原值\""}"#)
        );

        app.open_json_string_editor(payload, JsonStringMode::EditContents);
        let Modal::JsonString(editor) = &mut app.modal else {
            panic!("expected the embedded JSON editor");
        };
        assert!(editor.text.contains("\n  \"id\": 900719925474099312345"));
        editor.text = editor.text.replace("原值", "新值");
        app.selected = Some(keep);
        app.finish_json_string_editor(JsonStringAction::Apply);

        let doc = app.doc.as_ref().unwrap();
        let serialized = doc.to_compact_string(doc.root);
        let parsed: serde_json::Value = serde_json::from_str(&serialized).unwrap();
        assert_eq!(
            parsed["payload"].as_str(),
            Some(r#"{"id":900719925474099312345,"msg":"中文\n\"新值\""}"#)
        );
        assert_eq!(parsed["keep"], true);
        app.undo();
        let doc = app.doc.as_ref().unwrap();
        assert_eq!(doc.to_compact_string(doc.root), first);
        app.undo();
        let doc = app.doc.as_ref().unwrap();
        assert_eq!(doc.to_compact_string(doc.root), original);
        app.redo();
        app.redo();
        let doc = app.doc.as_ref().unwrap();
        assert_eq!(doc.to_compact_string(doc.root), serialized);
    }

    #[test]
    fn invalid_embedded_json_stays_in_the_editor_until_corrected_or_canceled() {
        let original = r#"{"payload":"{\"value\":1}"}"#;
        let doc = parser::parse_one(original.as_bytes(), None).unwrap().doc;
        let payload = doc.resolve_path("$.payload").unwrap();
        let mut app = ArborApp::new(Startup::None);
        app.install_in_memory_doc(doc, false, "", ViewMode::Tree);
        app.open_json_string_editor(payload, JsonStringMode::EditContents);
        let Modal::JsonString(editor) = &mut app.modal else {
            panic!("expected the embedded JSON editor");
        };
        editor.text = "{\n  \"value\": }".into();
        app.finish_json_string_editor(JsonStringAction::Apply);
        let Modal::JsonString(editor) = &mut app.modal else {
            panic!("invalid input should keep the editor open");
        };
        assert!(editor.error.as_deref().unwrap().contains("第 2 行"));
        assert_eq!(editor.text, "{\n  \"value\": }");
        assert!(!app.dirty);
        assert!(app.undo.is_empty());
        app.finish_json_string_editor(JsonStringAction::Cancel);
        let doc = app.doc.as_ref().unwrap();
        assert_eq!(doc.to_compact_string(doc.root), original);
    }

    #[test]
    fn data_is_visible_in_all_document_views() {
        let ctx = Context::default();
        theme::install_fonts(&ctx);
        theme::ensure_cjk(&ctx, &mut false);
        let mut app = ArborApp::new(Startup::None);
        let long_key = "a_very_long_property_name_that_should_leave_room_for_the_value";
        let json = format!(r#"{{"{long_key}":true,"materials":[{{"name":"材料"}}],"state":1}}"#);
        let mut doc = parser::parse_one(json.as_bytes(), None).unwrap().doc;
        doc.expand_all();
        let name = doc.resolve_path("$.materials[0].name").unwrap();
        let state = doc.resolve_path("$.state").unwrap();
        app.install_in_memory_doc(doc, false, "", ViewMode::Split);
        app.selected = Some(name);
        app.move_selection(1);
        assert_eq!(app.selected, Some(state));
        app.move_selection(-1);
        assert_eq!(app.selected, Some(name));
        app.scroll_to = None;

        for (theme, system_theme) in [
            (Theme::dark(), egui::Theme::Light),
            (Theme::light(), egui::Theme::Dark),
        ] {
            app.theme = theme;
            app.theme.apply(&ctx);
            for size in [Vec2::new(900.0, 560.0), Vec2::new(1280.0, 800.0)] {
                for mode in [ViewMode::Split, ViewMode::Tree, ViewMode::Code] {
                    app.view_mode = mode;
                    let screen = Rect::from_min_size(Pos2::ZERO, size);
                    let rendered = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(screen),
                            system_theme: Some(system_theme),
                            ..Default::default()
                        },
                        |ctx| app.show_workspace(ctx),
                    );
                    assert_eq!(ctx.style().visuals.dark_mode, theme.dark);
                    let mut tree_value = None;
                    let mut code_line = None;
                    let mut brackets = Vec::new();
                    for clipped in &rendered.shapes {
                        let egui::Shape::Text(text) = &clipped.shape else {
                            continue;
                        };
                        let clip = clipped.clip_rect.intersect(screen);
                        if matches!(text.galley.text(), "{" | "}" | "[" | "]") {
                            let bounds = text.galley.rect.translate(text.pos.to_vec2());
                            if clip.contains_rect(bounds) {
                                brackets.push(text.galley.text());
                            }
                        } else if text.galley.text() == "true" {
                            let bounds = text.galley.rect.translate(text.pos.to_vec2());
                            if clip.contains_rect(bounds) {
                                tree_value = Some(bounds);
                            }
                        } else if text.galley.text().starts_with("{\n")
                            && text.galley.text().contains(long_key)
                            && text.galley.job.wrap.max_width.is_infinite()
                        {
                            let row = text.galley.rows[1].rect().translate(text.pos.to_vec2());
                            let start = Rect::from_min_size(row.min, Vec2::new(40.0, row.height()));
                            if clip.contains_rect(start) {
                                code_line = Some(row);
                            }
                        }
                    }
                    assert_eq!(tree_value.is_some(), mode != ViewMode::Code);
                    assert_eq!(code_line.is_some(), mode != ViewMode::Tree);
                    if mode != ViewMode::Code {
                        assert_eq!(brackets, ["{", "[", "{", "}", "]", "}"]);
                    }
                    if let (Some(tree), Some(code)) = (tree_value, code_line) {
                        assert!(tree.right() < code.left());
                    }
                }
            }
        }
    }

    #[test]
    fn paste_normalization_preserves_json_inside_fences() {
        assert_eq!(
            normalize_paste(" \n {\"msg\":\"成功\"} \t".into()),
            r#"{"msg":"成功"}"#
        );
        assert_eq!(
            normalize_paste(" ```JSON\r\n [1, 2]\r\n``` ".into()),
            "[1, 2]"
        );
        assert_eq!(normalize_paste(" ```json\n[".into()), "```json\n[");
        assert!(normalize_paste(" \t\n".into()).is_empty());
    }
}
