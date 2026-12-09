//! examples/hello on the sandboxed app system: the same UI and the same
//! behaviour, through matte-sdk. Compare the two
//! main.rs: what changed is how the system is reached, not the app.

mod platform;

slint::include_modules!();

use slint::{ComponentHandle, ModelRc, VecModel};
use matte_sdk::{content, player, Event, Tone};

const TITLES: [(&str, &str); 3] = [
    ("Big Buck Bunny", "https://download.blender.org/peach/bigbuckbunny_movies/BigBuckBunny_320x180.mp4"),
    ("Sintel", "https://download.blender.org/durian/trailer/sintel_trailer-480p.mp4"),
    ("Tears of Steel", "https://download.blender.org/demo/movies/ToS/ToS-4k-1920.mov"),
];

fn play(i: usize) {
    let (title, url) = TITLES[i];
    let r = platform::app().play(&player::Play {
        url: url.into(),
        title: title.into(),
        subtitle: Some("Hello".into()),
        ..Default::default()
    });
    if let Err(e) = r {
        eprintln!("hello: can't play {title}: {e}");
    }
}

fn main() {
    // First: the system's APIs, and the platform Slint draws with.
    let app = Box::leak(Box::new(
        matte_sdk::App::connect().expect("started by Matte in its sandbox"),
    ));
    platform::install(app);

    let ui = HelloWindow::new().unwrap();
    let rows: Vec<SettingRow> = TITLES
        .iter()
        .map(|(t, _)| SettingRow { label: (*t).into(), kind: 3, ..Default::default() })
        .collect();
    ui.set_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_note("OK plays · Back leaves".into());

    // Home shows these, under the apps, whether it runs or not.
    let published = app.publish(&content::Publish {
        id: "picks".into(),
        kind: content::Kind::Trending,
        title: Some("Open films".into()),
        items: TITLES
            .iter()
            .enumerate()
            .map(|(i, (t, _))| content::Item {
                id: i.to_string(),
                title: (*t).into(),
                subtitle: Some("Blender Foundation".into()),
                uri: format!("hello://item/{i}"),
                picture: None,
                progress: None,
                featured: None,
            })
            .collect(),
    });
    match published {
        Ok(()) => eprintln!("hello: row published"),
        Err(e) => eprintln!("hello: no row on Home: {e}"),
    }

    // How playback ended, on a thread of its own, back on the UI thread.
    match app.player_events() {
        Ok(events) => {
            std::thread::spawn(move || {
                for e in events {
                    if e.kind == player::EventKind::Ended && e.finished == Some(true) {
                        let _ = slint::invoke_from_event_loop(|| {
                            let _ = platform::app().notify("Watched to the end", Tone::Success, false);
                        });
                    }
                }
            });
        }
        Err(e) => eprintln!("hello: no player events: {e}"),
    }

    let weak = ui.as_weak();
    platform::on_event(move |event| {
        let ui = weak.unwrap();
        match event {
            // Started from its tile (None) or from Home's row.
            Event::Open(Some(uri)) => {
                if let Some(i) = uri
                    .strip_prefix("hello://item/")
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|&i| i < TITLES.len())
                {
                    ui.set_focused_row(i as i32);
                    play(i);
                }
            }
            Event::Action(a) => match a.as_str() {
                "up" => ui.set_focused_row((ui.get_focused_row() - 1).max(0)),
                "down" => ui.set_focused_row((ui.get_focused_row() + 1).min(TITLES.len() as i32 - 1)),
                "ok" => play(ui.get_focused_row() as usize),
                "back" => {
                    let _ = platform::app().request_quit();
                }
                _ => {}
            },
            _ => {}
        }
    });
    ui.run().unwrap();
}
