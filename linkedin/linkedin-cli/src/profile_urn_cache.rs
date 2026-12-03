//! On-disk cache of vanity slug -> `fsd_profile` URN lookups.
//!
//! `resolve_profile_urn` costs 1 to 4 requests per call, each at least a
//! second under the client throttle, and `profile posts` asks for the same
//! slugs every day. The cache lives next to the session file as
//! `profile_urns.json`.
//!
//! Read paths only. A member can change their slug and someone else can
//! claim the old one; the cached URN then still exists, so nothing returns
//! a 404 to flag it. Reading the old owner's posts is a nuisance. Sending
//! them a DM or an invite is not, so `messages send` and
//! `connections invite` keep resolving fresh.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use linkedin_api::client::LinkedInClient;
use linkedin_api::error::Error;
use linkedin_api::urn::ProfileUrn;

use crate::error::CliResult;
use crate::session::session_dir;

const CACHE_FILE: &str = "profile_urns.json";

/// Slug -> URN entries backed by one JSON object on disk.
#[derive(Debug, Default)]
struct ProfileUrnCache {
    path: PathBuf,
    entries: BTreeMap<String, String>,
}

impl ProfileUrnCache {
    /// Load the cache at `path`. A missing file is an empty cache; an
    /// unreadable or malformed one is reported on stderr and also treated as
    /// empty, so a broken cache file costs requests, never a failed command.
    fn load(path: PathBuf) -> Self {
        let entries = match std::fs::read_to_string(&path) {
            Ok(data) => serde_json::from_str(&data).unwrap_or_else(|e| {
                eprintln!("warning: ignoring malformed {}: {e}", path.display());
                BTreeMap::new()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => {
                eprintln!("warning: could not read {}: {e}", path.display());
                BTreeMap::new()
            }
        };
        Self { path, entries }
    }

    fn get(&self, key: &CacheKey) -> Option<ProfileUrn> {
        self.entries
            .get(&key.0)
            .map(|urn| ProfileUrn::from(urn.as_str()))
    }

    fn insert(&mut self, key: &CacheKey, urn: &ProfileUrn) {
        self.entries.insert(key.0.clone(), urn.as_str().to_string());
    }

    /// Remove the entry; `true` when there was one.
    fn remove(&mut self, key: &CacheKey) -> bool {
        self.entries.remove(&key.0).is_some()
    }

    /// Write the cache back. Failures are reported on stderr and swallowed:
    /// no command should fail because it could not update a cache.
    fn save(&self) {
        if let Err(e) = write_private(&self.path, &self.entries) {
            eprintln!("warning: could not write {}: {e}", self.path.display());
        }
    }
}

/// Normalised cache key: LinkedIn vanity slugs are case-insensitive.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey(String);

impl CacheKey {
    fn of(slug: &str) -> Self {
        Self(slug.trim().to_ascii_lowercase())
    }
}

/// Write `entries` as pretty JSON with mode 0600 on Unix, matching the
/// session file it sits next to.
fn write_private(path: &Path, entries: &BTreeMap<String, String>) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(entries)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// A resolved URN plus what is needed to drop it again if it turns out stale.
pub struct ResolvedProfile {
    cache: ProfileUrnCache,
    key: CacheKey,
    urn: ProfileUrn,
    from_cache: bool,
}

impl ResolvedProfile {
    pub fn urn(&self) -> &ProfileUrn {
        &self.urn
    }

    /// Pass `result` through unchanged. When it is an HTTP 404 and the URN
    /// came from the cache, drop the entry so the next run resolves fresh.
    pub fn forget_if_stale<T>(&mut self, result: Result<T, Error>) -> Result<T, Error> {
        if self.from_cache && is_not_found(&result) {
            self.forget();
        }
        result
    }

    /// Drop this slug's entry and write the cache back.
    fn forget(&mut self) {
        if !self.cache.remove(&self.key) {
            return;
        }
        self.cache.save();
        eprintln!(
            "Cached profile URN {} returned 404; dropped it from the cache. \
             Run the command again to resolve the slug fresh.",
            self.urn
        );
    }
}

fn is_not_found<T>(result: &Result<T, Error>) -> bool {
    matches!(result, Err(Error::Api { status: 404, .. }))
}

/// Resolve `slug` through the on-disk cache, falling back to
/// `resolve_profile_urn` and storing what it returns.
pub async fn resolve_profile_urn_cached(
    client: &LinkedInClient,
    slug: &str,
) -> CliResult<ResolvedProfile> {
    let cache = ProfileUrnCache::load(session_dir()?.join(CACHE_FILE));
    resolve_with(cache, CacheKey::of(slug), client, slug).await
}

async fn resolve_with(
    mut cache: ProfileUrnCache,
    key: CacheKey,
    client: &LinkedInClient,
    slug: &str,
) -> CliResult<ResolvedProfile> {
    if let Some(urn) = cache.get(&key) {
        eprintln!("Using cached profile URN for '{slug}'.");
        return Ok(ResolvedProfile {
            cache,
            key,
            urn,
            from_cache: true,
        });
    }
    eprintln!("Resolving profile URN for '{slug}'...");
    let urn = client.resolve_profile_urn(slug).await?;
    cache.insert(&key, &urn);
    cache.save();
    Ok(ResolvedProfile {
        cache,
        key,
        urn,
        from_cache: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const URN: &str = "urn:li:fsd_profile:ACoAABpLDuABLmUpSFZrGfEsqx1VaxQDgNOqQL8";

    /// A cache path no other test uses, under the system temp directory.
    fn scratch_path() -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir()
            .join(format!("li-urn-cache-{}-{n}", std::process::id()))
            .join(CACHE_FILE)
    }

    fn resolved(cache: ProfileUrnCache, from_cache: bool) -> ResolvedProfile {
        ResolvedProfile {
            cache,
            key: CacheKey::of("someone"),
            urn: ProfileUrn::from(URN),
            from_cache,
        }
    }

    fn api_error(status: u16) -> Result<(), Error> {
        Err(Error::Api {
            status,
            body: String::new(),
            correlation_id: None,
        })
    }

    fn cache_with_entry() -> ProfileUrnCache {
        let mut cache = ProfileUrnCache::load(scratch_path());
        cache.insert(&CacheKey::of("someone"), &ProfileUrn::from(URN));
        cache.save();
        cache
    }

    #[test]
    fn missing_file_loads_as_empty() {
        let cache = ProfileUrnCache::load(scratch_path());
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn malformed_file_loads_as_empty() {
        let path = scratch_path();
        write_private(&path, &BTreeMap::new()).unwrap();
        std::fs::write(&path, "not json").unwrap();
        assert!(ProfileUrnCache::load(path).entries.is_empty());
    }

    #[test]
    fn saved_entries_load_back() {
        let path = cache_with_entry().path;
        let reloaded = ProfileUrnCache::load(path);
        assert_eq!(
            reloaded
                .get(&CacheKey::of("someone"))
                .map(|u| u.to_string()),
            Some(URN.to_string())
        );
    }

    #[cfg(unix)]
    #[test]
    fn cache_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let path = cache_with_entry().path;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn keys_ignore_case_and_surrounding_space() {
        assert_eq!(CacheKey::of(" AlindNbrg "), CacheKey::of("alindnbrg"));
    }

    #[test]
    fn a_404_on_a_cached_urn_drops_the_entry_on_disk() {
        let mut profile = resolved(cache_with_entry(), true);
        assert!(profile.forget_if_stale(api_error(404)).is_err());
        let reloaded = ProfileUrnCache::load(profile.cache.path.clone());
        assert!(reloaded.get(&CacheKey::of("someone")).is_none());
    }

    #[test]
    fn other_errors_keep_the_entry() {
        let mut profile = resolved(cache_with_entry(), true);
        let _ = profile.forget_if_stale(api_error(429));
        let _ = profile.forget_if_stale(api_error(500));
        assert!(profile.cache.get(&CacheKey::of("someone")).is_some());
    }

    #[test]
    fn a_404_on_a_freshly_resolved_urn_keeps_the_entry() {
        let mut profile = resolved(cache_with_entry(), false);
        let _ = profile.forget_if_stale(api_error(404));
        assert!(profile.cache.get(&CacheKey::of("someone")).is_some());
    }
}
