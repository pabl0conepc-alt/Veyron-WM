use ratatui::prelude::*;
use ratatui::widgets::*;

use crate::app::App;

const RED: Color = Color::Rgb(200, 30, 30);
const DARK_RED: Color = Color::Rgb(120, 15, 15);

pub fn draw(f: &mut Frame, app: &App) {
    let chunks = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Min(5),
        Constraint::Length(1),
    ])
    .split(f.area());

    // Progress bar
    let progress = format!(
        " Step {} / {} ",
        app.current_step + 1,
        app.steps.len()
    );
    let gauge = Gauge::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(DARK_RED))
                .title(" NONIX WELCOME ")
                .title_style(Style::default().fg(RED).bold()),
        )
        .gauge_style(Style::default().fg(RED))
        .label(progress)
        .ratio((app.current_step + 1) as f64 / app.steps.len() as f64);
    f.render_widget(gauge, chunks[0]);

    // Step title and description
    let step = app.current();
    let desc = Paragraph::new(format!("{}\n{}", step.title, step.description))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(DARK_RED)),
        )
        .style(Style::default().fg(Color::White));
    f.render_widget(desc, chunks[1]);

    // Options
    let items: Vec<ListItem> = step
        .options
        .iter()
        .enumerate()
        .map(|(i, opt)| {
            let selected = app.selections[app.current_step].contains(&i);
            let marker = if selected { "[x]" } else { "[ ]" };
            let line = format!("{} {}. {} — {}", marker, i + 1, opt.label, opt.description);
            let style = if selected {
                Style::default().fg(RED).bold()
            } else {
                Style::default().fg(Color::White)
            };
            ListItem::new(line).style(style)
        })
        .collect();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(DARK_RED))
            .title(" Options "),
    );
    f.render_widget(list, chunks[2]);

    // Nav hint
    let hint = Paragraph::new(" ← Back  Enter/→ Next  1-9 Toggle  Esc Quit")
        .style(Style::default().fg(DARK_RED));
    f.render_widget(hint, chunks[3]);
}
