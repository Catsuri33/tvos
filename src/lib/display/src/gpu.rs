//! The one GPU everything uses (decision 0044): the card the shell drives
//! the TV with, and the render node that draws and decodes for it.
//!
//! The render node is the card's own device's (`device/drm/renderD*` in
//! sysfs). A display-only device has none (the Raspberry Pi's vc4: its 3D
//! is v3d, a device of its own with no outputs); then it is the render node
//! of a device that drives no output, the GPU beside the display engine.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gpu {
    /// `/dev/dri/cardN`: modes, planes, scanout.
    pub card: PathBuf,
    /// `/dev/dri/renderDN`: drawing and decoding. None if there is none.
    pub render_node: Option<PathBuf>,
    /// The kernel driver of the card ("i915", "vc4") and of the render
    /// node ("i915", "v3d"): the same unless the card is display-only.
    pub driver: String,
    pub render_driver: String,
}

const SYS_DRM: &str = "/sys/class/drm";
const DEV_DRI: &str = "/dev/dri";

impl Gpu {
    /// The GPU behind `card` (a `/dev/dri/cardN`).
    pub fn for_card(card: &Path) -> Self {
        Self::resolve(Path::new(SYS_DRM), Path::new(DEV_DRI), card)
    }

    fn resolve(sys: &Path, dev: &Path, card: &Path) -> Self {
        let name = card
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let own = nodes_of(sys, &name, "renderD").into_iter().next();
        let render = own.or_else(|| {
            // Display-only: a render node whose device drives no output.
            let mut others: Vec<String> = entries(sys)
                .into_iter()
                .filter(|n| n.starts_with("renderD"))
                .filter(|n| {
                    nodes_of(sys, n, "card")
                        .iter()
                        .all(|c| !has_connectors(sys, c))
                })
                .collect();
            others.sort();
            others.into_iter().next()
        });
        Self {
            card: card.to_path_buf(),
            render_driver: render
                .as_deref()
                .map(|r| driver_of(sys, r))
                .unwrap_or_default(),
            render_node: render.map(|r| dev.join(r)),
            driver: driver_of(sys, &name),
        }
    }
}

/// The kernel driver behind a DRM node (`renderD128`, `card0`, or a path
/// to one), "" if unknown.
pub fn node_driver(node: &Path) -> String {
    node.file_name()
        .map(|n| driver_of(Path::new(SYS_DRM), &n.to_string_lossy()))
        .unwrap_or_default()
}

fn driver_of(sys: &Path, node: &str) -> String {
    std::fs::read_link(sys.join(node).join("device/driver"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

fn entries(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// The DRM nodes starting with `prefix` of the device behind `node`,
/// sorted (cardN, renderDN; not connectors such as card0-HDMI-A-1).
fn nodes_of(sys: &Path, node: &str, prefix: &str) -> Vec<String> {
    let mut v: Vec<String> = entries(&sys.join(node).join("device/drm"))
        .into_iter()
        .filter(|n| n.starts_with(prefix) && !n.contains('-'))
        .collect();
    v.sort();
    v
}

/// The card has outputs: sysfs lists them as `cardN-<connector>`.
fn has_connectors(sys: &Path, card: &str) -> bool {
    let prefix = format!("{card}-");
    entries(&sys.join(card))
        .iter()
        .any(|n| n.starts_with(&prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A fake /sys/class/drm: devices under `devices/`, each with its
    /// driver and DRM nodes; class entries linking to them, as the kernel
    /// lays it out.
    struct FakeSys(PathBuf);

    impl FakeSys {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("matte-gpu-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("class")).unwrap();
            Self(root)
        }
        fn class(&self) -> PathBuf {
            self.0.join("class")
        }
        /// A device `dev` bound to `driver`, with these nodes; `outputs`
        /// lists the connectors of its card.
        fn device(&self, dev: &str, driver: &str, nodes: &[&str], outputs: &[&str]) {
            let d = self.0.join("devices").join(dev);
            std::fs::create_dir_all(d.join("drm")).unwrap();
            std::fs::create_dir_all(self.0.join("drivers").join(driver)).unwrap();
            symlink(self.0.join("drivers").join(driver), d.join("driver")).unwrap();
            for n in nodes {
                let nd = d.join("drm").join(n);
                std::fs::create_dir_all(&nd).unwrap();
                symlink(&d, nd.join("device")).unwrap();
                symlink(&nd, self.class().join(n)).unwrap();
                if n.starts_with("card") {
                    for o in outputs {
                        let c = format!("{n}-{o}");
                        std::fs::create_dir_all(nd.join(&c)).unwrap();
                        std::fs::create_dir_all(d.join("drm").join(&c)).unwrap();
                        symlink(nd.join(&c), self.class().join(&c)).unwrap();
                    }
                }
            }
        }
    }

    impl Drop for FakeSys {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn resolve(sys: &FakeSys, card: &str) -> Gpu {
        Gpu::resolve(
            &sys.class(),
            Path::new("/dev/dri"),
            &Path::new("/dev/dri").join(card),
        )
    }

    #[test]
    fn a_card_draws_with_its_own_render_node() {
        let sys = FakeSys::new("one");
        sys.device(
            "0000:00:02.0",
            "i915",
            &["card0", "renderD128"],
            &["HDMI-A-1", "eDP-1"],
        );
        let g = resolve(&sys, "card0");
        assert_eq!(
            g.render_node.as_deref(),
            Some(Path::new("/dev/dri/renderD128"))
        );
        assert_eq!(
            (g.driver.as_str(), g.render_driver.as_str()),
            ("i915", "i915")
        );
    }

    #[test]
    fn with_two_gpus_the_one_driving_the_tv_is_used() {
        let sys = FakeSys::new("two");
        // renderD128 belongs to the other GPU: no renderD128 guess.
        sys.device("0000:00:02.0", "i915", &["card0", "renderD128"], &["eDP-1"]);
        sys.device(
            "0000:03:00.0",
            "amdgpu",
            &["card1", "renderD129"],
            &["HDMI-A-1"],
        );
        let g = resolve(&sys, "card1");
        assert_eq!(
            g.render_node.as_deref(),
            Some(Path::new("/dev/dri/renderD129"))
        );
        assert_eq!(g.render_driver, "amdgpu");
    }

    #[test]
    fn a_display_only_card_draws_with_the_gpu_beside_it() {
        // The Raspberry Pi: vc4 drives HDMI, v3d draws.
        let sys = FakeSys::new("pi");
        sys.device("gpu", "vc4-drm", &["card1"], &["HDMI-A-1", "HDMI-A-2"]);
        sys.device("fec00000.v3d", "v3d", &["card0", "renderD128"], &[]);
        let g = resolve(&sys, "card1");
        assert_eq!(
            g.render_node.as_deref(),
            Some(Path::new("/dev/dri/renderD128"))
        );
        assert_eq!(
            (g.driver.as_str(), g.render_driver.as_str()),
            ("vc4-drm", "v3d")
        );
    }

    #[test]
    fn the_pi_3s_vc4_drives_the_tv_and_draws() {
        // VideoCore IV: one device, HDMI and the 3D GPU (decision 0053).
        let sys = FakeSys::new("pi3");
        sys.device(
            "soc:gpu",
            "vc4-drm",
            &["card0", "renderD128"],
            &["HDMI-A-1"],
        );
        let g = resolve(&sys, "card0");
        assert_eq!(
            g.render_node.as_deref(),
            Some(Path::new("/dev/dri/renderD128"))
        );
        assert_eq!(
            (g.driver.as_str(), g.render_driver.as_str()),
            ("vc4-drm", "vc4-drm")
        );
    }

    #[test]
    fn no_render_node_anywhere() {
        let sys = FakeSys::new("none");
        sys.device("simple", "simple-framebuffer", &["card0"], &["Unknown-1"]);
        let g = resolve(&sys, "card0");
        assert_eq!(g.render_node, None);
        assert_eq!(g.render_driver, "");
    }
}
