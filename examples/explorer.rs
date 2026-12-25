//! Interactive Statistics Estonia explorer. Run with `cargo run --example explorer`.

#[path = "explorer/jsonstat.rs"]
mod jsonstat;

use std::{
    fs::OpenOptions,
    io::{self, Write},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use crossterm::{
    event::{
        self, Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use juhuvalim::{
    Client, Database, Entry, Folder, Format, Language, Metadata, Query, Table, VariableSelection,
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};

const ACCENT: Color = Color::Cyan;
const HIGHLIGHT: Color = Color::LightYellow;

#[derive(Clone, Copy)]
struct OutputFormat {
    name: &'static str,
    extension: &'static str,
    format: Format,
}

const FORMATS: &[OutputFormat] = &[
    OutputFormat {
        name: "JSON-stat 2",
        extension: "json",
        format: Format::JsonStat2,
    },
    OutputFormat {
        name: "JSON-stat",
        extension: "json",
        format: Format::JsonStat,
    },
    OutputFormat {
        name: "JSON",
        extension: "json",
        format: Format::Json,
    },
    OutputFormat {
        name: "CSV",
        extension: "csv",
        format: Format::Csv,
    },
    OutputFormat {
        name: "CSV 2",
        extension: "csv",
        format: Format::Csv2,
    },
    OutputFormat {
        name: "CSV 3",
        extension: "csv",
        format: Format::Csv3,
    },
    OutputFormat {
        name: "PC-Axis",
        extension: "px",
        format: Format::Px,
    },
    OutputFormat {
        name: "SDMX",
        extension: "xml",
        format: Format::Sdmx,
    },
    OutputFormat {
        name: "Excel",
        extension: "xlsx",
        format: Format::Xlsx,
    },
];

#[derive(Clone)]
enum Node {
    Database(Database),
    Folder(Folder),
    Table(Table, Option<String>),
    Unknown {
        id: String,
        name: String,
        kind: String,
    },
}

impl Node {
    fn label(&self) -> String {
        match self {
            Self::Database(db) => format!("◉  {}  ·  {}", db.name, db.id),
            Self::Folder(folder) => format!("▸  {}  ·  {}", folder.name, folder.id),
            Self::Table(table, detail) => format!(
                "▦  {}  ·  {}{}",
                table.name,
                table.id,
                detail.as_deref().unwrap_or("")
            ),
            Self::Unknown { id, name, kind } => format!("?  {name}  ·  {id} ({kind})"),
        }
    }
}

fn nodes(entries: Vec<Entry>) -> Vec<Node> {
    entries
        .into_iter()
        .map(|entry| match entry {
            Entry::Folder(folder) => Node::Folder(folder),
            Entry::Table(table) => Node::Table(table, None),
            Entry::Unknown { id, name, kind } => Node::Unknown { id, name, kind },
        })
        .collect()
}

struct Browser {
    title: String,
    database: Option<Database>,
    items: Vec<Node>,
    list: ListState,
}

impl Browser {
    fn new(title: String, database: Option<Database>, items: Vec<Node>) -> Self {
        let mut list = ListState::default();
        if !items.is_empty() {
            list.select(Some(0));
        }
        Self {
            title,
            database,
            items,
            list,
        }
    }
}

struct TablePage {
    table: Table,
    metadata: Metadata,
    selected: Vec<Vec<bool>>,
    variables: ListState,
    values: ListState,
    focus_values: bool,
    format: usize,
}

impl TablePage {
    fn new(table: Table, metadata: Metadata) -> Self {
        let selected = metadata
            .variables
            .iter()
            .map(|v| {
                let mut selected = vec![false; v.values.len()];
                if let Some(first) = selected.first_mut() {
                    *first = true;
                }
                selected
            })
            .collect();
        let mut variables = ListState::default();
        if !metadata.variables.is_empty() {
            variables.select(Some(0));
        }
        let mut page = Self {
            table,
            metadata,
            selected,
            variables,
            values: ListState::default(),
            focus_values: false,
            format: 0,
        };
        page.reset_value_cursor();
        page
    }

    fn reset_value_cursor(&mut self) {
        let has_values = self
            .variables
            .selected()
            .and_then(|i| self.selected.get(i))
            .is_some_and(|values| !values.is_empty());
        self.values = ListState::default();
        if has_values {
            self.values.select(Some(0));
        }
    }

    fn query(&self) -> Result<Query, String> {
        build_query(&self.metadata, &self.selected, FORMATS[self.format].format)
    }
}

fn build_query(
    metadata: &Metadata,
    selected: &[Vec<bool>],
    format: Format,
) -> Result<Query, String> {
    if metadata.variables.is_empty() {
        return Err("This table has no variables to query.".into());
    }
    let mut selections = Vec::new();
    for (variable, selected) in metadata.variables.iter().zip(selected) {
        let values: Vec<&str> = variable
            .values
            .iter()
            .zip(selected)
            .filter_map(|(value, selected)| selected.then_some(value.as_str()))
            .collect();
        if values.is_empty() {
            return Err(format!("Select at least one value for {}.", variable.text));
        }
        selections.push(if values.len() == variable.values.len() {
            VariableSelection::all(&variable.code)
        } else {
            VariableSelection::items(&variable.code, values)
        });
    }
    Ok(Query::new(selections, format))
}

struct Output {
    title: String,
    text: String,
    bytes: Option<Vec<u8>>,
    filename: String,
    scroll: u16,
    dataset: Option<jsonstat::Dataset>,
    selected: usize,
    detail_scroll: u16,
}

enum Page {
    Browser(Browser),
    Table(TablePage),
    Output(Output),
}

enum Dialog {
    Search(String),
    Export(String),
}

enum Response {
    Databases(Language, Browser),
    Browser(Browser),
    Table(TablePage),
    Output(Output),
}

type JobResult = Result<Response, String>;

struct App {
    client: Client,
    language: Language,
    pages: Vec<Page>,
    dialog: Option<Dialog>,
    status: String,
    loading: bool,
    tx: Sender<JobResult>,
    rx: Receiver<JobResult>,
    left: Rect,
    right: Rect,
}

impl App {
    fn new(client: Client) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            client,
            language: Language::English,
            pages: Vec::new(),
            dialog: None,
            status: String::new(),
            loading: false,
            tx,
            rx,
            left: Rect::default(),
            right: Rect::default(),
        }
    }

    fn start<F>(&mut self, future: F)
    where
        F: std::future::Future<Output = JobResult> + Send + 'static,
    {
        self.loading = true;
        self.status = "Contacting Statistics Estonia…".into();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(future),
                Err(error) => Err(format!("Could not start async runtime: {error}")),
            };
            let _ = tx.send(result);
        });
    }

    fn databases(&mut self, language: Language) {
        let client = self.client.clone();
        self.start(async move {
            let dbs = client
                .databases(language)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Response::Databases(
                language,
                Browser::new(
                    "Databases".into(),
                    None,
                    dbs.into_iter().map(Node::Database).collect(),
                ),
            ))
        });
    }

    fn receive(&mut self) {
        if let Ok(result) = self.rx.try_recv() {
            self.loading = false;
            match result {
                Ok(response) => {
                    if let Response::Databases(language, _) = &response {
                        self.language = *language;
                        self.pages.clear();
                    }
                    self.pages.push(match response {
                        Response::Databases(_, browser) => Page::Browser(browser),
                        Response::Browser(browser) => Page::Browser(browser),
                        Response::Table(table) => Page::Table(table),
                        Response::Output(output) => Page::Output(output),
                    });
                    self.status = "Ready".into();
                }
                Err(error) => self.status = format!("Error: {error}"),
            }
        }
    }

    fn open(&mut self) {
        let Some(Page::Browser(browser)) = self.pages.last() else {
            return;
        };
        let Some(node) = browser
            .list
            .selected()
            .and_then(|i| browser.items.get(i))
            .cloned()
        else {
            return;
        };
        let database = browser.database.clone();
        match node {
            Node::Database(db) => self.start(async move {
                let entries = db.entries().await.map_err(|e| e.to_string())?;
                Ok(Response::Browser(Browser::new(
                    db.name.clone(),
                    Some(db),
                    nodes(entries),
                )))
            }),
            Node::Folder(folder) => self.start(async move {
                let entries = folder.entries().await.map_err(|e| e.to_string())?;
                Ok(Response::Browser(Browser::new(
                    folder.name.clone(),
                    database,
                    nodes(entries),
                )))
            }),
            Node::Table(table, _) => self.start(async move {
                let metadata = table.metadata().await.map_err(|e| e.to_string())?;
                Ok(Response::Table(TablePage::new(table, metadata)))
            }),
            Node::Unknown { kind, .. } => self.status = format!("Unknown entry type: {kind}"),
        }
    }

    fn search(&mut self, terms: String) {
        let Some(Page::Browser(browser)) = self.pages.last() else {
            return;
        };
        let Some(db) = browser.database.clone() else {
            self.status = "Open a database before searching.".into();
            return;
        };
        if terms.trim().is_empty() {
            self.status = "Enter a search term.".into();
            return;
        }
        self.start(async move {
            let results = db.search(terms.trim()).await.map_err(|e| e.to_string())?;
            let items = results
                .into_iter()
                .map(|result| {
                    let mut details = String::new();
                    if let Some(score) = result.score {
                        details.push_str(&format!("  ·  score {score:.2}"));
                    }
                    if let Some(published) = result.published {
                        details.push_str(&format!("  ·  {published}"));
                    }
                    Node::Table(result.table, Some(details))
                })
                .collect();
            Ok(Response::Browser(Browser::new(
                format!("Search: {terms}"),
                Some(db),
                items,
            )))
        });
    }

    fn config(&mut self) {
        let client = self.client.clone();
        let language = match self.language {
            Language::English => "en",
            Language::Estonian => "et",
        };
        self.start(async move {
            let value = client.config(language).await.map_err(|e| e.to_string())?;
            let text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
            Ok(Response::Output(Output {
                title: format!("API configuration · {language}"),
                text,
                bytes: None,
                filename: String::new(),
                scroll: 0,
                dataset: None,
                selected: 0,
                detail_scroll: 0,
            }))
        });
    }

    fn run_query(&mut self) {
        let Some(Page::Table(page)) = self.pages.last() else {
            return;
        };
        let query = match page.query() {
            Ok(query) => query,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        let table = page.table.clone();
        let format = FORMATS[page.format];
        self.start(async move {
            let bytes = table.query(&query).await.map_err(|e| e.to_string())?;
            let (dataset, text) = if matches!(format.format, Format::JsonStat2) {
                jsonstat_preview(&bytes)
            } else {
                (None, preview(&bytes))
            };
            Ok(Response::Output(Output {
                title: format!("{} · {}", table.name, format.name),
                text,
                bytes: Some(bytes),
                filename: format!("{}.{}", table.id, format.extension),
                scroll: 0,
                dataset,
                selected: 0,
                detail_scroll: 0,
            }))
        });
    }

    fn export(&mut self, path: &str) {
        let Some(Page::Output(output)) = self.pages.last() else {
            return;
        };
        let Some(bytes) = &output.bytes else { return };
        if path.trim().is_empty() {
            self.status = "Enter an export path.".into();
            return;
        }
        let result = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .and_then(|mut file| file.write_all(bytes));
        self.status = match result {
            Ok(()) => format!("Exported {} bytes to {path}", bytes.len()),
            Err(error) => format!("Export failed: {error}"),
        };
    }

    fn key(&mut self, key: KeyEvent) -> bool {
        if key.kind != KeyEventKind::Press {
            return false;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(event::KeyModifiers::CONTROL) {
            return true;
        }
        if let Some(dialog) = &mut self.dialog {
            match key.code {
                KeyCode::Esc => self.dialog = None,
                KeyCode::Enter => {
                    let dialog = self.dialog.take().unwrap();
                    match dialog {
                        Dialog::Search(terms) => self.search(terms),
                        Dialog::Export(path) => self.export(&path),
                    }
                }
                KeyCode::Backspace => {
                    match dialog {
                        Dialog::Search(s) | Dialog::Export(s) => s.pop(),
                    };
                }
                KeyCode::Char(c) if !key.modifiers.contains(event::KeyModifiers::CONTROL) => {
                    match dialog {
                        Dialog::Search(s) | Dialog::Export(s) => s.push(c),
                    };
                }
                _ => {}
            }
            return false;
        }
        if key.code == KeyCode::Char('q') {
            return true;
        }
        if self.loading {
            return false;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => {
                if self.pages.len() > 1 {
                    self.pages.pop();
                    self.status = "Ready".into();
                }
            }
            KeyCode::Char('l') => {
                let language = match self.language {
                    Language::English => Language::Estonian,
                    Language::Estonian => Language::English,
                };
                self.databases(language);
            }
            KeyCode::Char('R') => self.databases(self.language),
            KeyCode::Char('c') => self.config(),
            KeyCode::Char('/') => {
                if matches!(self.pages.last(), Some(Page::Browser(browser)) if browser.database.is_some())
                {
                    self.dialog = Some(Dialog::Search(String::new()));
                } else {
                    self.status = "Open a database before searching.".into();
                }
            }
            KeyCode::Char('e') => {
                if let Some(Page::Output(output)) = self.pages.last()
                    && output.bytes.is_some()
                {
                    self.dialog = Some(Dialog::Export(output.filename.clone()));
                }
            }
            KeyCode::Enter => self.open(),
            KeyCode::Char('r') => self.run_query(),
            KeyCode::Char('f') => {
                if let Some(Page::Table(page)) = self.pages.last_mut() {
                    page.format = (page.format + 1) % FORMATS.len();
                }
            }
            KeyCode::Tab | KeyCode::Left | KeyCode::Right => {
                if let Some(Page::Table(page)) = self.pages.last_mut() {
                    page.focus_values = match key.code {
                        KeyCode::Left => false,
                        KeyCode::Right => true,
                        _ => !page.focus_values,
                    };
                }
            }
            KeyCode::Char(' ') => {
                if let Some(Page::Table(page)) = self.pages.last_mut()
                    && let (Some(variable), Some(value)) =
                        (page.variables.selected(), page.values.selected())
                    && let Some(selected) = page
                        .selected
                        .get_mut(variable)
                        .and_then(|values| values.get_mut(value))
                {
                    *selected = !*selected;
                }
            }
            KeyCode::Char('a') => {
                if let Some(Page::Table(page)) = self.pages.last_mut()
                    && let Some(values) = page
                        .variables
                        .selected()
                        .and_then(|i| page.selected.get_mut(i))
                {
                    let select = values.iter().any(|selected| !selected);
                    values.fill(select);
                }
            }
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                if matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
                    && let Some(Page::Output(output)) = self.pages.last_mut()
                    && let Some(dataset) = &output.dataset
                    && dataset.len() > 0
                {
                    let delta = if key.code == KeyCode::PageUp { -10 } else { 10 };
                    output.detail_scroll =
                        output
                            .detail_scroll
                            .saturating_add_signed(delta)
                            .min(max_scroll(
                                &dataset.detail(output.selected),
                                self.right.width,
                            ));
                    return false;
                }
                let delta = match key.code {
                    KeyCode::Up => -1,
                    KeyCode::Down => 1,
                    KeyCode::PageUp => -10,
                    _ => 10,
                };
                self.move_selection(delta);
            }
            _ => {}
        }
        false
    }

    fn move_selection(&mut self, delta: isize) {
        match self.pages.last_mut() {
            Some(Page::Browser(page)) => move_list(&mut page.list, page.items.len(), delta),
            Some(Page::Table(page)) if page.focus_values => {
                let len = page
                    .variables
                    .selected()
                    .and_then(|i| page.selected.get(i))
                    .map_or(0, Vec::len);
                move_list(&mut page.values, len, delta);
            }
            Some(Page::Table(page)) => {
                let previous = page.variables.selected();
                move_list(&mut page.variables, page.metadata.variables.len(), delta);
                if previous != page.variables.selected() {
                    page.reset_value_cursor();
                }
            }
            Some(Page::Output(output)) => {
                if let Some(dataset) = &output.dataset {
                    if dataset.len() > 0 {
                        output.selected = output
                            .selected
                            .saturating_add_signed(delta)
                            .min(dataset.len() - 1);
                        output.detail_scroll = 0;
                    }
                } else {
                    output.scroll = output
                        .scroll
                        .saturating_add_signed(
                            delta.clamp(i16::MIN as isize, i16::MAX as isize) as i16
                        )
                        .min(max_scroll(&output.text, self.left.width));
                }
            }
            None => {}
        }
    }

    fn mouse(&mut self, mouse: MouseEvent) {
        if self.loading || self.dialog.is_some() {
            return;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                if let Some(Page::Output(output)) = self.pages.last_mut()
                    && let Some(dataset) = &output.dataset
                    && dataset.len() > 0
                    && contains_inner(self.right, mouse.column, mouse.row)
                {
                    let delta = if mouse.kind == MouseEventKind::ScrollUp {
                        -3
                    } else {
                        3
                    };
                    output.detail_scroll =
                        output
                            .detail_scroll
                            .saturating_add_signed(delta)
                            .min(max_scroll(
                                &dataset.detail(output.selected),
                                self.right.width,
                            ));
                    return;
                }
                if let Some(Page::Table(page)) = self.pages.last_mut() {
                    if contains_inner(self.left, mouse.column, mouse.row) {
                        page.focus_values = false;
                    } else if contains_inner(self.right, mouse.column, mouse.row) {
                        page.focus_values = true;
                    } else {
                        return;
                    }
                }
                self.move_selection(if mouse.kind == MouseEventKind::ScrollUp {
                    -3
                } else {
                    3
                });
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let left = contains_inner(self.left, mouse.column, mouse.row);
                let right = contains_inner(self.right, mouse.column, mouse.row);
                match self.pages.last_mut() {
                    Some(Page::Output(output)) if left => {
                        if let Some(dataset) = &output.dataset {
                            let height = self.left.height.saturating_sub(2) as usize;
                            let start = output.selected.saturating_sub(height.saturating_sub(1));
                            let index = start + (mouse.row - self.left.y - 1) as usize;
                            if index < dataset.len() {
                                output.selected = index;
                                output.detail_scroll = 0;
                            }
                        }
                    }
                    Some(Page::Browser(page)) if left => {
                        let index = page.list.offset() + (mouse.row - self.left.y - 1) as usize;
                        if index < page.items.len() {
                            page.list.select(Some(index));
                            self.open();
                        }
                    }
                    Some(Page::Table(page)) if left => {
                        let index =
                            page.variables.offset() + (mouse.row - self.left.y - 1) as usize;
                        if index < page.metadata.variables.len() {
                            page.variables.select(Some(index));
                            page.focus_values = false;
                            page.reset_value_cursor();
                        }
                    }
                    Some(Page::Table(page)) if right => {
                        let index = page.values.offset() + (mouse.row - self.right.y - 1) as usize;
                        if let Some(values) = page
                            .variables
                            .selected()
                            .and_then(|i| page.selected.get_mut(i))
                            && let Some(selected) = values.get_mut(index)
                        {
                            *selected = !*selected;
                            page.values.select(Some(index));
                            page.focus_values = true;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn contains_inner(rect: Rect, x: u16, y: u16) -> bool {
    x > rect.x
        && x < rect.right().saturating_sub(1)
        && y > rect.y
        && y < rect.bottom().saturating_sub(1)
}

fn move_list(state: &mut ListState, len: usize, delta: isize) {
    if len == 0 {
        state.select(None);
        return;
    }
    let current = state.selected().unwrap_or(0);
    state.select(Some(current.saturating_add_signed(delta).min(len - 1)));
}

fn preview(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(text) {
            Ok(json) => serde_json::to_string_pretty(&json).unwrap_or_else(|_| text.to_owned()),
            Err(_) => text.to_owned(),
        },
        Err(_) => format!(
            "Binary response ({} bytes). Press e to export the original bytes.",
            bytes.len()
        ),
    }
}

fn jsonstat_preview(bytes: &[u8]) -> (Option<jsonstat::Dataset>, String) {
    match jsonstat::Dataset::parse(bytes) {
        Ok(dataset) => (Some(dataset), String::new()),
        Err(error) => (
            None,
            format!(
                "Could not display JSON-stat 2: {error}\n\nOriginal response:\n{}",
                preview(bytes)
            ),
        ),
    }
}

fn styled_detail(detail: &str) -> Text<'_> {
    Text::from(
        detail
            .lines()
            .map(|line| {
                if let Some(value) = line.strip_prefix("VALUE   ") {
                    Line::from(vec![
                        Span::styled(
                            "VALUE   ",
                            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            value,
                            Style::default().fg(HIGHLIGHT).add_modifier(Modifier::BOLD),
                        ),
                    ])
                } else if let Some((label, value)) = line.split_once("  ·  ") {
                    Line::from(vec![
                        Span::styled(label, Style::default().fg(ACCENT)),
                        Span::raw("  ·  "),
                        Span::raw(value),
                    ])
                } else {
                    Line::raw(line)
                }
            })
            .collect::<Vec<_>>(),
    )
}

fn max_scroll(text: &str, width: u16) -> u16 {
    let lines = Paragraph::new(text)
        .wrap(Wrap { trim: false })
        .line_count(width.saturating_sub(2).max(1));
    lines.saturating_sub(1).min(u16::MAX as usize) as u16
}

fn block(title: impl Into<Line<'static>>, active: bool) -> Block<'static> {
    Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if active { ACCENT } else { Color::DarkGray }))
}

fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    frame.render_widget(
        Block::default().style(Style::default().bg(Color::Rgb(15, 20, 32)).fg(Color::White)),
        area,
    );
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(3),
            Constraint::Length(1),
        ])
        .split(area);
    let language = match app.language {
        Language::English => "EN",
        Language::Estonian => "ET",
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                " ◈ JUHUVALIM ",
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "  STATISTICS EXPLORER  ",
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("● {language}"), Style::default().fg(HIGHLIGHT)),
        ]))
        .block(block(" Statistics Estonia ", false)),
        rows[0],
    );
    let previous_width = app.left.width;
    app.left = Rect::default();
    app.right = Rect::default();
    match app.pages.last_mut() {
        Some(Page::Browser(page)) => {
            app.left = rows[1];
            let items: Vec<ListItem> = page
                .items
                .iter()
                .map(|item| ListItem::new(item.label()))
                .collect();
            let title = format!(" {} · {} items ", page.title, page.items.len());
            let list = List::new(items)
                .block(block(title, true))
                .highlight_style(
                    Style::default()
                        .bg(Color::Rgb(38, 68, 87))
                        .fg(HIGHLIGHT)
                        .add_modifier(Modifier::BOLD),
                )
                .highlight_symbol("❯ ");
            frame.render_stateful_widget(list, app.left, &mut page.list);
        }
        Some(Page::Table(page)) => {
            let columns = Layout::default()
                .direction(if rows[1].width < 70 {
                    Direction::Vertical
                } else {
                    Direction::Horizontal
                })
                .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
                .split(rows[1]);
            app.left = columns[0];
            app.right = columns[1];
            let variables: Vec<ListItem> = page
                .metadata
                .variables
                .iter()
                .zip(&page.selected)
                .map(|(variable, values)| {
                    ListItem::new(format!(
                        "◈ {}  [{}/{}]",
                        variable.text,
                        values.iter().filter(|v| **v).count(),
                        values.len()
                    ))
                })
                .collect();
            let title = format!(" Variables · {} ", page.metadata.title);
            frame.render_stateful_widget(
                List::new(variables)
                    .block(block(title, !page.focus_values))
                    .highlight_style(Style::default().bg(Color::Rgb(38, 68, 87)).fg(HIGHLIGHT))
                    .highlight_symbol("❯ "),
                app.left,
                &mut page.variables,
            );
            let values: Vec<ListItem> = page
                .variables
                .selected()
                .and_then(|i| page.metadata.variables.get(i).zip(page.selected.get(i)))
                .map(|(variable, selected)| {
                    variable
                        .values
                        .iter()
                        .enumerate()
                        .map(|(i, value)| {
                            let label = variable.value_texts.get(i).unwrap_or(value);
                            ListItem::new(format!(
                                "{} {}  ·  {}",
                                if selected[i] { "☑" } else { "☐" },
                                label,
                                value
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            frame.render_stateful_widget(
                List::new(values)
                    .block(block(" Values · Space to toggle ", page.focus_values))
                    .highlight_style(Style::default().bg(Color::Rgb(38, 68, 87)).fg(HIGHLIGHT))
                    .highlight_symbol("❯ "),
                app.right,
                &mut page.values,
            );
        }
        Some(Page::Output(output)) => {
            if let Some(dataset) = &output.dataset {
                let panels = Layout::default()
                    .direction(if rows[1].width < 85 {
                        Direction::Vertical
                    } else {
                        Direction::Horizontal
                    })
                    .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .split(rows[1]);
                app.left = panels[0];
                app.right = panels[1];
                let height = app.left.height.saturating_sub(2) as usize;
                let start = output.selected.saturating_sub(height.saturating_sub(1));
                let end = start.saturating_add(height).min(dataset.len());
                let items: Vec<ListItem> = (start..end)
                    .map(|index| {
                        ListItem::new(format!("{}  {}", index + 1, dataset.summary(index)))
                    })
                    .collect();
                let mut state = ListState::default();
                if dataset.len() > 0 && height > 0 {
                    state.select(Some(output.selected - start));
                }
                frame.render_stateful_widget(
                    List::new(items)
                        .block(block(
                            format!(" {} · {} observations ", dataset.title, dataset.len()),
                            true,
                        ))
                        .highlight_style(
                            Style::default()
                                .bg(Color::Rgb(38, 68, 87))
                                .fg(HIGHLIGHT)
                                .add_modifier(Modifier::BOLD),
                        )
                        .highlight_symbol("❯ "),
                    app.left,
                    &mut state,
                );
                let detail = if dataset.len() == 0 {
                    "No observations returned.".to_owned()
                } else {
                    dataset.detail(output.selected)
                };
                output.detail_scroll = output
                    .detail_scroll
                    .min(max_scroll(&detail, app.right.width));
                frame.render_widget(
                    Paragraph::new(styled_detail(&detail))
                        .style(Style::default().fg(Color::White))
                        .block(block(
                            format!(
                                " Observation {} / {} ",
                                if dataset.len() == 0 {
                                    0
                                } else {
                                    output.selected + 1
                                },
                                dataset.len()
                            ),
                            true,
                        ))
                        .wrap(Wrap { trim: false })
                        .scroll((output.detail_scroll, 0)),
                    app.right,
                );
            } else {
                app.left = rows[1];
                if previous_width != app.left.width {
                    output.scroll = output.scroll.min(max_scroll(&output.text, app.left.width));
                }
                frame.render_widget(
                    Paragraph::new(output.text.as_str())
                        .block(block(format!(" {} ", output.title), true))
                        .wrap(Wrap { trim: false })
                        .scroll((output.scroll, 0)),
                    rows[1],
                );
            }
        }
        None => frame.render_widget(
            Paragraph::new("Connecting…").block(block(" Welcome ", true)),
            rows[1],
        ),
    }
    let hints = match app.pages.last() {
        Some(Page::Browser(_)) => "↑↓ Navigate  Enter/click Open  / Search  Esc Back",
        Some(Page::Table(page)) => {
            let format = FORMATS[page.format].name;
            // Render separately to include the active format.
            frame.render_widget(
                Paragraph::new(format!(
                    "Tab Focus  ↑↓ Move  Space/click Toggle  a All/none  f Format: {format}  r Run"
                ))
                .style(Style::default().fg(Color::LightBlue))
                .block(block(" Controls ", false)),
                rows[2],
            );
            ""
        }
        Some(Page::Output(output)) if output.dataset.is_some() => {
            "↑↓/click Observation  PgUp/PgDn Detail  Mouse wheel Scroll  e Export  Esc Back"
        }
        Some(Page::Output(output)) if output.bytes.is_some() => {
            "↑↓/PgUp/PgDn Scroll  e Export  Esc Back"
        }
        Some(Page::Output(_)) => "↑↓/PgUp/PgDn Scroll  Esc Back",
        None => "",
    };
    if !hints.is_empty() {
        frame.render_widget(
            Paragraph::new(hints)
                .style(Style::default().fg(Color::LightBlue))
                .block(block(" Controls ", false)),
            rows[2],
        );
    }
    frame.render_widget(
        Paragraph::new(format!(
            " {}  │  l Language  R Reload  c Config  q Quit",
            app.status
        ))
        .style(Style::default().fg(
            if app.status.starts_with("Error") || app.status.starts_with("Export failed") {
                Color::LightRed
            } else {
                Color::Gray
            },
        )),
        rows[3],
    );
    if let Some(dialog) = &app.dialog {
        let (title, value) = match dialog {
            Dialog::Search(value) => (" Search database · Enter to search / Esc to cancel ", value),
            Dialog::Export(value) => (" Export path · existing files are not overwritten ", value),
        };
        let popup = centered(area, 70, 5);
        frame.render_widget(Clear, popup);
        frame.render_widget(
            Paragraph::new(value.as_str())
                .block(block(title.to_owned(), true))
                .wrap(Wrap { trim: false }),
            popup,
        );
    }
}

fn centered(area: Rect, percent: u16, height: u16) -> Rect {
    let height = height.min(area.height);
    let width = (u32::from(area.width) * u32::from(percent) / 100) as u16;
    let width = width.max(1).min(area.width);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            event::DisableMouseCapture,
            LeaveAlternateScreen
        );
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::new()?;
    enable_raw_mode()?;
    let _guard = TerminalGuard;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        event::EnableMouseCapture
    )?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let mut app = App::new(client);
    app.databases(Language::English);
    loop {
        app.receive();
        terminal.draw(|frame| draw(frame, &mut app))?;
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) if app.key(key) => break,
                Event::Mouse(mouse) => app.mouse(mouse),
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use serde_json::json;

    fn metadata() -> Metadata {
        serde_json::from_value(json!({
            "title": "Example",
            "variables": [
                {"code": "area", "text": "Area", "values": ["a", "b"], "valueTexts": ["A", "B"]},
                {"code": "year", "text": "Year", "values": ["2024"], "valueTexts": ["2024"]}
            ]
        }))
        .unwrap()
    }

    fn dataset() -> serde_json::Value {
        json!({
            "class": "dataset", "label": "Population", "source": "Statistics Estonia",
            "updated": "2025-01-01",
            "id": ["area", "year"], "size": [2, 2],
            "dimension": {
                "area": {"label": "Area", "category": {
                    "index": {"b": 1, "a": 0}, "label": {"a": "Tallinn", "b": "Tartu"},
                    "unit": {"a": {"label": "persons"}}
                }},
                "year": {"label": "Year", "category": {
                    "index": ["2023", "2024"], "label": {"2023": "2023", "2024": "2024"}
                }}
            },
            "value": [10, null, 30, 40], "status": {"1": "confidential"}
        })
    }

    #[test]
    fn jsonstat_observations_follow_dimension_order_and_show_metadata() {
        let data = jsonstat::Dataset::parse(&serde_json::to_vec(&dataset()).unwrap()).unwrap();
        assert_eq!(data.len(), 4);
        assert_eq!(data.summary(0), "10  │  Tallinn · 2023");
        assert_eq!(data.summary(2), "30  │  Tartu · 2023");
        assert!(data.detail(1).contains("VALUE   Missing  persons"));
        assert!(data.detail(1).contains("STATUS  confidential"));
        assert!(data.detail(1).contains("Area  ·  Tallinn"));
        assert!(data.detail(1).contains("Year  ·  2024"));
        assert!(data.detail(1).contains("Source  ·  Statistics Estonia"));
    }

    #[test]
    fn jsonstat_handles_sparse_values_and_rejects_bad_indices() {
        let mut json = dataset();
        json["value"] = json!({"2": 5});
        json["status"] = json!(["a", null, "b", null]);
        let data = jsonstat::Dataset::parse(&serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(data.summary(0).starts_with("Missing"));
        assert!(data.detail(2).contains("VALUE   5"));
        assert!(data.detail(2).contains("STATUS  b"));
        json["dimension"]["area"]["category"]["index"] = json!({"a": 0, "b": 0});
        assert!(jsonstat::Dataset::parse(&serde_json::to_vec(&json).unwrap()).is_err());
    }

    #[test]
    fn invalid_jsonstat_shows_an_error_and_the_original_response() {
        let (dataset, text) = jsonstat_preview(br#"{"class":"dataset","value":[42]}"#);
        assert!(dataset.is_none());
        assert!(text.contains("Could not display JSON-stat 2"));
        assert!(text.contains("\"value\""));
        assert!(text.contains("42"));
    }

    #[test]
    fn dataset_navigation_and_resize_show_human_readable_details() {
        let bytes = serde_json::to_vec(&dataset()).unwrap();
        let mut app = App::new(Client::new().unwrap());
        app.pages.push(Page::Output(Output {
            title: "Test".into(),
            text: String::new(),
            bytes: Some(bytes.clone()),
            filename: "data.json".into(),
            scroll: 0,
            dataset: Some(jsonstat::Dataset::parse(&bytes).unwrap()),
            selected: 0,
            detail_scroll: 0,
        }));
        let mut terminal = Terminal::new(TestBackend::new(100, 18)).unwrap();
        app.move_selection(2);
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("Tartu"));
        assert!(rendered.contains("VALUE   30"));
        let Page::Output(output) = app.pages.last().unwrap() else {
            panic!("output expected")
        };
        assert_eq!(output.bytes.as_ref(), Some(&bytes));
        terminal.resize(Rect::new(0, 0, 40, 16)).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        app.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: app.left.x + 1,
            row: app.left.y + 1,
            modifiers: event::KeyModifiers::NONE,
        });
        let Page::Output(output) = app.pages.last().unwrap() else {
            panic!("output expected")
        };
        assert_eq!(output.selected, 0);
    }

    #[test]
    fn query_validates_selections_and_preserves_codes_and_format() {
        let metadata = metadata();
        let query = build_query(&metadata, &[vec![false, true], vec![true]], Format::Csv2).unwrap();
        assert_eq!(
            serde_json::to_value(query).unwrap(),
            json!({
                "query": [
                    {"code": "area", "selection": {"filter": "item", "values": ["b"]}},
                    {"code": "year", "selection": {"filter": "all", "values": ["*"]}}
                ],
                "response": {"format": "csv2"}
            })
        );
        assert!(
            build_query(&metadata, &[vec![false, false], vec![true]], Format::Json)
                .unwrap_err()
                .contains("Area")
        );
    }

    #[test]
    fn export_preserves_bytes_and_never_overwrites() {
        let mut app = App::new(Client::new().unwrap());
        app.pages.push(Page::Output(Output {
            title: "Test".into(),
            text: String::new(),
            bytes: Some(vec![0, 255, 42]),
            filename: String::new(),
            scroll: 0,
            dataset: None,
            selected: 0,
            detail_scroll: 0,
        }));
        let path = std::env::temp_dir().join(format!(
            "juhuvalim-export-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path_str = path.to_str().unwrap();
        app.export(path_str);
        assert_eq!(std::fs::read(&path).unwrap(), [0, 255, 42]);
        app.export(path_str);
        assert!(app.status.starts_with("Export failed:"));
        assert_eq!(std::fs::read(&path).unwrap(), [0, 255, 42]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn rendering_resizes_and_mouse_selects_visible_rows() {
        let mut app = App::new(Client::new().unwrap());
        let items = (0..20)
            .map(|i| Node::Unknown {
                id: i.to_string(),
                name: format!("Item {i}"),
                kind: "x".into(),
            })
            .collect();
        app.pages
            .push(Page::Browser(Browser::new("Test".into(), None, items)));
        let mut terminal = Terminal::new(TestBackend::new(40, 10)).unwrap();
        app.move_selection(10);
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let Page::Browser(browser) = app.pages.last().unwrap() else {
            panic!("browser expected")
        };
        let offset = browser.list.offset();
        assert!(offset > 0);
        app.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: app.left.x + 1,
            row: app.left.y + 1,
            modifiers: event::KeyModifiers::NONE,
        });
        let Page::Browser(browser) = app.pages.last().unwrap() else {
            panic!("browser expected")
        };
        assert_eq!(browser.list.selected(), Some(offset));
        assert!(app.status.contains("Unknown entry type"));
        terminal.resize(Rect::new(0, 0, 10, 4)).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
    }

    #[test]
    fn background_errors_preserve_the_current_language_and_page() {
        let mut app = App::new(Client::new().unwrap());
        app.pages
            .push(Page::Browser(Browser::new("Previous".into(), None, vec![])));
        app.start(async { Err("request failed".into()) });
        let result = app.rx.recv_timeout(Duration::from_secs(2)).unwrap();
        app.tx.send(result).unwrap();
        app.receive();
        assert!(!app.loading);
        assert_eq!(app.language, Language::English);
        assert!(app.status.contains("request failed"));
        let Page::Browser(browser) = app.pages.last().unwrap() else {
            panic!("browser expected")
        };
        assert_eq!(browser.title, "Previous");
    }

    #[test]
    fn scrolling_reaches_the_end_of_wrapped_text() {
        let mut app = App::new(Client::new().unwrap());
        app.left = Rect::new(0, 0, 12, 6);
        let text = "one two three four five six seven eight".to_owned();
        let count = Paragraph::new(text.as_str())
            .wrap(Wrap { trim: false })
            .line_count(10);
        app.pages.push(Page::Output(Output {
            title: "Test".into(),
            text,
            bytes: None,
            filename: String::new(),
            scroll: 0,
            dataset: None,
            selected: 0,
            detail_scroll: 0,
        }));
        app.move_selection(100);
        let Page::Output(output) = app.pages.last().unwrap() else {
            panic!("output expected")
        };
        assert_eq!(usize::from(output.scroll), count - 1);
    }
}
