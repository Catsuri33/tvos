use super::*;

fn v(s: &str) -> Version {
    Version::parse(s).unwrap_or_else(|| panic!("{s}"))
}

#[test]
fn parses_and_prints_back() {
    for s in [
        "0.2.0",
        "10.20.30",
        "0.2.0-rc.1",
        "0.2.0-beta.12",
        "0.3.0-nightly.20261213",
        "1.0.0-alpha-1.x",
    ] {
        assert_eq!(v(s).to_string(), s);
    }
    for bad in [
        "", "1", "1.2", "1.2.3.4", "v1.2.3", "01.2.3", "1.02.3", "1.2.3-", "1.2.3-rc..1",
        "1.2.3-rc.01", "1.2.3+build", "1.2.3-rc_1", "latest", "beta", "1.2.-3", " 1.2.3",
    ] {
        assert!(Version::parse(bad).is_none(), "{bad:?} parsed");
    }
}

#[test]
fn semver_precedence_including_the_beta_nightly_rc_trap() {
    // In order, each lower than the next (semver.org's own example first).
    let ordered = [
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-alpha.beta",
        "1.0.0-beta",
        "1.0.0-beta.2",
        "1.0.0-beta.11",
        "1.0.0-rc.1",
        "1.0.0",
        // Text, not meaning: beta < nightly < rc.
        "1.1.0-beta.1",
        "1.1.0-nightly.20260101",
        "1.1.0-nightly.20261213",
        "1.1.0-rc.1",
        "1.1.0-rc.2",
        "1.1.0",
        "1.1.1",
        "1.10.0",
        "2.0.0",
    ];
    for (i, a) in ordered.iter().enumerate() {
        for (j, b) in ordered.iter().enumerate() {
            assert_eq!(v(a).cmp(&v(b)), i.cmp(&j), "{a} vs {b}");
        }
    }
}

#[test]
fn kinds() {
    assert_eq!(v("0.2.0").kind(), Some(Kind::Stable));
    assert_eq!(v("0.2.0-beta.1").kind(), Some(Kind::Beta));
    assert_eq!(v("0.2.0-rc.3").kind(), Some(Kind::Rc));
    assert_eq!(v("0.3.0-nightly.20261213").kind(), Some(Kind::Nightly));
    for odd in [
        "0.2.0-alpha.1",
        "0.2.0-beta",
        "0.2.0-rc.1.2",
        "0.2.0-nightly.2026121",
        "0.2.0-nightly.20261332",
        "0.2.0-nightly.x",
        "0.2.0-dev",
    ] {
        assert_eq!(v(odd).kind(), None, "{odd}");
    }
}

#[test]
fn every_channel_against_every_kind() {
    use Channel::*;
    // (version, stable, beta, nightly)
    let table = [
        ("0.2.0", true, true, true),
        ("0.2.0-beta.1", false, true, true),
        ("0.2.0-rc.1", false, true, true),
        ("0.3.0-nightly.20261213", false, false, true),
        ("0.2.0-alpha.1", false, false, false),
        ("0.2.0-rc", false, false, false),
    ];
    for (s, st, be, ni) in table {
        assert_eq!(Stable.accepts(&v(s)), st, "stable {s}");
        assert_eq!(Beta.accepts(&v(s)), be, "beta {s}");
        assert_eq!(Nightly.accepts(&v(s)), ni, "nightly {s}");
    }
}

#[test]
fn picks_the_highest_version_each_channel_accepts() {
    use Channel::*;
    let tags = [
        "latest",
        "beta",
        "sha256-abc.sig",
        "0.1.0",
        "0.2.0-beta.1",
        "0.2.0-rc.1",
        "0.2.0-rc.2",
        "0.2.0",
        "0.3.0-nightly.20261212",
        "0.3.0-nightly.20261213",
        "0.2.1-rc.1",
    ];
    let pick_from = |c, cur: &str| pick(tags, c, &v(cur), &[]).map(|v| v.to_string());
    // (channel, running, expected)
    let table: &[(Channel, &str, Option<&str>)] = &[
        (Stable, "0.1.0", Some("0.2.0")),
        (Beta, "0.1.0", Some("0.2.1-rc.1")),
        (Nightly, "0.1.0", Some("0.3.0-nightly.20261213")),
        (Stable, "0.2.0", None),
        (Beta, "0.2.0", Some("0.2.1-rc.1")),
        (Nightly, "0.2.0", Some("0.3.0-nightly.20261213")),
        (Nightly, "0.3.0-nightly.20261213", None),
        // The rc of the release that follows sorts above its nightlies.
        (Nightly, "0.3.0-nightly.20261212", Some("0.3.0-nightly.20261213")),
        (Beta, "0.2.0-rc.1", Some("0.2.1-rc.1")),
        (Stable, "0.2.0-rc.1", Some("0.2.0")),
    ];
    for (c, cur, want) in table {
        assert_eq!(pick_from(*c, cur).as_deref(), *want, "{c} from {cur}");
    }
}

#[test]
fn never_a_downgrade_after_switching_channel() {
    // On nightly 0.3.0-nightly.*, then back to stable: nothing until a
    // stable newer than it, 0.3.0.
    let cur = v("0.3.0-nightly.20261213");
    assert_eq!(pick(["0.2.0", "0.2.1"], Channel::Stable, &cur, &[]), None);
    assert_eq!(
        pick(["0.2.0", "0.3.0"], Channel::Stable, &cur, &[]),
        Some(v("0.3.0"))
    );
    // From beta's rc to stable: the release itself is higher.
    let cur = v("0.3.0-rc.1");
    assert_eq!(pick(["0.2.9"], Channel::Stable, &cur, &[]), None);
    assert_eq!(pick(["0.3.0"], Channel::Stable, &cur, &[]), Some(v("0.3.0")));
    // Nothing lower or equal, on any channel.
    for c in Channel::ALL {
        assert_eq!(pick(["0.1.0", "0.3.0-rc.1"], c, &cur, &[]), None);
    }
}

#[test]
fn a_failed_version_is_not_offered_again() {
    let cur = v("0.2.0");
    let failed = [v("0.2.1")];
    assert_eq!(pick(["0.2.1"], Channel::Stable, &cur, &failed), None);
    assert_eq!(
        pick(["0.2.1", "0.2.2"], Channel::Stable, &cur, &failed),
        Some(v("0.2.2"))
    );
}

#[test]
fn channels_by_name_and_in_json() {
    assert_eq!("beta".parse::<Channel>().unwrap(), Channel::Beta);
    assert!("rc".parse::<Channel>().is_err());
    assert_eq!(Channel::default(), Channel::Stable);
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct S {
        c: Channel,
        v: Version,
    }
    let s = S {
        c: Channel::Nightly,
        v: v("0.3.0-nightly.20261213"),
    };
    let j = serde_json::to_string(&s).unwrap();
    assert_eq!(j, r#"{"c":"nightly","v":"0.3.0-nightly.20261213"}"#);
    assert_eq!(serde_json::from_str::<S>(&j).unwrap(), s);
    assert!(serde_json::from_str::<S>(r#"{"c":"rc","v":"0.2.0"}"#).is_err());
}
