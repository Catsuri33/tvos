//! appd end to end, unprivileged (no crun, no fs-verity, no chown): the
//! Varlink API, installs through the unpack worker and mkfs.erofs, updates,
//! rollback, removal. Launching needs root and the box (tests/apps).

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;
use matte_api::appd::*;
use matte_api::rpc::{self, CallError, Reply};
use matte_api::{Connection, Empty};
use matte_app_trust::sign::KeyPair;
use matte_appstore::pack::{self, Signature};

const ID: &str = "com.example.player";

fn mkfs() -> Option<PathBuf> {
    let p = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../output/qemu/host/bin/mkfs.erofs"
    ));
    p.exists().then_some(p)
}

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn manifest(version: &str) -> Vec<u8> {
    format!(
        r#"{{"schemaVersion":1,"id":"{ID}","version":"{version}","name":"Player","entrypoint":["/app/bin/player"],
        "arch":"x86_64","min_api":{{"ui":1}},"permissions":["network"],"limits":{{"memory_mib":64,"pids":16}}}}"#
    )
    .into_bytes()
}

fn publish(dir: &Path, key: &KeyPair, version: &str) -> String {
    let src = dir.join(format!("src-{version}"));
    std::fs::create_dir_all(src.join("app/bin")).unwrap();
    std::fs::write(src.join("app/bin/player"), format!("v{version}")).unwrap();
    let payload = pack::zstd(&pack::tar_dir(&src).unwrap());
    let layout = dir.join(format!("oci-{version}"));
    pack::artifact(
        &layout,
        version,
        &manifest(version),
        &payload,
        "r",
        Signature::Referrer(key),
    )
    .unwrap();
    format!("oci:{}:{version}", layout.display())
}

fn call<R: serde::de::DeserializeOwned>(
    sock: &Path,
    method: &str,
    p: impl serde::Serialize,
) -> Result<R, CallError> {
    let mut c = Connection::connect(sock).unwrap();
    rpc::call::<_, R>(&mut c, method, &p, &[]).map(|r| r.parameters)
}

fn remote(e: CallError) -> String {
    match e {
        CallError::Remote(f) => f.error,
        e => panic!("{e}"),
    }
}

#[test]
fn install_update_rollback_remove() {
    let Some(mkfs) = mkfs() else {
        eprintln!("no mkfs.erofs (make host-erofs-utils): skipped");
        return;
    };
    let dir = std::env::temp_dir().join(format!("matte-appd-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sys/files")).unwrap();
    std::fs::write(
        dir.join("sys/files/app.toml"),
        "id = \"matte.files\"\nname = \"Files\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    let sock = dir.join("appd.varlink");
    let _d = Daemon(
        Command::new(env!("CARGO_BIN_EXE_matte-appd"))
            .args(["--unprivileged", "--root"])
            .arg(dir.join("root"))
            .arg("--run")
            .arg(dir.join("run"))
            .arg("--socket")
            .arg(&sock)
            .arg("--service-dir")
            .arg(dir.join("services"))
            .arg("--system-apps")
            .arg(dir.join("sys"))
            .arg("--mkfs")
            .arg(&mkfs)
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        if sock.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Installs, updates, rollbacks and removals are announced.
    let mut changes = Connection::connect(&sock).unwrap();
    rpc::send_call(&mut changes, CHANGES, &Empty {}, true, &[]).unwrap();
    let key = KeyPair::generate();
    let r1 = publish(&dir, &key, "1.0.0");
    let r2 = publish(&dir, &key, "1.1.0");

    // No keys yet: refused, nothing installed.
    let e = call::<InstallReply>(
        &sock,
        INSTALL,
        Reference {
            reference: r1.clone(),
        },
    )
    .unwrap_err();
    assert_eq!(remote(e), ERROR_NOT_VERIFIED);

    let repo = format!(
        "format = 2\nname = \"t\"\n[[apps]]\nid = \"{ID}\"\noci = \"ghcr.io/example/player\"\nkeys = [{{ id = \"k\", pem = \"\"\"\n{}\"\"\" }}]\n",
        key.public_pem()
    );
    call::<Empty>(
        &sock,
        SET_REPOSITORY_KEYS,
        SetRepositoryKeys {
            repository: "test".into(),
            text: repo,
        },
    )
    .unwrap();

    let i: InspectReply = call(
        &sock,
        INSPECT,
        Reference {
            reference: r1.clone(),
        },
    )
    .unwrap();
    assert_eq!(i.app.key_id, "k");

    // Install with progress.
    let mut c = Connection::connect(&sock).unwrap();
    rpc::send_call(
        &mut c,
        INSTALL,
        &Reference {
            reference: r1.clone(),
        },
        true,
        &[],
    )
    .unwrap();
    let mut progress = 0;
    let app = loop {
        let r: Reply<InstallReply> = rpc::recv_reply(&mut c).unwrap();
        if r.parameters.downloaded.is_some() {
            progress += 1;
        }
        if !r.continues {
            break r.parameters.app.unwrap();
        }
    };
    assert!(progress > 0);
    assert_eq!(app.version, "1.0.0");
    assert_eq!(app.permissions, vec!["network"]);

    let image = dir
        .join("root/apps")
        .join(ID)
        .join("versions/1.0.0/payload.erofs");
    assert_eq!(
        &std::fs::read(&image).unwrap()[1024..1028],
        &[0xe2, 0xe1, 0xf5, 0xe0],
        "erofs magic"
    );

    let l: ListReply = call(&sock, LIST, Empty {}).unwrap();
    let ids: Vec<(&str, Class)> = l.apps.iter().map(|a| (a.id.as_str(), a.class)).collect();
    assert_eq!(
        ids,
        vec![("matte.files", Class::System), (ID, Class::Sandboxed)]
    );

    // Update, roll back.
    call::<InstallReply>(&sock, INSTALL, Reference { reference: r2 }).unwrap();
    let l: ListReply = call(&sock, LIST, Empty {}).unwrap();
    assert_eq!(l.apps[1].versions, vec!["1.1.0", "1.0.0"]);
    let v: VersionReply = call(&sock, ROLLBACK, Id { id: ID.into() }).unwrap();
    assert_eq!(v.version, "1.0.0");
    let e = call::<VersionReply>(&sock, ROLLBACK, Id { id: ID.into() }).unwrap_err();
    assert_eq!(remote(e), ERROR_NOTHING_TO_ROLL_BACK);

    // Launching needs root (mount, crun): a clear error, not a hang.
    let e = call::<LaunchReply>(&sock, LAUNCH, Id { id: ID.into() }).unwrap_err();
    assert!(matches!(e, CallError::Remote(_)));

    call::<Empty>(&sock, CLEAR_DATA, Id { id: ID.into() }).unwrap();
    call::<Empty>(&sock, UNINSTALL, Id { id: ID.into() }).unwrap();
    let e = call::<Empty>(&sock, UNINSTALL, Id { id: ID.into() }).unwrap_err();
    assert_eq!(remote(e), ERROR_NO_SUCH_APP);
    // Install, update, rollback, uninstall: four; clearing data isn't one.
    for _ in 0..4 {
        let r: Reply<Id> = rpc::recv_reply(&mut changes).unwrap();
        assert_eq!(r.parameters.id, ID);
        assert!(r.continues);
    }
    let e = call::<Empty>(
        &sock,
        UNINSTALL,
        Id {
            id: "../etc".into(),
        },
    )
    .unwrap_err();
    assert_eq!(remote(e), ERROR_NO_SUCH_APP);
    // Varlink introspection works.
    let info: serde_json::Value = call(&sock, "org.varlink.service.GetInfo", Empty {}).unwrap();
    assert!(info["interfaces"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i == INTERFACE));
}
