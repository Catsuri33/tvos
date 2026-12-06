//! A made-up server for headless screenshots and tests
//! (`tvos-jellyfin --headless --script "server-demo ... shot:x.png"`): the
//! steps the SDK hands over (`App::on_script_step`). Never a real server:
//! headless runs make no request (`Jellyfin::ask`).

use crate::api::{Account, Item, PublicUser, Server, User};
use crate::{Jellyfin, Library};
use slint::{Rgb8Pixel, SharedPixelBuffer};

/// Run one of the demo steps; whether `step` is one.
pub fn step(j: &mut Jellyfin, step: &str) -> bool {
    match step {
        // A server found, its users to choose from.
        "server-demo" => {
            j.forget();
            j.session.server = Some(server());
            j.session.user = None;
            j.users = vec![user("Ana", true), user("Leo", false)];
            j.codes = true;
            j.nav.reset();
        }
        // "Use your phone": the code to enter there.
        "code-demo" => {
            j.open_over(crate::Over::Code(crate::Code {
                text: "482913".into(),
                cancelled: Default::default(),
            }));
        }
        // Signed in: films and shows, some with posters, some watched.
        "library-demo" => {
            j.forget();
            j.session.server = Some(server());
            j.session.user = Some(User {
                id: "a1".into(),
                name: "Ana".into(),
                token: "demo".into(),
            });
            let other = Server {
                url: "https://jellyfin.example.com".into(),
                name: "Grandma's".into(),
            };
            j.session.others = vec![Account {
                server: other,
                user: None,
            }];
            j.libraries = [Default::default(), library(films()), library(shows())];
            for (n, i) in j.libraries.iter().flat_map(|l| l.items.iter()).enumerate() {
                if i.has_poster() {
                    j.posters.insert(i.id.clone(), Some(poster(n)));
                    j.poster_order.push_back(i.id.clone());
                }
            }
            j.nav.reset();
        }
        // What a search for "e" found, films and shows together.
        "search-demo" => {
            let found: Vec<Item> = films()
                .into_iter()
                .chain(shows())
                .filter(|i| i.name.contains('e'))
                .take(7)
                .collect();
            j.query = "e".into();
            j.searches += 1;
            j.libraries[crate::SECTION_SEARCH] = library(found);
        }
        // The page in front (a show or a season) has loaded.
        "page-demo" => {
            let Some(p) = j.pages.last_mut() else {
                return true;
            };
            p.loading = false;
            p.children = match p.item.kind {
                crate::api::Kind::Series => seasons(&p.item.id),
                _ => episodes(&p.item.name),
            };
        }
        _ => return false,
    }
    true
}

fn server() -> Server {
    Server {
        url: "http://192.168.1.20:8096".into(),
        name: "Living room".into(),
    }
}

fn user(name: &str, has_password: bool) -> PublicUser {
    PublicUser {
        name: name.into(),
        has_password,
    }
}

fn library(items: Vec<Item>) -> Library {
    Library {
        next: Some(items.len()),
        total: items.len(),
        items,
        loading: false,
        error: None,
    }
}

/// An item as the server would send it.
fn item(json: serde_json::Value) -> Item {
    serde_json::from_value(json).expect("a made-up item")
}

const HOUR: u64 = 36_000_000_000;

fn films() -> Vec<Item> {
    let names = [
        "Arrival",
        "Blade Runner 2049",
        "Coco",
        "Dune",
        "Everything Everywhere All at Once",
        "Fargo",
        "Gravity",
        "Her",
        "Inception",
        "Jaws",
        "Knives Out",
        "Lady Bird",
    ];
    names
        .iter()
        .enumerate()
        .map(|(n, name)| {
            item(serde_json::json!({
                "Id": format!("f{n:03}"),
                "Name": name,
                "Type": "Movie",
                "ProductionYear": 1975 + (n as u32 * 4) % 48,
                "RunTimeTicks": 2 * HOUR,
                "OfficialRating": "PG-13",
                "Overview": "A film from the made-up server, with an overview long enough to wrap over the three lines the page gives it, as real ones do.",
                "ImageTags": if n % 4 == 3 { serde_json::Value::Null } else { serde_json::json!({"Primary": "t"}) },
                "UserData": {
                    "PlaybackPositionTicks": if n == 1 { HOUR } else { 0 },
                    "Played": n == 2,
                },
            }))
        })
        .collect()
}

fn shows() -> Vec<Item> {
    ["Bluey", "Severance", "The Office"]
        .iter()
        .enumerate()
        .map(|(n, name)| {
            item(serde_json::json!({
                "Id": format!("s{n:03}"),
                "Name": name,
                "Type": "Series",
                "ProductionYear": 2018 + n as u32,
                "Overview": "A show from the made-up server.",
                "ImageTags": {"Primary": "t"},
                "UserData": {"UnplayedItemCount": n * 3},
            }))
        })
        .collect()
}

fn seasons(series: &str) -> Vec<Item> {
    (1..=2)
        .map(|n| {
            item(serde_json::json!({
                "Id": format!("{series}{n:02}"),
                "Name": format!("Season {n}"),
                "Type": "Season",
                "IndexNumber": n,
                "UserData": {"Played": n == 1, "UnplayedItemCount": if n == 1 { 0 } else { 8 }},
            }))
        })
        .collect()
}

fn episodes(series: &str) -> Vec<Item> {
    (1..=8)
        .map(|n| {
            item(serde_json::json!({
                "Id": format!("e{n:03}"),
                "Name": format!("Episode {n}"),
                "Type": "Episode",
                "SeriesName": series,
                "IndexNumber": n,
                "ParentIndexNumber": 2,
                "RunTimeTicks": HOUR / 2,
                "UserData": {"Played": n == 1, "PlaybackPositionTicks": if n == 2 { HOUR / 6 } else { 0 }},
            }))
        })
        .collect()
}

/// A poster: a gradient of its own colour.
fn poster(n: usize) -> slint::Image {
    let (w, h) = crate::POSTER;
    let hue = [
        (0x6B, 0x4F, 0xC8),
        (0x1E, 0x7A, 0x50),
        (0xC8, 0x6B, 0x2E),
        (0x2E, 0x6B, 0xC8),
        (0xA8, 0x3A, 0x5A),
    ][n % 5];
    let mut b = SharedPixelBuffer::<Rgb8Pixel>::new(w, h);
    for (i, p) in b.make_mut_slice().iter_mut().enumerate() {
        let y = (i as u32 / w) as f32 / h as f32;
        let k = 1.0 - 0.7 * y;
        *p = Rgb8Pixel {
            r: (hue.0 as f32 * k) as u8,
            g: (hue.1 as f32 * k) as u8,
            b: (hue.2 as f32 * k) as u8,
        };
    }
    slint::Image::from_rgb8(b)
}
