use super::*;

fn temp(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("matte-backup-{what}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A data partition with settings, a Wi-Fi network, a VPN and an app.
fn data(what: &str) -> PathBuf {
    let d = temp(what);
    std::fs::write(d.join("settings.toml"), "reduce_motion = true\n").unwrap();
    std::fs::create_dir_all(d.join("iwd")).unwrap();
    std::fs::write(d.join("iwd/Home.psk"), "[Security]\nPassphrase=secret\n").unwrap();
    std::fs::create_dir_all(d.join("wireguard")).unwrap();
    std::fs::write(d.join("wireguard/abcd1234.conf"), "PrivateKey = k\n").unwrap();
    std::fs::create_dir_all(d.join("appd/apps/x")).unwrap();
    d
}

fn exported(data: &Path, cats: &[Category], pass: Option<&str>) -> (Vec<u8>, Manifest) {
    let mut out = Vec::new();
    let m = export(data, cats, pass, 1_700_000_000, &mut out).unwrap();
    (out, m)
}

#[test]
fn round_trip_plain() {
    let from = data("plain-from");
    let (bytes, m) = exported(&from, &Category::ALL, None);
    assert!(!is_encrypted(&bytes));
    assert_eq!(m.categories, Category::ALL);
    let b = open_bytes(&bytes, None).unwrap();
    assert_eq!(b.manifest, m);

    let to = temp("plain-to");
    std::fs::create_dir_all(to.join("iwd")).unwrap();
    std::fs::write(to.join("iwd/Old.psk"), "x").unwrap();
    stage(&b, &to, &Category::ALL).unwrap();
    // Nothing moves until init does it.
    assert!(to.join("iwd/Old.psk").exists());
    assert_eq!(apply_staged(&to), Category::ALL);
    assert_eq!(
        std::fs::read_to_string(to.join("settings.toml")).unwrap(),
        "reduce_motion = true\n"
    );
    assert!(to.join("iwd/Home.psk").exists());
    assert!(
        !to.join("iwd/Old.psk").exists(),
        "the networks are the backup's"
    );
    assert!(to.join("wireguard/abcd1234.conf").exists());
    assert!(!to.join(STAGED).exists());
}

#[test]
fn round_trip_encrypted() {
    let from = data("enc-from");
    let (bytes, m) = exported(&from, &Category::ALL, Some("correct horse"));
    assert!(is_encrypted(&bytes) && m.encrypted);
    assert!(
        !bytes.windows(6).any(|w| w == b"secret"),
        "nothing readable without the passphrase"
    );
    assert!(matches!(
        open_bytes(&bytes, None),
        Err(Error::NeedsPassphrase)
    ));
    assert!(matches!(
        open_bytes(&bytes, Some("wrong")),
        Err(Error::WrongPassphrase)
    ));
    let b = open_bytes(&bytes, Some("correct horse")).unwrap();
    assert_eq!(b.manifest.categories, Category::ALL);
}

#[test]
fn only_the_chosen_categories() {
    let from = data("some-from");
    let (bytes, m) = exported(&from, &[Category::Settings, Category::Wifi], None);
    assert_eq!(m.categories, [Category::Settings, Category::Wifi]);
    assert!(!bytes.is_empty());
    let b = open_bytes(&bytes, None).unwrap();

    // Restored: only Wi-Fi, though Settings is in it too.
    let to = temp("some-to");
    std::fs::write(to.join("settings.toml"), "mine").unwrap();
    stage(&b, &to, &[Category::Wifi, Category::Vpn]).unwrap();
    assert_eq!(apply_staged(&to), [Category::Wifi]);
    assert_eq!(
        std::fs::read_to_string(to.join("settings.toml")).unwrap(),
        "mine"
    );
    assert!(to.join("iwd/Home.psk").exists());
    assert!(!to.join("wireguard").exists());
}

#[test]
fn categories_with_nothing_are_left_out() {
    let from = temp("empty-from");
    std::fs::write(from.join("settings.toml"), "").unwrap();
    let (_, m) = exported(&from, &Category::ALL, None);
    assert_eq!(m.categories, [Category::Settings]);
}

#[test]
fn newer_formats_and_junk_are_refused() {
    assert!(matches!(open_bytes(b"hello", None), Err(Error::Invalid(_))));
    let from = data("new-from");
    let (bytes, _) = exported(&from, &[Category::Settings], None);
    // The manifest says format 2.
    let mut archive = Vec::new();
    flate2::read::GzDecoder::new(&bytes[..])
        .read_to_end(&mut archive)
        .unwrap();
    let text = toml::to_string(&Manifest {
        format: FORMAT + 1,
        version: "9".into(),
        created: 0,
        categories: vec![],
        encrypted: false,
    })
    .unwrap();
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut t = tar::Builder::new(gz);
    let mut h = tar::Header::new_gnu();
    h.set_size(text.len() as u64);
    h.set_mode(0o600);
    h.set_cksum();
    t.append_data(&mut h, "manifest.toml", text.as_bytes())
        .unwrap();
    let newer = t.into_inner().unwrap().finish().unwrap();
    assert!(matches!(open_bytes(&newer, None), Err(Error::TooNew(2))));
}

#[test]
fn an_unfinished_restore_is_dropped() {
    let to = temp("unfinished");
    std::fs::create_dir_all(to.join(STAGED).join("data/iwd")).unwrap();
    std::fs::write(to.join(STAGED).join("data/iwd/X.psk"), "x").unwrap();
    assert!(apply_staged(&to).is_empty());
    assert!(!to.join(STAGED).exists() && !to.join("iwd").exists());
}
