//! xbox-adapter.toml: where the Xbox Wireless Adapter's firmware comes from
//! (decision 0063).

use super::*;

/// Microsoft's vendor id: every adapter is 045e:<product>.
pub const XBOX_ADAPTER_VENDOR: &str = "045e";

/// One model of the adapter and its firmware.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct XboxAdapterModel {
    /// USB product id, four lower-case hex digits ("02fe").
    pub product: String,
    /// Shown to the viewer.
    pub name: String,
    /// The Windows driver's cabinet, on Microsoft's servers (https).
    pub url: String,
    /// The firmware's name inside the cabinet.
    pub file: String,
    /// SHA-256 of `file`, lower-case hex.
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct XboxAdapterPolicy {
    /// Microsoft's terms the firmware comes under, shown before it is
    /// downloaded.
    pub terms: String,
    pub adapter: Vec<XboxAdapterModel>,
}

impl XboxAdapterPolicy {
    pub fn load() -> Result<Self> {
        Self::load_from(&policy_dir().join("xbox-adapter.toml"))
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let p: Self = load(path)?;
        p.validate(path)?;
        Ok(p)
    }

    fn validate(&self, path: &Path) -> Result<()> {
        let hex = |s: &str, len: usize| {
            s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        for a in &self.adapter {
            if !hex(&a.product, 4) {
                return Err(invalid(
                    path,
                    format!("product `{}`: four lower-case hex digits", a.product),
                ));
            }
            if !a.url.starts_with("https://") {
                return Err(invalid(
                    path,
                    format!("{}: the url must be https", a.product),
                ));
            }
            if !hex(&a.sha256, 64) {
                return Err(invalid(
                    path,
                    format!("{}: sha256 must be 64 lower-case hex digits", a.product),
                ));
            }
            if a.file.is_empty() || a.file.contains('/') {
                return Err(invalid(
                    path,
                    format!("{}: file must be a plain name", a.product),
                ));
            }
        }
        let mut seen: Vec<&str> = self.adapter.iter().map(|a| a.product.as_str()).collect();
        seen.sort_unstable();
        seen.dedup();
        if seen.len() != self.adapter.len() {
            return Err(invalid(path, "a product is listed twice"));
        }
        Ok(())
    }

    /// The model with this USB product id, if it is an adapter.
    pub fn model(&self, vendor: &str, product: &str) -> Option<&XboxAdapterModel> {
        if !vendor.eq_ignore_ascii_case(XBOX_ADAPTER_VENDOR) {
            return None;
        }
        self.adapter
            .iter()
            .find(|a| a.product.eq_ignore_ascii_case(product))
    }
}

/// The name the kernel's driver asks for: "xone_dongle_02fe.bin".
pub fn xbox_adapter_firmware_name(product: &str) -> String {
    format!("xone_dongle_{}.bin", product.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repositorys_adapters() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../policy/xbox-adapter.toml");
        let p = XboxAdapterPolicy::load_from(&path).unwrap();
        let products: Vec<&str> = p.adapter.iter().map(|a| a.product.as_str()).collect();
        assert_eq!(products, ["02e6", "02fe", "02f9", "091e"]);
        assert_eq!(p.model("045E", "02FE").unwrap().file, "FW_ACC_00U.bin");
        assert!(
            p.model("045e", "0b13").is_none(),
            "a controller, not an adapter"
        );
        assert!(p.model("046d", "02fe").is_none());
        assert_eq!(xbox_adapter_firmware_name("02FE"), "xone_dongle_02fe.bin");
    }

    #[test]
    fn refuses_what_it_cant_trust() {
        let model = |product: &str, url: &str, file: &str, sha: &str| {
            format!(
                "terms = \"t\"\n[[adapter]]\nproduct = \"{product}\"\nname = \"n\"\n\
                 url = \"{url}\"\nfile = \"{file}\"\nsha256 = \"{sha}\"\n"
            )
        };
        let sha = "a".repeat(64);
        let good = model("02fe", "https://x/y.cab", "F.bin", &sha);
        let path = Path::new("xbox-adapter.toml");
        let p: XboxAdapterPolicy = parse(path, &good).unwrap();
        assert!(p.validate(path).is_ok());
        for bad in [
            model("2fe", "https://x/y.cab", "F.bin", &sha),
            model("02fe", "http://x/y.cab", "F.bin", &sha),
            model("02fe", "https://x/y.cab", "../F.bin", &sha),
            model("02fe", "https://x/y.cab", "F.bin", "abc"),
            format!(
                "{good}{}",
                model("02fe", "https://x/z.cab", "F.bin", &sha).replace("terms = \"t\"\n", "")
            ),
        ] {
            let p: XboxAdapterPolicy = parse(path, &bad).unwrap();
            assert!(p.validate(path).is_err(), "{bad}");
        }
    }
}
