use std::io;

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::execute;
use ratatui::prelude::*;

use crate::steps::Step;
use crate::ui;

pub struct App {
    pub current_step: usize,
    pub steps: Vec<Step>,
    pub running: bool,
    pub selections: Vec<Vec<usize>>,
}

impl App {
    fn new() -> Self {
        let steps = crate::steps::all_steps();
        let selections = steps.iter().map(|s| Vec::new()).collect();
        Self {
            current_step: 0,
            steps,
            running: true,
            selections,
        }
    }

    pub fn current(&self) -> &Step {
        &self.steps[self.current_step]
    }

    async fn handle_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Esc => self.running = false,
            KeyCode::Right | KeyCode::Enter => {
                if self.current_step + 1 < self.steps.len() {
                    self.apply_current().await;
                    self.current_step += 1;
                } else {
                    self.apply_current().await;
                    self.running = false;
                }
            }
            KeyCode::Left => {
                if self.current_step > 0 {
                    self.current_step -= 1;
                }
            }
            KeyCode::Char(c) if c.is_ascii_digit() => {
                let idx = (c as u8 - b'0') as usize;
                if idx > 0 && idx <= self.current().options.len() {
                    let sel = &mut self.selections[self.current_step];
                    let actual = idx - 1;
                    if let Some(pos) = sel.iter().position(|&x| x == actual) {
                        sel.remove(pos);
                    } else {
                        sel.push(actual);
                    }
                }
            }
            _ => {}
        }
    }

    async fn apply_current(&self) {
        let step = &self.steps[self.current_step];
        let selected = &self.selections[self.current_step];
        for &idx in selected {
            if let Some(cmd) = step.options.get(idx).and_then(|o| o.command.as_ref()) {
                let _ = tokio::process::Command::new("sh")
                    .args(["-c", cmd])
                    .status()
                    .await;
            }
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
