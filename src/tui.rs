use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use kobo_heptabase::{
    heptabase::{Client, Outcome},
    kobo_sqlite::{database_path, Desktop},
    parse_annotations_json,
    storage::Paths,
    workflow::{catalog, display_text, export_markdown, filtered, CatalogBook},
    Book,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthChar;

struct TerminalGuard;
impl TerminalGuard {
    fn enter() -> Result<Self, String> {
        terminal::enable_raw_mode().map_err(|e| e.to_string())?;
        if let Err(e) = execute!(io::stdout(), EnterAlternateScreen, Hide) {
            let _ = terminal::disable_raw_mode();
            return Err(e.to_string());
        }
        Ok(Self)
    }
}
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            SetAttribute(Attribute::Reset),
            ResetColor,
            Show,
            LeaveAlternateScreen
        );
    }
}

#[derive(PartialEq)]
enum Screen {
    Books,
    Actions,
    SyncPreview,
    Result,
}

struct Completion {
    title: String,
    details: Vec<String>,
    success: bool,
}
struct PendingSync {
    receiver: Receiver<Result<Outcome, String>>,
    apply: bool,
    started: Instant,
}
struct App {
    books: Vec<CatalogBook>,
    query: String,
    searching: bool,
    selected: usize,
    action: usize,
    screen: Screen,
    chosen: Option<CatalogBook>,
    status: String,
    source: String,
    exported: Vec<PathBuf>,
    completion: Option<Completion>,
    prepared: Option<Book>,
    pending: Option<PendingSync>,
    preview: Vec<String>,
}
impl App {
    fn new() -> Self {
        Self {
            books: vec![],
            query: String::new(),
            searching: false,
            selected: 0,
            action: 0,
            screen: Screen::Books,
            chosen: None,
            status: String::new(),
            source: "尚未載入書目".into(),
            exported: vec![],
            completion: None,
            prepared: None,
            pending: None,
            preview: vec![],
        }
    }
    fn visible(&self) -> Vec<usize> {
        filtered(&self.books, &self.query)
    }
    fn move_selection(&mut self, delta: isize) {
        let len = if self.screen == Screen::Books {
            self.visible().len()
        } else {
            2
        };
        let target = if self.screen == Screen::Books {
            &mut self.selected
        } else {
            &mut self.action
        };
        *target = if len == 0 {
            0
        } else {
            (*target as isize + delta).rem_euclid(len as isize) as usize
        };
    }
    fn refresh(&mut self, path: &Path) {
        self.screen = Screen::Books;
        self.chosen = None;
        match Desktop::open(path).and_then(|db| db.books()) {
            Ok(books) => {
                self.books = books;
                self.selected = 0;
                self.source = "來源：Mac Kobo SQLite 本機快照（未驗證雲端最新狀態）".into();
                self.status = format!(
                    "已載入 {} 本有筆記或 highlights 的書；R 重讀資料。",
                    self.books.len()
                );
            }
            Err(e) => {
                self.source = "來源：Mac Kobo SQLite（讀取失敗，請完成同步後重試）".into();
                self.books.clear();
                self.selected = 0;
                self.status = e;
            }
        }
    }
    fn export_local(
        &mut self,
        b: &CatalogBook,
        database: &Path,
        output: &Path,
    ) -> Result<(), String> {
        let book = Desktop::open(database)?.book(&b.id)?;
        self.save_export(b, &book, output, "kobo-desktop-sqlite")
    }
    fn set_catalog(&mut self, value: &Value, snapshot: bool) -> Result<(), String> {
        self.books = catalog(value)?;
        self.selected = 0;
        let fetched = value["fetched_at"].as_str().unwrap_or("時間未知");
        self.source = if snapshot {
            "來源：離線快照（非最新雲端資料）".into()
        } else {
            format!("來源：Kobo 雲端 · 擷取時間 {fetched}")
        };
        self.status = format!(
            "已載入 {} 本；輸入 / 搜尋書名或作者，Enter 選書。",
            self.books.len()
        );
        Ok(())
    }
    fn export(&mut self, b: &CatalogBook, payload: &Value, output: &Path) -> Result<(), String> {
        let book = parse_annotations_json(&payload.to_string(), &b.title)?;
        self.save_export(b, &book, output, "local-json-snapshot")
    }
    fn save_export(
        &mut self,
        b: &CatalogBook,
        book: &kobo_heptabase::Book,
        output: &Path,
        source: &str,
    ) -> Result<(), String> {
        let count: usize = book.chapters.iter().map(|c| c.annotations.len()).sum();
        let read_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs();
        let markdown = format!("{}\n<!-- source={source}; freshness=unverified-local-snapshot; read_at_unix={read_at} -->\n", book.markdown());
        let path = export_markdown(output, b, &markdown)?;
        self.status = format!(
            "已匯出本機快照 {} 筆、{} 個章節：{}",
            count,
            book.chapters.len(),
            path.display()
        );
        self.completion = Some(Completion {
            title: "Markdown 匯出完成".into(),
            details: vec![
                format!(
                    "{} 筆 highlights／筆記，{} 個章節",
                    count,
                    book.chapters.len()
                ),
                "檔案位置：".into(),
                path.display().to_string(),
            ],
            success: true,
        });
        self.screen = Screen::Result;
        self.exported.push(path);
        Ok(())
    }
    fn fail(&mut self, error: String) {
        self.status = "操作未完成；請查看原因後重試。".into();
        self.completion = Some(Completion {
            title: "操作未完成".into(),
            details: vec![error],
            success: false,
        });
        self.screen = Screen::Result;
    }
    fn start_sync(&mut self, app_dir: &Path, program: &Path, book: Book, apply: bool) {
        let Some(chosen) = &self.chosen else {
            return;
        };
        let id = chosen.id.clone();
        let app_dir = app_dir.to_owned();
        let program = program.to_owned();
        self.prepared = Some(book.clone());
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let result = Client { program }.sync(&app_dir, &id, &book, apply, None);
            let _ = sender.send(result);
        });
        self.status = if apply {
            "正在寫入 Heptabase，完成後將重新讀取核對…"
        } else {
            "正在檢查 Heptabase CLI 與同步內容…"
        }
        .into();
        self.pending = Some(PendingSync {
            receiver,
            apply,
            started: Instant::now(),
        });
    }
    fn poll_sync(&mut self) -> bool {
        let result = match self.pending.as_ref().map(|p| p.receiver.try_recv()) {
            Some(Ok(result)) => result,
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                Err("同步工作中斷；請再次預覽確認寫入狀態".into())
            }
            _ => return false,
        };
        let pending = self.pending.take().unwrap();
        match result {
            Err(error) => self.fail(error),
            Ok(outcome) => {
                let mut details = vec![outcome.message];
                if let Some(card) = outcome.card_id {
                    details.push(format!("Heptabase card：{card}"));
                }
                if pending.apply || !outcome.needs_write {
                    details.push("已確認本機 card；雲端同步由 Heptabase App 處理。".into());
                    self.completion = Some(Completion {
                        title: if pending.apply {
                            "Heptabase 寫入完成"
                        } else {
                            "Heptabase 檢查完成"
                        }
                        .into(),
                        details,
                        success: true,
                    });
                    self.prepared = None;
                    self.screen = Screen::Result;
                    self.status = "工作已完成。".into();
                } else {
                    if let Some(book) = &self.prepared {
                        details.push(format!(
                            "{} 筆 highlights／筆記，{} 個章節",
                            book.chapters
                                .iter()
                                .map(|c| c.annotations.len())
                                .sum::<usize>(),
                            book.chapters.len()
                        ));
                    }
                    self.preview = details;
                    self.screen = Screen::SyncPreview;
                    self.status = "預覽完成；按 Y 確認才會寫入。".into();
                }
            }
        }
        true
    }
}

fn clipped(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in display_text(text).chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width {
            break;
        }
        out.push(c);
        used += w;
    }
    out
}
fn wrapped(text: &str, width: usize) -> Vec<String> {
    let width = width.max(2);
    let mut lines = vec![];
    let mut line = String::new();
    let mut used = 0;
    for c in display_text(text).chars() {
        let size = c.width().unwrap_or(0);
        if used + size > width {
            lines.push(std::mem::take(&mut line));
            used = 0;
        }
        line.push(c);
        used += size;
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn line(out: &mut io::Stdout, row: u16, width: u16, text: &str, color: Color) -> io::Result<()> {
    queue!(
        out,
        MoveTo(1, row),
        SetForegroundColor(color),
        Print(clipped(text, width.saturating_sub(2) as usize)),
        ResetColor
    )
}
fn draw(app: &App, output: &Path) -> io::Result<()> {
    let (width, height) = terminal::size()?;
    let mut out = io::stdout();
    queue!(out, MoveTo(0, 0), Clear(ClearType::All))?;
    if width < 40 || height < 18 {
        line(
            &mut out,
            0,
            width,
            "請放大終端機至至少 40 × 18；q 離開。",
            Color::Yellow,
        )?;
        return out.flush();
    }
    line(&mut out, 1, width, "KOBO → HEPTABASE", Color::Cyan)?;
    line(&mut out, 2, width, &app.source, Color::DarkGrey)?;
    if app.screen == Screen::Books {
        line(
            &mut out,
            4,
            width,
            &format!(
                "書目 {} 本   搜尋：{}{}",
                app.books.len(),
                app.query,
                if app.searching { "▏" } else { "" }
            ),
            Color::White,
        )?;
        let visible = app.visible();
        let rows = height.saturating_sub(13) as usize;
        let start = app.selected.saturating_sub(rows.saturating_sub(1));
        if visible.is_empty() {
            line(
                &mut out,
                6,
                width,
                if app.books.is_empty() {
                    "沒有含筆記或 highlights 的書；請同步 Mac Kobo App 後按 R。"
                } else {
                    "沒有符合的書籍；Esc 清除搜尋。"
                },
                Color::Yellow,
            )?;
        }
        for (pos, index) in visible.iter().enumerate().skip(start).take(rows) {
            let b = &app.books[*index];
            let selected = pos == app.selected;
            line(
                &mut out,
                6 + (pos - start) as u16,
                width,
                &format!(
                    "{} {}{}  {}",
                    if selected { "›" } else { " " },
                    b.title,
                    if b.readable { "" } else { " [無可讀資料]" },
                    b.author
                ),
                if selected { Color::Cyan } else { Color::White },
            )?;
        }
    } else if app.screen == Screen::Result {
        if let Some(result) = &app.completion {
            line(
                &mut out,
                4,
                width,
                &result.title,
                if result.success {
                    Color::Green
                } else {
                    Color::Red
                },
            )?;
            let mut row = 6;
            for detail in &result.details {
                for wrapped in wrapped(detail, width.saturating_sub(2) as usize) {
                    if row >= height - 6 {
                        break;
                    }
                    line(&mut out, row, width, &wrapped, Color::White)?;
                    row += 1;
                }
            }
        }
    } else if let Some(book) = &app.chosen {
        line(&mut out, 4, width, &book.title, Color::White)?;
        line(&mut out, 5, width, &book.author, Color::DarkGrey)?;
        if app.screen == Screen::SyncPreview {
            let mut row = 7;
            for detail in &app.preview {
                for wrapped in wrapped(detail, width.saturating_sub(2) as usize) {
                    if row >= height - 6 {
                        break;
                    }
                    line(&mut out, row, width, &wrapped, Color::White)?;
                    row += 1;
                }
            }
        } else {
            for (i, label) in ["匯出 Markdown", "寫入 Heptabase card（先預覽）"]
                .iter()
                .enumerate()
            {
                line(
                    &mut out,
                    7 + i as u16,
                    width,
                    &format!("{} {label}", if app.action == i { "›" } else { " " }),
                    if app.action == i {
                        Color::Cyan
                    } else {
                        Color::White
                    },
                )?;
            }
            line(
                &mut out,
                10,
                width,
                &format!("資料目錄：{}", output.display()),
                Color::DarkGrey,
            )?;
        }
    }
    let status = app
        .pending
        .as_ref()
        .map(|p| format!("{}（{} 秒）", app.status, p.started.elapsed().as_secs()))
        .unwrap_or_else(|| app.status.clone());
    line(&mut out, height - 5, width, &status, Color::Yellow)?;
    line(
        &mut out,
        height - 4,
        width,
        "同步提醒：先在手機 Kobo App 完成同步，再開啟 Mac Kobo App 手動同步。",
        Color::DarkGrey,
    )?;
    line(
        &mut out,
        height - 3,
        width,
        "請確認兩端同步完成後再匯出；工具無法確認手機尚未上傳的劃線。",
        Color::DarkGrey,
    )?;
    line(
        &mut out,
        height - 2,
        width,
        if app.pending.is_some() {
            "CLI 執行中，請等待結果；完成後可離開。"
        } else if app.screen == Screen::Result {
            if app.completion.as_ref().is_some_and(|r| r.success) {
                "Enter 結束  B 繼續選書  q 離開"
            } else {
                "Enter / B 返回書目  q 離開"
            }
        } else if app.screen == Screen::SyncPreview {
            "Y 確認寫入  N / Esc 取消  q 離開"
        } else {
            "↑↓ 選擇  Enter 確認  / 搜尋  Esc 返回  R 重讀  q 離開"
        },
        Color::DarkGrey,
    )?;
    out.flush()
}

fn read_snapshot(path: &Path) -> Result<Value, String> {
    if fs::metadata(path)
        .map_err(|e| format!("無法讀取快照：{e}"))?
        .len()
        > 16 * 1024 * 1024
    {
        return Err("快照超過大小上限".into());
    }
    serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|_| "快照 JSON 格式錯誤".into())
}

pub fn run(settings: &HashMap<String, String>, args: Vec<String>) -> Result<(), String> {
    let paths = Paths::load(settings)?;
    let program = settings
        .get("HEPTABASE_CLI")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("heptabase"));
    let mut output = paths.data;
    let mut snapshot = None;
    let mut options = args.into_iter();
    let mut seen = std::collections::HashSet::new();
    while let Some(key) = options.next() {
        if !seen.insert(key.clone()) {
            return Err(format!("重複選項：{key}"));
        }
        let value = options.next().ok_or_else(|| format!("{key} 缺少值"))?;
        match key.as_str() {
            "--output-dir" => output = PathBuf::from(value),
            "--snapshot" => snapshot = Some(PathBuf::from(value)),
            _ => return Err(format!("未知 TUI 選項：{key}")),
        }
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(
            "TUI 需要互動式終端機；批次模式請使用 import／import-json，或執行 --help".into(),
        );
    }
    let database = database_path(settings)?;
    let mut app = App::new();
    if let Some(dir) = &snapshot {
        match read_snapshot(&dir.join("catalog.json")).and_then(|v| app.set_catalog(&v, true)) {
            Ok(()) => (),
            Err(e) => app.status = e,
        }
    } else {
        app.refresh(&database);
    }
    let terminal = TerminalGuard::enter()?;
    let mut dirty = true;
    loop {
        dirty |= app.poll_sync();
        if dirty || app.pending.is_some() {
            draw(&app, &output).map_err(|e| e.to_string())?;
            dirty = false;
        }
        if !event::poll(Duration::from_millis(120)).map_err(|e| e.to_string())? {
            continue;
        }
        let event = event::read().map_err(|e| e.to_string())?;
        dirty = true;
        let Event::Key(key) = event else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        if app.pending.is_some() {
            continue;
        }
        if app.screen == Screen::Result {
            match key.code {
                KeyCode::Enter if app.completion.as_ref().is_some_and(|r| r.success) => break,
                KeyCode::Enter | KeyCode::Esc | KeyCode::Char('b' | 'B') => {
                    app.screen = Screen::Books;
                    app.chosen = None;
                    app.prepared = None;
                    app.completion = None;
                }
                KeyCode::Char('q') => break,
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                _ => (),
            }
            continue;
        }
        if app.screen == Screen::SyncPreview {
            match key.code {
                KeyCode::Char('y' | 'Y') => {
                    if let Some(book) = app.prepared.clone() {
                        app.start_sync(&paths.app, &program, book, true);
                    }
                }
                KeyCode::Esc | KeyCode::Char('n' | 'N') => {
                    app.screen = Screen::Actions;
                    app.prepared = None;
                    app.status = "已取消；未寫入 Heptabase。".into();
                }
                KeyCode::Char('q') => break,
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                _ => (),
            }
            continue;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            break;
        }
        if key.code == KeyCode::Char('q') && !app.searching {
            break;
        }
        match key.code {
            KeyCode::Up => app.move_selection(-1),
            KeyCode::Down => app.move_selection(1),
            KeyCode::Esc => {
                if app.screen == Screen::Actions {
                    app.screen = Screen::Books;
                } else if app.searching || !app.query.is_empty() {
                    app.searching = false;
                    app.query.clear();
                    app.selected = 0;
                } else {
                    break;
                }
            }
            KeyCode::Char('/') if app.screen == Screen::Books => app.searching = true,
            KeyCode::Char(c) if app.searching => {
                app.query.push(c);
                app.selected = 0;
            }
            KeyCode::Backspace if app.searching => {
                app.query.pop();
                app.selected = 0;
            }
            KeyCode::Char('r' | 'R') => {
                if let Some(dir) = &snapshot {
                    if let Err(e) = read_snapshot(&dir.join("catalog.json"))
                        .and_then(|v| app.set_catalog(&v, true))
                    {
                        app.status = e;
                    }
                } else {
                    app.refresh(&database);
                }
            }
            KeyCode::Enter => {
                if app.screen == Screen::Books {
                    let visible = app.visible();
                    if let Some(index) = visible.get(app.selected) {
                        let b = app.books[*index].clone();
                        if !b.readable {
                            app.status = "此項目沒有可讀取的劃線來源。".into();
                            continue;
                        }
                        app.chosen = Some(b);
                        app.screen = Screen::Actions;
                        app.action = 0;
                        app.searching = false;
                    }
                } else if app.action == 1 {
                    if let Some(chosen) = app.chosen.clone() {
                        let book = if let Some(dir) = &snapshot {
                            read_snapshot(
                                &dir.join("annotations").join(format!("{}.json", chosen.id)),
                            )
                            .and_then(|value| {
                                parse_annotations_json(&value.to_string(), &chosen.title)
                            })
                        } else {
                            Desktop::open(&database).and_then(|db| db.book(&chosen.id))
                        };
                        match book {
                            Ok(book) => app.start_sync(&paths.app, &program, book, false),
                            Err(error) => app.fail(error),
                        }
                    }
                } else if let Some(book) = app.chosen.clone() {
                    if let Some(dir) = &snapshot {
                        if let Err(e) = read_snapshot(
                            &dir.join("annotations").join(format!("{}.json", book.id)),
                        )
                        .and_then(|p| app.export(&book, &p, &output))
                        {
                            app.fail(e);
                        }
                    } else if let Err(e) = app.export_local(&book, &database, &output) {
                        app.fail(e);
                    }
                }
            }
            _ => (),
        }
    }
    drop(terminal);
    for path in app.exported {
        println!("已匯出 {}", path.display());
    }
    if let Some(result) = app.completion {
        if !result.title.starts_with("Markdown") {
            println!("{}", display_text(&result.title));
            for detail in result.details {
                println!("{}", display_text(&detail));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_handles_empty_and_filtered_lists() {
        let mut a = App::new();
        a.move_selection(1);
        assert_eq!(a.selected, 0);
        a.books = vec![CatalogBook {
            id: "id".into(),
            title: "書".into(),
            author: "作者".into(),
            readable: true,
        }];
        a.query = "找不到".into();
        a.move_selection(-1);
        assert_eq!(a.selected, 0);
    }
    #[test]
    fn clips_chinese_by_display_width() {
        assert_eq!(clipped("中文ab", 5), "中文a");
        assert_eq!(clipped("中文", 1), "");
    }
}
