use ratatui::prelude::*;
use ratatui::widgets::*;

use crate::app::{App, Tab};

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

    draw_tabs(f, chunks[0], app);
    draw_search(f, chunks[1], app);
    draw_packages(f, chunks[2], app);
    draw_status(f, chunks[3], app);
}

fn draw_tabs(f: &mut Frame, area: Rect, app: &App) {
    let titles = vec!["Search", "Installed", "Updates"];
    let selected = match app.tab {
        Tab::Search => 0,
        Tab::Installed => 1,
        Tab::Updates => 2,
    };

    let tabs = Tabs::new(titles)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(RED))
                .title(" NONIX STORE ")
                .title_style(Style::default().fg(RED).bold()),
        )
        .select(selected)
        .style(Style::default().fg(Color::White))
        .highlight_style(Style::default().fg(RED).bold());

    f.render_widget(tabs, area);
}

fn draw_search(f: &mut Frame, area: Rect, app: &App) {
    let input = Paragraph::new(app.search_query.as_str())
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(DARK_RED))
                .title(" Search "),
        );
    f.render_widget(input, area);
}

fn draw_packages(f: &mut Frame, area: Rect, app: &App) {
    let items: Vec<ListItem> = app
        .packages
        .iter()
        .enumerate()
        .map(|(i, pkg)| {
            let marker = if pkg.installed { "[*]" } else { "[ ]" };
            let line = format!("{marker} {}/{} {} — {}", pkg.repo, pkg.name, pkg.version, pkg.description);

            let style = if i == app.selected {
                Style::default().fg(Color::Black).bg(RED)
            } else if pkg.installed {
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
            .border_style(Style::default().fg(DARK_RED))
            .title(format!(" {} packages ", app.packages.len())),
    );

    f.render_widget(list, area);
}

fn draw_status(f: &mut Frame, area: Rect, app: &App) {
    let status = Paragraph::new(app.status_msg.as_str())
        .style(Style::default().fg(DARK_RED));
    f.render_widget(status, area);
}
