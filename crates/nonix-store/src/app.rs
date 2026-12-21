use std::io;

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::execute;
use ratatui::prelude::*;
use ratatui::widgets::*;

use crate::backend::PackageBackend;
use crate::ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Search,
    Installed,
    Updates,
}

pub struct App {
    pub tab: Tab,
    pub search_query: String,
    pub packages: Vec<PackageInfo>,
    pub selected: usize,
    pub backend: PackageBackend,
    pub running: bool,
    pub status_msg: String,
}

#[derive(Debug, Clone)]
pub struct PackageInfo {
    pub name: String,
    pub version: String,
    pub description: String,
    pub installed: bool,
    pub repo: String,
}

impl App {
    fn new() -> Self {
        Self {
            tab: Tab::Search,
            search_query: String::new(),
            packages: Vec::new(),
            selected: 0,
            backend: PackageBackend::new(),
            running: true,
            status_msg: String::from("Ready. Type to search, Tab to switch, Enter to install/remove."),
        }
    }

    async fn handle_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Esc => self.running = false,
            KeyCode::Tab => {
                self.tab = match self.tab {
                    Tab::Search => Tab::Installed,
                    Tab::Installed => Tab::Updates,
                    Tab::Updates => Tab::Search,
                };
                self.selected = 0;
                self.refresh().await;
            }
            KeyCode::Up => {
                if self.selected > 0 {
                    self.selected -= 1;
                }
            }
            KeyCode::Down => {
                if self.selected + 1 < self.packages.len() {
                    self.selected += 1;
                }
            }
            KeyCode::Enter => {
                if let Some(pkg) = self.packages.get(self.selected) {
                    let name = pkg.name.clone();
                    if pkg.installed {
                        self.status_msg = format!("Removing {name}...");
                        match self.backend.remove(&name).await {
                            Ok(()) => self.status_msg = format!("Removed {name}."),
                            Err(e) => self.status_msg = format!("Error: {e}"),
                        }
                    } else {
                        self.status_msg = format!("Installing {name}...");
                        match self.backend.install(&name).await {
                            Ok(()) => self.status_msg = format!("Installed {name}."),
                            Err(e) => self.status_msg = format!("Error: {e}"),
                        }
                    }
                    self.refresh().await;
                }
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                if self.tab == Tab::Search {
                    self.do_search().await;
                }
            }
            KeyCode::Char(c) => {
                self.search_query.push(c);
                if self.tab == Tab::Search {
                    self.do_search().await;
                }
            }
            _ => {}
        }
    }

    async fn do_search(&mut self) {
        if self.search_query.len() >= 2 {
            match self.backend.search(&self.search_query).await {
                Ok(pkgs) => {
                    self.packages = pkgs;
                    self.selected = 0;
                }
                Err(e) => self.status_msg = format!("Search error: {e}"),
            }
        }
    }

    async fn refresh(&mut self) {
        match self.tab {
            Tab::Search => self.do_search().await,
            Tab::Installed => match self.backend.list_installed().await {
                Ok(pkgs) => {
                    self.packages = pkgs;
                    self.selected = 0;
                }
                Err(e) => self.status_msg = format!("Error: {e}"),
            },
            Tab::Updates => match self.backend.check_updates().await {
                Ok(pkgs) => {
                    self.packages = pkgs;
                    self.selected = 0;
                }
                Err(e) => self.status_msg = format!("Error: {e}"),
            },
        }
    }
}

pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new();

    while app.running {
        terminal.draw(|f| ui::draw(f, &app))?;

        if event::poll(std::time::Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    app.handle_key(key.code).await;
                }
            }
        }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    Ok(())
}
