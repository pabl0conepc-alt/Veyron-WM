use std::io;

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::execute;
use ratatui::prelude::*;
use ratatui::widgets::*;

use crate::detect::HardwareDevice;

const RED: Color = Color::Rgb(200, 30, 30);
const DARK_RED: Color = Color::Rgb(120, 15, 15);

pub async fn interactive(devices: &[HardwareDevice]) -> Result<(), Box<dyn std::error::Error>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut selected: usize = 0;
    let mut toggled: Vec<bool> = devices.iter().map(|d| !d.installed && d.install_command.is_some()).collect();
    let mut status = String::from("Space to toggle, Enter to install selected, Esc to quit.");
    let mut running = true;

    while running {
        terminal.draw(|f| {
            let chunks = Layout::vertical([
                Constraint::Length(3),
                Constraint::Min(5),
                Constraint::Length(1),
            ])
            .split(f.area());

            let title = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(RED))
                .title(" NONIX DRIVERS ")
                .title_style(Style::default().fg(RED).bold());
            let header = Paragraph::new("Detected hardware — select drivers to install")
                .block(title);
            f.render_widget(header, chunks[0]);

            let items: Vec<ListItem> = devices
                .iter()
                .enumerate()
                .map(|(i, dev)| {
                    let check = if dev.installed {
                        "[OK]"
                    } else if toggled[i] {
                        "[>>]"
                    } else {
                        "[  ]"
                    };

                    let line = format!(
                        "{check} [{cat}] {name} — {driver}",
                        cat = dev.category,
                        name = dev.name,
                        driver = dev.driver,
                    );

                    let style = if i == selected {
                        Style::default().fg(Color::Black).bg(RED)
                    } else if dev.installed {
                        Style::default().fg(Color::Green)
                    } else {
                        Style::default().fg(Color::White)
                    };

                    ListItem::new(line).style(style)
                })
                .collect();

            let list = List::new(items).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(DARK_RED)),
            );
            f.render_widget(list, chunks[1]);

            let bar = Paragraph::new(status.as_str())
                .style(Style::default().fg(DARK_RED));
            f.render_widget(bar, chunks[2]);
        })?;

        if event::poll(std::time::Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                match key.code {
                    KeyCode::Esc => running = false,
                    KeyCode::Up if selected > 0 => selected -= 1,
                    KeyCode::Down if selected + 1 < devices.len() => selected += 1,
                    KeyCode::Char(' ') => {
                        if !devices[selected].installed && devices[selected].install_command.is_some() {
                            toggled[selected] = !toggled[selected];
                        }
                    }
                    KeyCode::Enter => {
                        for (i, dev) in devices.iter().enumerate() {
                            if toggled[i] {
                                if let Some(cmd) = &dev.install_command {
                                    status = format!("Installing {}...", dev.driver);
                                    let _ = tokio::process::Command::new("sh")
                                        .args(["-c", cmd])
                                        .status()
                                        .await;
                                }
                            }
                        }
                        status = "Done. Press Esc to exit.".into();
                    }
                    _ => {}
                }
            }
        }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    Ok(())
}
