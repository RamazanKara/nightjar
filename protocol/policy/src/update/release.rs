//! GitHub release parsing, Android/Desktop asset selection and SHA256SUMS parsing.

use serde::{Deserialize, Serialize};

use super::semver::{SemVer, is_strict_release_tag, newer_release_tag};

const DESKTOP_REPO: &str = "RamazanKara/nightjar";
/// Standalone headset alpha releases use their own non-SemVer tag prefix so every shipped
/// Nightjar / Rubylight / website / store parser ignores them completely.
pub const HEADSET_ALPHA_TAG_PREFIX: &str = "headset-alpha-";
/// Desktop releases are around 12 MB.
const DESKTOP_MAX_SIZE: u64 = 512 << 20;

/// Returns `true` if `name` is a single relative filename without path separators, drive prefixes,
/// NUL bytes, or `.` / `..` traversal segments.
pub fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && !name.contains("..")
        && !name.contains(['/', '\\', '\0', ':'])
}

/// One downloadable asset attached to a GitHub release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

/// Verified Desktop installer asset metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopAsset {
    pub name: String,
    pub url: String,
    pub digest: String,
    pub size: u64,
}

/// Why a Desktop release has no runnable asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopAssetError {
    NoInstaller,
    NoDigest,
    Address(String),
    Size,
}

/// The parts of a GitHub release that the Android and Desktop updaters inspect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub tag: String,
    pub body: String,
    #[serde(default)]
    pub html_url: String,
    pub draft: bool,
    pub prerelease: bool,
    pub assets: Vec<ReleaseAsset>,
}

impl Release {
    /// Parses GitHub's `/releases/latest` JSON response.
    pub fn parse(json: &str) -> Result<Self, String> {
        let value: serde_json::Value =
            serde_json::from_str(json).map_err(|e| format!("unreadable release: {e}"))?;
        Self::from_value(&value)
    }

    /// Parses GitHub's `/releases` JSON response, a list. An entry that can't be read is left out.
    pub fn parse_list(json: &str) -> Result<Vec<Self>, String> {
        let list: Vec<serde_json::Value> =
            serde_json::from_str(json).map_err(|e| format!("unreadable releases: {e}"))?;
        Ok(list
            .iter()
            .filter_map(|entry| Self::from_value(entry).ok())
            .collect())
    }

    /// Beta releases: which of `releases` a copy gets, the newest by SemVer, a pre-release or a
    /// final one, never a draft. `has_file` says whether a release has this copy's file. A
    /// pre-release without it makes room for the next one; so does a final release for a copy that
    /// `waits_for_package`, while any other copy still gets it and says what is missing.
    ///
    /// Whether the answer is newer than the running version is [`Self::is_offered_to`]'s part.
    pub fn newest(
        mut releases: Vec<Self>,
        waits_for_package: bool,
        has_file: impl Fn(&Self) -> bool,
    ) -> Option<Self> {
        releases.retain(|release| !release.draft && is_strict_release_tag(&release.tag));
        // Every tag left here parses, so None never decides the order.
        releases.sort_by_cached_key(|release| std::cmp::Reverse(SemVer::parse(&release.tag)));
        releases
            .into_iter()
            .find(|release| (release.is_final() && !waits_for_package) || has_file(release))
    }

    /// Headset alpha releases: the newest published pre-release whose tag starts with
    /// [`HEADSET_ALPHA_TAG_PREFIX`] (e.g. `headset-alpha-8.3.2-beta.4`) and carries both the
    /// headset alpha APK and its dedicated `SHA256SUMS-<version>-headset.txt`. Ordinary `v...`
    /// releases and drafts are always ignored.
    pub fn newest_headset_alpha(mut releases: Vec<Self>) -> Option<Self> {
        releases.retain(|release| {
            !release.draft
                && release.prerelease
                && release.headset_alpha_version().is_some()
                && release.headset_alpha_apk_asset().is_some()
                && release.headset_alpha_checksum_asset().is_some()
        });
        releases.sort_by_cached_key(|release| {
            std::cmp::Reverse(release.headset_alpha_version().and_then(SemVer::parse))
        });
        releases.into_iter().next()
    }

    /// The pre-release version stripped from a `headset-alpha-<version>` tag, or `None` for any
    /// ordinary release tag (`vX.Y.Z`, `vX.Y.Z-beta.N`) or non-prerelease version.
    pub fn headset_alpha_version(&self) -> Option<&str> {
        let rest = self.tag.strip_prefix(HEADSET_ALPHA_TAG_PREFIX)?;
        if rest.starts_with('v') || rest.starts_with('V') || !is_strict_release_tag(rest) {
            return None;
        }
        SemVer::parse(rest)
            .filter(SemVer::is_prerelease)
            .map(|_| rest)
    }

    /// Whether this release is a published `headset-alpha-<version>` pre-release newer than `current_version`.
    pub fn is_headset_alpha_update_for(&self, current_version: &str) -> bool {
        !self.draft
            && self.prerelease
            && self
                .headset_alpha_version()
                .is_some_and(|v| newer_release_tag(v, current_version))
    }

    fn from_value(value: &serde_json::Value) -> Result<Self, String> {
        let tag = value
            .get("tag_name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "the release has no tag".to_owned())?
            .to_owned();
        let body = match value.get("body") {
            Some(serde_json::Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        let html_url = value
            .get("html_url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        let draft = value
            .get("draft")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let prerelease = value
            .get("prerelease")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut assets = Vec::new();
        if let Some(list) = value.get("assets").and_then(|v| v.as_array()) {
            for item in list {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                let Some(name) = obj.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let Some(url) = obj.get("browser_download_url").and_then(|v| v.as_str()) else {
                    continue;
                };
                let size = obj.get("size").and_then(|v| v.as_i64()).unwrap_or(-1);
                let digest = obj
                    .get("digest")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                assets.push(ReleaseAsset {
                    name: name.to_owned(),
                    url: url.to_owned(),
                    size,
                    digest,
                });
            }
        }
        Ok(Self {
            tag,
            body,
            html_url,
            draft,
            prerelease,
            assets,
        })
    }

    /// The version without a leading `v`.
    pub fn version(&self) -> String {
        SemVer::normalize(&self.tag)
    }

    /// Neither GitHub's flag nor the tag calls it a pre-release.
    fn is_final(&self) -> bool {
        !self.prerelease && SemVer::parse(&self.tag).is_some_and(|r| !r.is_prerelease())
    }

    /// Whether this release is a final one newer than `current_version`.
    pub fn is_update_for(&self, current_version: &str) -> bool {
        !self.draft && self.is_final() && SemVer::is_newer(&self.tag, current_version)
    }

    /// [`Self::is_update_for`], with `beta` (the Beta releases switch) also for a pre-release.
    pub fn is_offered_to(&self, current_version: &str, beta: bool) -> bool {
        self.is_update_for(current_version)
            || (beta && !self.draft && newer_release_tag(&self.tag, current_version))
    }

    /// The APK for this build: `nightjar-X.Y.Z.apk`, or `nightjar-X.Y.Z-root.apk` for root.
    /// Explicitly excludes standalone headset alpha APKs (`nightjar-headset-*`) so ordinary
    /// Android builds never pick a headset package even if assets arrive out of order.
    pub fn apk_asset(&self, root: bool) -> Option<&ReleaseAsset> {
        let mut fallback = None;
        for asset in &self.assets {
            let lower = asset.name.to_ascii_lowercase();
            if !lower.ends_with(".apk")
                || lower.starts_with("nightjar-headset-")
                || lower.ends_with("-root.apk") != root
            {
                continue;
            }
            if lower.starts_with("nightjar-") {
                return Some(asset);
            }
            if fallback.is_none() {
                fallback = Some(asset);
            }
        }
        fallback
    }

    /// The standalone headset alpha APK: prefers versioned `nightjar-headset-alpha-X.Y.Z-beta.N.apk`,
    /// falling back to `nightjar-headset-alpha.apk` only if no versioned file is present.
    /// Never matches an ordinary `nightjar-*.apk` or `nightjar.apk`.
    pub fn headset_alpha_apk_asset(&self) -> Option<&ReleaseAsset> {
        let mut fixed_fallback = None;
        for asset in &self.assets {
            let lower = asset.name.to_ascii_lowercase();
            if !lower.ends_with(".apk") {
                continue;
            }
            if lower.starts_with("nightjar-headset-alpha-") {
                return Some(asset);
            }
            if lower == "nightjar-headset-alpha.apk" && fixed_fallback.is_none() {
                fixed_fallback = Some(asset);
            }
        }
        fixed_fallback
    }

    /// Selects the APK matching this Android build (`headset_alpha` vs ordinary / root).
    pub fn apk_asset_for(&self, root: bool, headset_alpha: bool) -> Option<&ReleaseAsset> {
        if headset_alpha {
            self.headset_alpha_apk_asset()
        } else {
            self.apk_asset(root)
        }
    }

    /// `SHA256SUMS-X.Y.Z.txt` for ordinary Android builds, excluding sidecar checksum files
    /// (`-headset.txt`, `-apple.txt`), or `None` when absent.
    pub fn checksum_asset(&self) -> Option<&ReleaseAsset> {
        let wanted = format!("sha256sums-{}.txt", self.version().to_ascii_lowercase());
        let mut fallback = None;
        for asset in &self.assets {
            let lower = asset.name.to_ascii_lowercase();
            if !lower.starts_with("sha256sums")
                || !lower.ends_with(".txt")
                || lower.ends_with("-headset.txt")
                || lower.ends_with("-apple.txt")
            {
                continue;
            }
            if lower == wanted {
                return Some(asset);
            }
            if fallback.is_none() {
                fallback = Some(asset);
            }
        }
        fallback
    }

    /// Dedicated checksum file for the standalone headset alpha APK:
    /// exact `SHA256SUMS-X.Y.Z-headset.txt` on a `headset-alpha-X.Y.Z` release.
    pub fn headset_alpha_checksum_asset(&self) -> Option<&ReleaseAsset> {
        let ver = self.headset_alpha_version()?;
        let wanted = format!("sha256sums-{}-headset.txt", ver.to_ascii_lowercase());
        self.assets
            .iter()
            .find(|asset| asset.name.to_ascii_lowercase() == wanted)
    }

    /// Selects the checksum file matching this Android build (`headset_alpha` vs ordinary).
    pub fn checksum_asset_for(&self, headset_alpha: bool) -> Option<&ReleaseAsset> {
        if headset_alpha {
            self.headset_alpha_checksum_asset()
        } else {
            self.checksum_asset()
        }
    }

    /// Whether `asset.url` matches the pinned GitHub release download address for this release tag.
    pub fn is_pinned_download_url(&self, asset: &ReleaseAsset) -> bool {
        let expected_url = format!(
            "https://github.com/RamazanKara/nightjar/releases/download/{}/{}",
            self.tag, asset.name
        );
        asset.url == expected_url
    }

    /// Validates and returns the named Desktop release asset.
    pub fn desktop_asset(&self, name: &str) -> Result<DesktopAsset, DesktopAssetError> {
        if !is_safe_asset_name(name) {
            return Err(DesktopAssetError::NoInstaller);
        }
        let found = self
            .assets
            .iter()
            .find(|asset| asset.name == name)
            .ok_or(DesktopAssetError::NoInstaller)?;
        let expected_url = format!(
            "https://github.com/{DESKTOP_REPO}/releases/download/{}/{name}",
            self.tag
        );
        if found.url != expected_url {
            return Err(DesktopAssetError::Address(found.url.clone()));
        }
        let digest = found
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or(DesktopAssetError::NoDigest)?;
        let size = u64::try_from(found.size)
            .ok()
            .filter(|s| *s > 0 && *s <= DESKTOP_MAX_SIZE)
            .ok_or(DesktopAssetError::Size)?;
        Ok(DesktopAsset {
            name: name.to_owned(),
            url: expected_url,
            digest: digest.to_ascii_lowercase(),
            size,
        })
    }

    /// Picks the first preferred Desktop asset name present in this release.
    pub fn select_desktop_asset(
        &self,
        names: &[String],
    ) -> Result<DesktopAsset, DesktopAssetError> {
        names
            .iter()
            .map(|name| self.desktop_asset(name))
            .find(|res| !matches!(res, Err(DesktopAssetError::NoInstaller)))
            .unwrap_or(Err(DesktopAssetError::NoInstaller))
    }
}

/// Reads `sha256sum` output (`hex  name` or `hex *name`) and formats digests.
pub struct ChecksumFile;

impl ChecksumFile {
    /// Returns the lowercase hex digest listed for `file_name`, or `None` when absent.
    pub fn find(sums: &str, file_name: &str) -> Option<String> {
        if file_name.is_empty() {
            return None;
        }
        for raw_line in sums.lines() {
            let line = raw_line.trim();
            if line.len() < 66 || !line.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit) {
                continue;
            }
            let (hex_part, rest) = line.split_at(64);
            let sep_len = rest
                .bytes()
                .take_while(|&b| b == b' ' || b == b'\t')
                .count();
            if sep_len == 0 {
                continue;
            }
            let mut target = rest[sep_len..].trim_end();
            if let Some(after_star) = target.strip_prefix('*') {
                target = after_star;
            }
            if target.is_empty() {
                continue;
            }
            let base = target
                .rsplit_once(['/', '\\'])
                .map_or(target, |(_, name)| name);
            if base == file_name {
                return Some(hex_part.to_ascii_lowercase());
            }
        }
        None
    }

    pub fn hex(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn android_asset(name: &str, size: i64) -> String {
        format!(
            r#"{{"name":"{name}","size":{size},"browser_download_url":"https://github.com/RamazanKara/nightjar/releases/download/v0.7.0/{name}"}}"#
        )
    }

    #[test]
    fn headset_alpha_and_ordinary_apks_never_cross_select() {
        // Even if the headset alpha APK appears FIRST in the release's assets, ordinary Android
        // picks nightjar-<version>.apk and never the headset build.
        let both = Release::parse(&format!(
            r#"{{"tag_name":"v8.3.2-beta.3","draft":false,"prerelease":true,"assets":[{},{},{},{}]}}"#,
            android_asset("nightjar-headset-alpha-8.3.2-beta.3.apk", 20_000_000),
            android_asset("nightjar-headset-alpha.apk", 20_000_000),
            android_asset("nightjar-8.3.2-beta.3.apk", 18_000_000),
            android_asset("nightjar.apk", 18_000_000),
        ))
        .unwrap();
        assert_eq!(
            both.apk_asset(false).unwrap().name,
            "nightjar-8.3.2-beta.3.apk"
        );
        assert_eq!(
            both.headset_alpha_apk_asset().unwrap().name,
            "nightjar-headset-alpha-8.3.2-beta.3.apk"
        );

        // Full release or beta whose optional headset job failed: headset_alpha_apk_asset() is None
        // so the headset build is never offered or replaced by the ordinary APK.
        let ordinary_only = Release::parse(&format!(
            r#"{{"tag_name":"v8.3.2","draft":false,"prerelease":false,"assets":[{},{}]}}"#,
            android_asset("nightjar-8.3.2.apk", 18_000_000),
            android_asset("nightjar.apk", 18_000_000),
        ))
        .unwrap();
        assert_eq!(
            ordinary_only.apk_asset(false).unwrap().name,
            "nightjar-8.3.2.apk"
        );
        assert!(ordinary_only.headset_alpha_apk_asset().is_none());

        // Release with only headset APK: ordinary Android sees None.
        let headset_only = Release::parse(&format!(
            r#"{{"tag_name":"v8.3.2-beta.3","draft":false,"prerelease":true,"assets":[{}]}}"#,
            android_asset("nightjar-headset-alpha.apk", 20_000_000),
        ))
        .unwrap();
        assert!(headset_only.apk_asset(false).is_none());
        assert_eq!(
            headset_only.headset_alpha_apk_asset().unwrap().name,
            "nightjar-headset-alpha.apk"
        );

        // Separate checksum files: ordinary uses SHA256SUMS-<v>.txt and never falls back to
        // -headset.txt; headset alpha uses exact SHA256SUMS-<v>-headset.txt only.
        let with_sums = Release::parse(&format!(
            r#"{{"tag_name":"headset-alpha-8.3.2-beta.3","draft":false,"prerelease":true,"assets":[{},{}]}}"#,
            android_asset("SHA256SUMS-8.3.2-beta.3-headset.txt", 200),
            android_asset("SHA256SUMS-8.3.2-beta.3.txt", 400),
        ))
        .unwrap();
        assert_eq!(with_sums.headset_alpha_version(), Some("8.3.2-beta.3"));
        assert!(!with_sums.is_update_for("0.0.1"));
        assert!(!with_sums.is_offered_to("0.0.1", true));
        assert!(with_sums.is_headset_alpha_update_for("8.3.2-beta.2"));
        assert!(!with_sums.is_headset_alpha_update_for("8.3.2-beta.3"));
        assert_eq!(
            with_sums.headset_alpha_checksum_asset().unwrap().name,
            "SHA256SUMS-8.3.2-beta.3-headset.txt"
        );

        let wrong_prefix = Release::parse(&format!(
            r#"{{"tag_name":"v8.3.2-beta.3","draft":false,"prerelease":true,"assets":[{},{}]}}"#,
            android_asset("nightjar-headset-alpha-8.3.2-beta.3.apk", 20_000_000),
            android_asset("SHA256SUMS-8.3.2-beta.3-headset.txt", 200),
        ))
        .unwrap();
        assert!(wrong_prefix.headset_alpha_version().is_none());
        assert!(wrong_prefix.checksum_asset().is_none());
        assert!(wrong_prefix.headset_alpha_checksum_asset().is_none());

        // Ordinary Release::newest ignores headset-alpha-* tags completely, even when they have a higher version.
        let headset_rel = Release::parse(&format!(
            r#"{{"tag_name":"headset-alpha-9.9.9-beta.1","draft":false,"prerelease":true,"assets":[{},{}]}}"#,
            android_asset("nightjar-headset-alpha-9.9.9-beta.1.apk", 20_000_000),
            android_asset("SHA256SUMS-9.9.9-beta.1-headset.txt", 200),
        ))
        .unwrap();
        let ord_rel = Release::parse(&format!(
            r#"{{"tag_name":"v8.3.2-beta.3","draft":false,"prerelease":true,"assets":[{},{}]}}"#,
            android_asset("nightjar-8.3.2-beta.3.apk", 20_000_000),
            android_asset("SHA256SUMS-8.3.2-beta.3.txt", 400),
        ))
        .unwrap();
        let chosen_ord = Release::newest(vec![headset_rel.clone(), ord_rel.clone()], false, |r| {
            r.apk_asset(false).is_some() && r.checksum_asset().is_some()
        })
        .unwrap();
        assert_eq!(chosen_ord.tag, "v8.3.2-beta.3");

        let chosen_xr = Release::newest_headset_alpha(vec![ord_rel, wrong_prefix, headset_rel]).unwrap();
        assert_eq!(chosen_xr.tag, "headset-alpha-9.9.9-beta.1");
    }

    /// Reproduces the exact `apk_asset` and `checksum_asset` logic shipped in v8.3.1 and
    /// v8.3.2-beta.2 against every possible headset-APK position (including missing ordinary APK).
    /// Because headset hashes live ONLY in `SHA256SUMS-<v>-headset.txt` and `attach-headset`
    /// only runs once `SHA256SUMS-<v>.txt` is published, old clients can never verify or install
    /// `nightjar-headset-alpha-*.apk`.
    #[test]
    fn shipped_8_3_1_and_8_3_2_beta_2_updaters_refuse_headset_apk_in_every_position() {
        fn shipped_v831_apk_asset(rel: &Release, root: bool) -> Option<&ReleaseAsset> {
            let mut fallback = None;
            for asset in &rel.assets {
                let lower = asset.name.to_ascii_lowercase();
                if !lower.ends_with(".apk") || lower.ends_with("-root.apk") != root {
                    continue;
                }
                if lower.starts_with("nightjar-") {
                    return Some(asset);
                }
                if fallback.is_none() {
                    fallback = Some(asset);
                }
            }
            fallback
        }
        fn shipped_v831_checksum_asset(rel: &Release) -> Option<&ReleaseAsset> {
            let wanted = format!("sha256sums-{}.txt", rel.version().to_ascii_lowercase());
            let mut fallback = None;
            for asset in &rel.assets {
                let lower = asset.name.to_ascii_lowercase();
                if !lower.starts_with("sha256sums") || !lower.ends_with(".txt") {
                    continue;
                }
                if lower == wanted {
                    return Some(asset);
                }
                if fallback.is_none() {
                    fallback = Some(asset);
                }
            }
            fallback
        }

        let ver = "8.3.2-beta.4";
        let ord_hash = "1111111111111111111111111111111111111111111111111111111111111111";
        let xr_hash = "2222222222222222222222222222222222222222222222222222222222222222";
        let ord_sums = format!(
            "{ord_hash}  nightjar-{ver}.apk\n{ord_hash}  nightjar.apk\n"
        );
        let xr_sums = format!(
            "{xr_hash}  nightjar-headset-alpha-{ver}.apk\n{xr_hash}  nightjar-headset-alpha.apk\n"
        );

        let a_ord_v = android_asset(&format!("nightjar-{ver}.apk"), 23_000_000);
        let a_ord = android_asset("nightjar.apk", 23_000_000);
        let a_xr_v = android_asset(&format!("nightjar-headset-alpha-{ver}.apk"), 24_000_000);
        let a_xr = android_asset("nightjar-headset-alpha.apk", 24_000_000);
        let a_sums = android_asset(&format!("SHA256SUMS-{ver}.txt"), 400);
        let a_xr_sums = android_asset(&format!("SHA256SUMS-{ver}-headset.txt"), 200);

        let scenarios: [(&str, Vec<&str>); 6] = [
            ("headset_first", vec![&a_xr_v, &a_xr, &a_ord_v, &a_ord, &a_xr_sums, &a_sums]),
            ("headset_middle", vec![&a_ord, &a_xr_v, &a_ord_v, &a_xr_sums, &a_sums]),
            ("headset_last", vec![&a_ord_v, &a_ord, &a_xr_v, &a_xr, &a_sums, &a_xr_sums]),
            ("versioned_ordinary_missing", vec![&a_ord, &a_xr_v, &a_xr, &a_xr_sums, &a_sums]),
            ("both_ordinary_apks_missing", vec![&a_xr_v, &a_xr, &a_xr_sums, &a_sums]),
            ("fixed_headset_only_with_sums", vec![&a_xr, &a_xr_sums, &a_sums]),
        ];

        for (label, assets) in scenarios {
            let json = format!(
                r#"{{"tag_name":"v{ver}","draft":false,"prerelease":true,"assets":[{}]}}"#,
                assets.join(",")
            );
            let rel = Release::parse(&json).unwrap();
            let picked_apk = shipped_v831_apk_asset(&rel, false).unwrap();
            let picked_sums = shipped_v831_checksum_asset(&rel).unwrap();
            // Old client ALWAYS pins exact SHA256SUMS-<ver>.txt regardless of asset order.
            assert_eq!(picked_sums.name, format!("SHA256SUMS-{ver}.txt"), "{label}");
            let sums_body = if picked_sums.name.ends_with("-headset.txt") {
                &xr_sums
            } else {
                &ord_sums
            };
            let verified = ChecksumFile::find(sums_body, &picked_apk.name);
            if picked_apk.name.starts_with("nightjar-headset-") {
                assert!(
                    verified.is_none(),
                    "{label}: old client MUST refuse headset APK via ChecksumEntryMissing"
                );
            } else {
                assert_eq!(verified.as_deref(), Some(ord_hash), "{label}");
            }
        }
    }

    #[test]
    fn parses_release_and_picks_apk_and_checksum_assets() {
        let json = format!(
            r###"{{"tag_name":"v0.7.0","body":"## Changes\n- Faster","draft":false,"prerelease":false,"assets":[{},{},{},{}]}}"###,
            android_asset("nightjar-0.7.0-root.apk", 18008391),
            android_asset("nightjar-0.7.0.aab", 25129586),
            android_asset("nightjar-0.7.0.apk", 17987490),
            android_asset("SHA256SUMS-0.7.0.txt", 260)
        );
        let release = Release::parse(&json).unwrap();
        assert_eq!(release.version(), "0.7.0");
        assert_eq!(release.apk_asset(false).unwrap().name, "nightjar-0.7.0.apk");
        assert_eq!(
            release.apk_asset(true).unwrap().name,
            "nightjar-0.7.0-root.apk"
        );
        assert_eq!(
            release.checksum_asset().unwrap().name,
            "SHA256SUMS-0.7.0.txt"
        );
        assert!(release.is_update_for("0.6.0"));
        assert!(release.is_update_for("0.6.9-debug"));
        assert!(!release.is_update_for("0.7.0"));

        let only = |name: &str| {
            let asset = android_asset(name, 1);
            let json = format!(r#"{{"tag_name":"v0.8.0","body":null,"assets":[{asset}]}}"#);
            Release::parse(&json).unwrap()
        };
        let bundle = only("nightjar-0.8.0.aab");
        assert!(bundle.apk_asset(false).is_none() && bundle.apk_asset(true).is_none());
        assert!(bundle.checksum_asset().is_none());
        let no_root = only("nightjar-0.8.0.apk");
        assert!(no_root.apk_asset(false).is_some() && no_root.apk_asset(true).is_none());
    }

    /// GitHub's list with these tags; a tag with `-` carries GitHub's pre-release flag.
    fn list(entries: &[&str]) -> Vec<Release> {
        Release::parse_list(&format!("[{}]", entries.join(","))).unwrap()
    }

    fn entry(tag: &str, assets: &str) -> String {
        let pre = tag.contains('-');
        format!(r#"{{"tag_name":"{tag}","draft":false,"prerelease":{pre},"assets":[{assets}]}}"#)
    }

    fn newest_tag(tags: &[&str]) -> Option<String> {
        let entries: Vec<String> = tags.iter().map(|tag| entry(tag, "")).collect();
        let entries: Vec<&str> = entries.iter().map(String::as_str).collect();
        Release::newest(list(&entries), false, |_| true).map(|release| release.tag)
    }

    #[test]
    fn beta_takes_the_newest_version_and_a_final_beats_its_own_betas() {
        let tag = |tags: &[&str]| newest_tag(tags).unwrap();
        assert_eq!(tag(&["v8.3.0", "v8.3.1-rc.4"]), "v8.3.1-rc.4");
        assert_eq!(tag(&["v8.3.1-rc.9", "v8.3.1-rc.10"]), "v8.3.1-rc.10");
        assert_eq!(tag(&["v8.3.1-rc.9", "v8.3.1", "v8.3.1-rc.2"]), "v8.3.1");
        assert_eq!(tag(&["v8.3.1", "v8.4.0-rc.1"]), "v8.4.0-rc.1");
        assert_eq!(newest_tag(&[]), None);
        // A tag becomes part of a file name and an address.
        for odd in [
            "nightly",
            "v9.9.9+a",
            " v9.9.9",
            "v9.9.9-a..b",
            "v9.9.9-rc.1/x",
        ] {
            assert_eq!(newest_tag(&[odd]), None, "{odd}");
            assert_eq!(tag(&[odd, "v8.3.0"]), "v8.3.0", "{odd}");
        }
    }

    #[test]
    fn beta_never_takes_a_draft_and_skips_what_it_cannot_read() {
        let draft = r#"{"tag_name":"v9.0.0-rc.1","draft":true,"prerelease":true}"#;
        let good = entry("v8.3.1-rc.1", "");
        let releases = list(&[draft, "7", "null", r#"{"name":"no tag"}"#, &good]);
        assert_eq!(releases.len(), 2);
        let found = Release::newest(releases, false, |_| true).unwrap();
        assert_eq!(found.tag, "v8.3.1-rc.1");
        for broken in ["", "{}", r#"{"message":"rate limit"}"#, "[1"] {
            assert!(Release::parse_list(broken).is_err(), "{broken}");
        }
    }

    #[test]
    fn a_beta_without_this_copys_file_makes_room_for_the_next() {
        let apk = |release: &Release| release.apk_asset(false).is_some();
        let with = |tag: &str| entry(tag, &android_asset("nightjar-x.apk", 1));
        let bare = |tag: &str| entry(tag, "");
        let tag = |entries: &[String], waits: bool| {
            let entries: Vec<&str> = entries.iter().map(String::as_str).collect();
            Release::newest(list(&entries), waits, apk).map(|release| release.tag)
        };
        let betas = [bare("v8.3.1-rc.3"), with("v8.3.1-rc.2"), with("v8.3.0")];
        assert_eq!(tag(&betas, false).as_deref(), Some("v8.3.1-rc.2"));
        assert_eq!(tag(&betas, true).as_deref(), Some("v8.3.1-rc.2"));
        // A final release keeps its "no download for this device", except where the package follows.
        let finals = [bare("v8.3.1"), with("v8.3.1-rc.2"), with("v8.3.0")];
        assert_eq!(tag(&finals, false).as_deref(), Some("v8.3.1"));
        assert_eq!(tag(&finals, true).as_deref(), Some("v8.3.1-rc.2"));
        assert_eq!(tag(&[bare("v8.3.1-rc.3")], false), None);
    }

    #[test]
    fn a_beta_is_offered_only_with_the_switch_and_nothing_is_downgraded() {
        let release = |tag: &str| Release::parse(&entry(tag, "")).unwrap();
        let rc = release("v8.3.1-rc.4");
        assert!(rc.is_offered_to("8.3.0", true) && !rc.is_offered_to("8.3.0", false));
        assert!(rc.is_offered_to("8.3.1-rc.3", true));
        for running in ["8.3.1-rc.4", "8.3.1-rc.10", "8.3.1", "a local build"] {
            assert!(!rc.is_offered_to(running, true), "{running}");
        }
        // From a release candidate over the daily betas to the next release, and 8.3.0 stays among full releases.
        let first = release("v8.3.2-beta.1");
        for running in ["8.3.1-rc.70", "8.3.1", "8.3.0"] {
            assert!(first.is_offered_to(running, true), "{running}");
            assert!(!first.is_offered_to(running, false), "{running}");
        }
        assert!(release("v8.3.2-beta.2").is_offered_to("8.3.2-beta.1", true));
        assert!(release("v8.3.2").is_offered_to("8.3.2-beta.2", false));
        // Off again on a beta: an older final release is no update, the next one is.
        assert!(!release("v8.3.0").is_offered_to("8.3.1-rc.4", false));
        assert!(release("v8.3.1").is_offered_to("8.3.1-rc.4", false));
        let mut draft = rc;
        draft.draft = true;
        assert!(!draft.is_offered_to("8.3.0", true));
    }

    #[test]
    fn desktop_asset_validation_checks_url_digest_and_size() {
        let name = "nightjar-desktop-4.1.0-windows-x86_64-setup.exe";
        let good_url =
            format!("https://github.com/RamazanKara/nightjar/releases/download/v4.1.0/{name}");
        let digest = "sha256:AB12000000000000000000000000000000000000000000000000000000000000";
        let json = format!(
            r#"{{"tag_name":"v4.1.0","draft":false,"prerelease":false,"html_url":"https://github.com/RamazanKara/nightjar/releases/tag/v4.1.0","assets":[{{"name":"{name}","size":1000,"browser_download_url":"{good_url}","digest":"{digest}"}}]}}"#
        );
        let release = Release::parse(&json).unwrap();
        let asset = release.desktop_asset(name).unwrap();
        assert_eq!(asset.digest, digest[7..].to_ascii_lowercase());
        assert_eq!(asset.size, 1000);

        let evil_json = format!(
            r#"{{"tag_name":"v4.1.0","assets":[{{"name":"{name}","size":1000,"browser_download_url":"https://evil.example/{name}","digest":"{digest}"}}]}}"#
        );
        let evil = Release::parse(&evil_json).unwrap();
        assert_eq!(
            evil.desktop_asset(name),
            Err(DesktopAssetError::Address(format!(
                "https://evil.example/{name}"
            )))
        );

        let no_digest = format!(
            r#"{{"tag_name":"v4.1.0","assets":[{{"name":"{name}","size":1000,"browser_download_url":"{good_url}","digest":"md5:abcd"}}]}}"#
        );
        assert_eq!(
            Release::parse(&no_digest).unwrap().desktop_asset(name),
            Err(DesktopAssetError::NoDigest)
        );
    }

    #[test]
    fn checksum_file_matches_binary_text_and_path_entries() {
        let apk = "454f9e4a7f46253dcfa138208ea392a8e3c43e862659ef559b060f3d8fb1fd80";
        let sums = format!("{apk} *nightjar-0.7.0.apk\r\n");
        assert_eq!(
            ChecksumFile::find(&sums, "nightjar-0.7.0.apk").as_deref(),
            Some(apk)
        );
        assert_eq!(
            ChecksumFile::find(
                &format!(
                    "{}  app/build/outputs/nightjar-0.7.0.apk\n",
                    apk.to_uppercase()
                ),
                "nightjar-0.7.0.apk"
            )
            .as_deref(),
            Some(apk)
        );
        assert_eq!(
            ChecksumFile::find("# comment\n", "nightjar-0.7.0.apk"),
            None
        );
        // Non-ASCII line >= 66 bytes where byte 64 splits a multi-byte UTF-8 char must not panic.
        let multibyte_at_64 = format!(
            "{}é  ignored.apk\n{}  nightjar-0.7.0.apk\n",
            "a".repeat(63),
            apk
        );
        assert_eq!(
            ChecksumFile::find(&multibyte_at_64, "nightjar-0.7.0.apk").as_deref(),
            Some(apk)
        );
        let comment_at_64 = format!("# {}  ignored\n", "é".repeat(40));
        assert_eq!(
            ChecksumFile::find(&comment_at_64, "nightjar-0.7.0.apk"),
            None
        );
        assert_eq!(ChecksumFile::hex(&[0, 0xff, 0x10]), "00ff10");
    }

    #[test]
    fn is_safe_asset_name_rejects_traversal_separators_and_special_chars() {
        assert!(is_safe_asset_name("nightjar-0.7.0.apk"));
        assert!(is_safe_asset_name(
            "nightjar-desktop-4.1.0-windows-x86_64-setup.exe"
        ));
        for bad in [
            "",
            ".",
            "..",
            "../evil.apk",
            "..\\evil.exe",
            "a/b.apk",
            "a\\b.apk",
            "C:evil.exe",
            "evil\0.apk",
            "nightjar..apk",
        ] {
            assert!(!is_safe_asset_name(bad), "must reject {bad:?}");
        }

        let unsafe_name = "../evil-setup.exe";
        let rel = Release {
            tag: "v4.1.0".into(),
            body: String::new(),
            html_url: String::new(),
            draft: false,
            prerelease: false,
            assets: vec![ReleaseAsset {
                name: unsafe_name.into(),
                url: format!(
                    "https://github.com/RamazanKara/nightjar/releases/download/v4.1.0/{unsafe_name}"
                ),
                size: 1000,
                digest: Some(
                    "sha256:ab12000000000000000000000000000000000000000000000000000000000000"
                        .into(),
                ),
            }],
        };
        assert_eq!(
            rel.desktop_asset(unsafe_name),
            Err(DesktopAssetError::NoInstaller)
        );
    }
}
