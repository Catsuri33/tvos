//! Hello: the smallest app that uses each part of the API
//! (docs/apps/): its own UI with remote actions, the system player, a row
//! on Home and a URI scheme of its own.

slint::include_modules!();

use slint::{ComponentHandle, ModelRc, VecModel};
use matte_app::{Action, Channel, ChannelKind, ContentItem, Event, PlayRequest, Tone};

/// What it offers: a title and where to play it from. Any URL FFmpeg
/// reads: a file in the app's folder, a stream...
const TITLES: [(&str, &str); 3] = [
    ("Big Buck Bunny", "https://download.blender.org/peach/bigbuckbunny_movies/BigBuckBunny_320x180.mp4"),
    ("Sintel", "https://download.blender.org/durian/trailer/sintel_trailer-480p.mp4"),
    ("Tears of Steel", "https://download.blender.org/demo/movies/ToS/ToS-4k-1920.mov"),
];

fn main() {
    // First: connects to the shell and installs the platform Slint draws
    // with.
    let app = matte_app::start().expect("started by the Matte shell");
    let ui = HelloWindow::new().unwrap();
    let rows: Vec<SettingRow> =
        TITLES.iter().map(|(t, _)| SettingRow { label: (*t).into(), kind: 3, ..Default::default() }).collect();
    ui.set_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_note("OK plays · Back leaves".into());

    // Home shows these, under the apps, whether Hello runs or not.
    app.publish(Channel {
        id: "picks".into(),
        kind: ChannelKind::Trending,
        title: "Open films".into(),
        items: TITLES
            .iter()
            .enumerate()
            .map(|(i, (t, _))| ContentItem {
                id: i.to_string(),
                title: (*t).into(),
                subtitle: "Blender Foundation".into(),
                uri: format!("hello://item/{i}"),
                ..Default::default()
            })
            .collect(),
    });

    let weak = ui.as_weak();
    let handle = app.clone();
    let play = move |app: &matte_app::App, i: usize| {
        let (title, url) = TITLES[i];
        app.play(PlayRequest { url: url.into(), title: title.into(), subtitle: "Hello".into(), start_ms: 0, ..Default::default() });
    };
    app.on_event(move |event| {
        let ui = weak.unwrap();
        match event {
            // Started from its tile (None) or from Home's row.
            Event::Open(Some(uri)) => {
                if let Some(i) = uri.strip_prefix("hello://item/").and_then(|n| n.parse::<usize>().ok()).filter(|&i| i < TITLES.len()) {
                    ui.set_focused_row(i as i32);
                    play(&handle, i);
                }
            }
            Event::Action { action, .. } => match action {
                Action::Up | Action::Down => {
                    let d = if action == Action::Up { -1 } else { 1 };
                    if let Some(i) = matte_app::step(ui.get_focused_row() as usize, TITLES.len(), d) {
                        ui.set_focused_row(i as i32);
                    }
                }
                Action::Ok => play(&handle, ui.get_focused_row() as usize),
                Action::Back => handle.close(),
                _ => {}
            },
            Event::PlaybackEnded(r) if r.finished => handle.flash("Watched to the end", Tone::Success),
            _ => {}
        }
    });
    ui.show().unwrap();
    app.run().unwrap();
}
