use std::{borrow::Cow, fmt::Write, str::FromStr};

use semver::{BuildMetadata, Comparator, Op, Version, VersionReq};

use super::{NamedPackageId, PackageParseError};

#[derive(PartialEq, Eq, Clone, Debug, Hash)]
pub enum Tag {
    Named(String),
    VersionReq(VersionReq),
    /// A fully specified version (e.g. `1.2.3+wasix.2`) matched exactly, including its build.
    ExactBuild(Box<Version>),
}

impl Tag {
    pub fn as_named(&self) -> Option<&String> {
        if let Self::Named(v) = self {
            Some(v)
        } else {
            None
        }
    }

    pub fn as_version_req(&self) -> Option<&semver::VersionReq> {
        if let Self::VersionReq(v) = self {
            Some(v)
        } else {
            None
        }
    }
}

impl std::fmt::Display for Tag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Tag::Named(n) => n.fmt(f),
            Tag::VersionReq(v) => v.fmt(f),
            Tag::ExactBuild(v) => v.fmt(f),
        }
    }
}

impl std::str::FromStr for Tag {
    type Err = PackageParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s == "latest" {
            return Ok(Self::VersionReq(VersionReq::STAR));
        }
        if let Ok(version) = Version::from_str(s)
            && !version.build.is_empty()
        {
            return Ok(Self::ExactBuild(Box::new(version)));
        }
        match VersionReq::from_str(s) {
            Ok(_) if s.contains('+') => Err(PackageParseError::new(
                s,
                "build metadata (`+...`) is only valid on a fully specified version \
                 (e.g. `1.2.3+wasix.2`) that pins an exact rebuild",
            )),
            Ok(req) => Ok(Self::VersionReq(req)),
            Err(_) => Ok(Self::Named(s.to_string())),
        }
    }
}

/// Parsed representation of a package identifier.
///
/// Format:
/// `https?://<domain>/namespace/name@version`
/// where the registry, namespace, and version components are optional.
#[derive(PartialEq, Eq, Clone, Debug, Hash)]
pub struct NamedPackageIdent {
    pub registry: Option<String>,
    pub namespace: Option<String>,
    pub name: String,
    pub tag: Option<Tag>,
}

impl NamedPackageIdent {
    pub fn try_from_full_name_and_version(
        full_name: &str,
        version: &str,
    ) -> Result<Self, PackageParseError> {
        let (namespace, name) = match full_name.split_once('/') {
            Some((ns, name)) => (Some(ns.to_owned()), name.to_owned()),
            None => (None, full_name.to_owned()),
        };

        let tag = version.parse::<Tag>()?;
        if matches!(tag, Tag::Named(_)) {
            let error = version.parse::<VersionReq>().unwrap_err();
            return Err(PackageParseError::new(version, error.to_string()));
        }

        Ok(Self {
            registry: None,
            namespace,
            name,
            tag: Some(tag),
        })
    }

    pub fn tag_str(&self) -> Option<String> {
        self.tag.as_ref().map(|x| x.to_string())
    }

    /// Namespaced name.
    ///
    /// Eg: "namespace/name"
    pub fn full_name(&self) -> String {
        if let Some(ns) = &self.namespace {
            format!("{}/{}", ns, self.name)
        } else {
            self.name.clone()
        }
    }

    pub fn version_opt(&self) -> Option<&VersionReq> {
        self.tag.as_ref().and_then(Tag::as_version_req)
    }

    /// Returns a SemVer requirement, dropping build metadata from an exact build pin.
    pub fn version_or_default(&self) -> VersionReq {
        match &self.tag {
            Some(Tag::VersionReq(v)) => v.clone(),
            Some(Tag::ExactBuild(v)) => exact_release_requirement(v),
            Some(Tag::Named(_)) | None => VersionReq::STAR,
        }
    }

    /// Checks whether the version meets this ident's version constraint.
    ///
    /// No version or a named tag means `*`, so prereleases only match when requested.
    pub fn matches_version(&self, version: &Version) -> bool {
        match &self.tag {
            Some(Tag::VersionReq(req)) => req.matches(version),
            Some(Tag::ExactBuild(v)) => v.as_ref() == version,
            Some(Tag::Named(_)) | None => VersionReq::STAR.matches(version),
        }
    }

    /// Returns the release or build pinned by this ident.
    pub fn exact_version(&self) -> Option<Version> {
        match &self.tag {
            Some(Tag::ExactBuild(v)) => Some(v.as_ref().clone()),
            Some(Tag::VersionReq(req)) => {
                let [comparator] = req.comparators.as_slice() else {
                    return None;
                };
                if comparator.op != Op::Exact {
                    return None;
                }
                Some(Version {
                    major: comparator.major,
                    minor: comparator.minor?,
                    patch: comparator.patch?,
                    pre: comparator.pre.clone(),
                    build: BuildMetadata::EMPTY,
                })
            }
            Some(Tag::Named(_)) | None => None,
        }
    }

    /// Returns the version argument for registry lookups and package URLs.
    /// Exact pins are sent bare because the registry treats `=X.Y.Z` as a range that skips yanks.
    pub fn version_selector(&self) -> Option<String> {
        self.exact_version()
            .map(|version| version.to_string())
            .or_else(|| {
                self.version_opt()
                    .filter(|req| **req != VersionReq::STAR)
                    .map(ToString::to_string)
            })
    }

    pub fn registry_url(&self) -> Result<Option<url::Url>, PackageParseError> {
        let Some(reg) = &self.registry else {
            return Ok(None);
        };

        let reg = if !reg.starts_with("http://") && !reg.starts_with("https://") {
            format!("https://{reg}")
        } else {
            reg.clone()
        };

        url::Url::parse(&reg)
            .map_err(|e| PackageParseError::new(reg, e.to_string()))
            .map(Some)
    }

    /// Build the ident for a package.
    ///
    /// Format: `NAMESPACE/NAME@tag`
    /// where the namespace and tag components are optional.
    pub fn build_identifier(&self) -> String {
        let mut ident = if let Some(ns) = &self.namespace {
            format!("{}/{}", ns, self.name)
        } else {
            self.name.to_string()
        };

        if let Some(tag) = &self.tag {
            ident.push('@');
            // Writing to a string only fails on memory allocation errors.
            write!(&mut ident, "{tag}").unwrap();
        }
        ident
    }

    pub fn build(&self) -> String {
        let mut out = String::new();
        if let Some(url) = &self.registry {
            // NOTE: writing to a String can only fail on allocation errors.
            write!(&mut out, "{url}").unwrap();

            if !out.ends_with('/') {
                out.push(':');
            }
        }
        if let Some(ns) = &self.namespace {
            out.push_str(ns);
            out.push('/');
        }
        out.push_str(&self.name);
        if let Some(tag) = &self.tag {
            out.push('@');
            // Writing to a string only fails on memory allocation errors.
            write!(&mut out, "{tag}").unwrap();
        }

        out
    }

    /// Returns true if this ident matches the given package id.
    ///
    /// Semver constraints are matched against the package id's version.
    pub fn matches_id(&self, id: &NamedPackageId) -> bool {
        self.full_name() == id.full_name
            && match &self.tag {
                Some(Tag::Named(tag)) => tag == &id.version.to_string(),
                _ => self.matches_version(&id.version),
            }
    }
}

impl From<NamedPackageId> for NamedPackageIdent {
    fn from(value: NamedPackageId) -> Self {
        let (namespace, name) = match value.full_name.split_once('/') {
            Some((ns, name)) => (Some(ns.to_owned()), name.to_owned()),
            None => (None, value.full_name),
        };

        let tag = if value.version.build.is_empty() {
            Tag::VersionReq(exact_release_requirement(&value.version))
        } else {
            Tag::ExactBuild(Box::new(value.version))
        };

        Self {
            registry: None,
            namespace,
            name,
            tag: Some(tag),
        }
    }
}

fn exact_release_requirement(version: &Version) -> VersionReq {
    VersionReq {
        comparators: vec![Comparator {
            op: Op::Exact,
            major: version.major,
            minor: Some(version.minor),
            patch: Some(version.patch),
            pre: version.pre.clone(),
        }],
    }
}

impl std::str::FromStr for NamedPackageIdent {
    type Err = PackageParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (rest, tag_opt) = value
            .trim()
            .rsplit_once('@')
            .map(|(x, y)| (x, if y.is_empty() { None } else { Some(y) }))
            .unwrap_or((value, None));

        let tag = if let Some(v) = tag_opt.filter(|x| !x.is_empty()) {
            Some(Tag::from_str(v)?)
        } else {
            None
        };

        let (rest, name) = if let Some((r, n)) = rest.rsplit_once('/') {
            (r, n)
        } else {
            ("", rest)
        };

        let name = name.trim();
        if name.is_empty() {
            return Err(PackageParseError::new(value, "package name is required"));
        }

        let (rest, namespace) = if rest.is_empty() {
            ("", None)
        } else {
            let (rest, ns) = rest.rsplit_once(':').unwrap_or(("", rest));

            let ns = ns.trim();

            if ns.is_empty() {
                return Err(PackageParseError::new(value, "namespace can not be empty"));
            }
            (rest, Some(ns.to_string()))
        };

        let rest = rest.trim();
        let registry = if rest.is_empty() {
            None
        } else {
            Some(rest.to_string())
        };

        Ok(Self {
            registry,
            namespace,
            name: name.to_string(),
            tag,
        })
    }
}

impl std::fmt::Display for NamedPackageIdent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.build())
    }
}

impl serde::Serialize for NamedPackageIdent {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::ser::Serializer,
    {
        self.to_string().serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for NamedPackageIdent {
    fn deserialize<D>(deserializer: D) -> Result<NamedPackageIdent, D::Error>
    where
        D: serde::de::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        Self::from_str(&s).map_err(serde::de::Error::custom)
    }
}

impl schemars::JsonSchema for NamedPackageIdent {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("NamedPackageIdent")
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        String::json_schema(generator)
    }

    fn inline_schema() -> bool {
        false
    }

    fn schema_id() -> Cow<'static, str> {
        Self::schema_name()
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use crate::package::PackageParseError;

    use super::*;

    #[test]
    fn test_parse_webc_ident() {
        // Success cases.

        assert_eq!(
            NamedPackageIdent::from_str("ns/name").unwrap(),
            NamedPackageIdent {
                registry: None,
                namespace: Some("ns".to_string()),
                name: "name".to_string(),
                tag: None,
            }
        );

        assert_eq!(
            NamedPackageIdent::from_str("ns/name@").unwrap(),
            NamedPackageIdent {
                registry: None,
                namespace: Some("ns".to_string()),
                name: "name".to_string(),
                tag: None,
            },
            "empty tag should be parsed as None"
        );

        assert_eq!(
            NamedPackageIdent::from_str("ns/name@tag").unwrap(),
            NamedPackageIdent {
                registry: None,
                namespace: Some("ns".to_string()),
                name: "name".to_string(),
                tag: Some(Tag::Named("tag".to_string())),
            }
        );

        assert_eq!(
            NamedPackageIdent::from_str("reg.com:ns/name").unwrap(),
            NamedPackageIdent {
                registry: Some("reg.com".to_string()),
                namespace: Some("ns".to_string()),
                name: "name".to_string(),
                tag: None,
            }
        );

        assert_eq!(
            NamedPackageIdent::from_str("reg.com:ns/name@tag").unwrap(),
            NamedPackageIdent {
                registry: Some("reg.com".to_string()),
                namespace: Some("ns".to_string()),
                name: "name".to_string(),
                tag: Some(Tag::Named("tag".to_string())),
            }
        );

        assert_eq!(
            NamedPackageIdent::from_str("reg.com:ns/name").unwrap(),
            NamedPackageIdent {
                registry: Some("reg.com".to_string()),
                namespace: Some("ns".to_string()),
                name: "name".to_string(),
                tag: None,
            }
        );

        assert_eq!(
            NamedPackageIdent::from_str("reg.com:ns/name@tag").unwrap(),
            NamedPackageIdent {
                registry: Some("reg.com".to_string()),
                namespace: Some("ns".to_string()),
                name: "name".to_string(),
                tag: Some(Tag::Named("tag".to_string())),
            }
        );

        assert_eq!(
            NamedPackageIdent::from_str("reg.com:ns/name").unwrap(),
            NamedPackageIdent {
                registry: Some("reg.com".to_string()),
                namespace: Some("ns".to_string()),
                name: "name".to_string(),
                tag: None,
            }
        );

        assert_eq!(
            NamedPackageIdent::from_str("reg.com:ns/name@tag").unwrap(),
            NamedPackageIdent {
                registry: Some("reg.com".to_string()),
                namespace: Some("ns".to_string()),
                name: "name".to_string(),
                tag: Some(Tag::Named("tag".to_string())),
            }
        );

        // Failure cases.

        assert_eq!(
            NamedPackageIdent::from_str("alpha").unwrap(),
            NamedPackageIdent {
                registry: None,
                namespace: None,
                name: "alpha".to_string(),
                tag: None,
            },
        );

        assert_eq!(
            NamedPackageIdent::from_str(""),
            Err(PackageParseError::new("", "package name is required"))
        );
    }

    #[test]
    fn test_build_metadata_pins_an_exact_build() {
        let ident = NamedPackageIdent::from_str("ns/name@1.2.3+wasix.2").unwrap();
        let mut id = NamedPackageId {
            full_name: "ns/name".to_string(),
            version: "1.2.3+wasix.2".parse().unwrap(),
        };

        assert_eq!(ident.to_string(), "ns/name@1.2.3+wasix.2");
        assert!(ident.matches_id(&id));
        id.version = "1.2.3+wasix.11".parse().unwrap();
        assert!(!ident.matches_id(&id));
    }

    #[test]
    fn test_reject_build_metadata_in_version_req() {
        // Build metadata silently drops out of a `VersionReq`, so it must be rejected.
        assert!(
            Tag::from_str("^1.2.3+rel.1").is_err(),
            "build metadata must be rejected in a version requirement"
        );
        assert!(
            NamedPackageIdent::from_str("ns/name@^1.2.3+rel.1").is_err(),
            "a package ident with build metadata in a range must be rejected"
        );

        // A plain version requirement (no build metadata) still parses.
        assert_eq!(
            NamedPackageIdent::from_str("ns/name@1.2.3").unwrap().tag,
            Some(Tag::VersionReq(VersionReq::from_str("1.2.3").unwrap())),
        );

        // A `+` in a string that is not a valid version requirement still parses as a named tag.
        assert_eq!(
            Tag::from_str("my+tag").unwrap(),
            Tag::Named("my+tag".to_string()),
        );

        // The rejection also surfaces through `PackageSource`, with the specific
        // message rather than a generic "invalid package ident" error.
        let err = crate::package::PackageSource::from_str("ns/name@^1.2.3+rel.1")
            .expect_err("build metadata must be rejected via PackageSource too");
        assert!(
            err.to_string().contains("build metadata"),
            "user-facing error should explain the build metadata problem, got: {err}"
        );
    }

    #[test]
    fn test_exact_version_only_for_exact_pins() {
        for (selector, exact) in [
            ("=3.12.1", Some("3.12.1")),
            ("1.2.3+wasix.2", Some("1.2.3+wasix.2")),
            ("=3.12", None),
            ("3.12.1", None),
            (">=3.12.1, <4", None),
        ] {
            let ident: NamedPackageIdent = format!("ns/pkg@{selector}").parse().unwrap();
            assert_eq!(
                ident
                    .exact_version()
                    .map(|version| version.to_string())
                    .as_deref(),
                exact,
                "{selector}",
            );
        }
    }

    #[test]
    fn test_version_selector_sends_exact_pins_bare() {
        for (input, selector) in [
            ("ns/pkg", None),
            ("ns/pkg@latest", None),
            ("ns/pkg@1.2.3", Some("^1.2.3")),
            ("ns/pkg@=1.2.3", Some("1.2.3")),
            ("ns/pkg@1.2.3+wasix.2", Some("1.2.3+wasix.2")),
            ("ns/pkg@>=1, <2", Some(">=1, <2")),
        ] {
            let ident: NamedPackageIdent = input.parse().unwrap();
            assert_eq!(ident.version_selector().as_deref(), selector, "{input}");
        }
    }

    #[test]
    fn test_package_id_with_build_metadata_converts_to_an_exact_build() {
        let id = NamedPackageId::try_new("ns/pkg", "1.0.0+wasix.2").unwrap();
        let ident = NamedPackageIdent::from(id.clone());
        assert_eq!(ident.tag, Some(Tag::ExactBuild(Box::new(id.version))));
        assert_eq!(
            ident,
            NamedPackageIdent::try_from_full_name_and_version("ns/pkg", "1.0.0+wasix.2").unwrap(),
        );

        let bare = NamedPackageIdent::from(NamedPackageId::try_new("ns/pkg", "1.0.0").unwrap());
        assert_eq!(bare.tag, Some(Tag::VersionReq("=1.0.0".parse().unwrap())));
    }

    #[test]
    fn test_serde_serialize_package_ident_with_repo() {
        // Serialize
        let ident = NamedPackageIdent {
            registry: Some("wapm.io".to_string()),
            namespace: Some("ns".to_string()),
            name: "name".to_string(),
            tag: None,
        };

        let raw = serde_json::to_string(&ident).unwrap();
        assert_eq!(raw, "\"wapm.io:ns/name\"");

        let ident2 = serde_json::from_str::<NamedPackageIdent>(&raw).unwrap();
        assert_eq!(ident, ident2);
    }

    #[test]
    fn test_serde_serialize_webc_str_ident_without_repo() {
        // Serialize
        let ident = NamedPackageIdent {
            registry: None,
            namespace: Some("ns".to_string()),
            name: "name".to_string(),
            tag: None,
        };

        let raw = serde_json::to_string(&ident).unwrap();
        assert_eq!(raw, "\"ns/name\"");

        let ident2 = serde_json::from_str::<NamedPackageIdent>(&raw).unwrap();
        assert_eq!(ident, ident2);
    }

    #[test]
    fn test_named_package_ident_matches_id() {
        assert!(
            NamedPackageIdent::from_str("ns/name")
                .unwrap()
                .matches_id(&NamedPackageId::try_new("ns/name", "0.1.0").unwrap())
        );

        assert!(
            NamedPackageIdent::from_str("ns/name")
                .unwrap()
                .matches_id(&NamedPackageId::try_new("ns/name", "1.0.1").unwrap())
        );

        assert!(
            NamedPackageIdent::from_str("ns/name@1")
                .unwrap()
                .matches_id(&NamedPackageId::try_new("ns/name", "1.0.1").unwrap())
        );

        assert!(
            !NamedPackageIdent::from_str("ns/name@2")
                .unwrap()
                .matches_id(&NamedPackageId::try_new("ns/name", "1.0.1").unwrap())
        );

        let prerelease = NamedPackageId::try_new("ns/name", "2.0.0-rc.1").unwrap();
        for ident in ["ns/name", "ns/name@latest"] {
            assert!(
                !NamedPackageIdent::from_str(ident)
                    .unwrap()
                    .matches_id(&prerelease)
            );
        }
        assert!(
            NamedPackageIdent::from_str("ns/name@2.0.0-rc.1")
                .unwrap()
                .matches_id(&prerelease)
        );
    }
}
