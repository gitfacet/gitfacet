//! Git fan-out mapping trees backed by the native gix object database.
use crate::EngineError;
use gitacl_core::{Oid, Sha256};
use gix::bstr::ByteSlice;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;

fn gix_oid(oid: Oid) -> gix::ObjectId {
    gix::ObjectId::from_bytes_or_panic(oid.as_bytes())
}
fn core_oid(oid: gix::ObjectId) -> Result<Oid, EngineError> {
    if oid.kind() != gix::hash::Kind::Sha1 {
        return Err(EngineError::CorruptMetadata);
    }
    let mut out = [0u8; 20];
    out.copy_from_slice(oid.as_bytes());
    Ok(Oid(out))
}
fn repo(path: &Path) -> Result<gix::Repository, EngineError> {
    gix::open(path).map_err(|_| EngineError::Internal)
}
fn split_key(hex: &[u8; 40]) -> (&[u8], &[u8]) {
    hex.split_at(2)
}
fn key_parts(key: Oid) -> ([u8; 2], String) {
    let hex = key.hex_digits();
    let (fan, leaf) = split_key(&hex);
    (
        [fan[0], fan[1]],
        String::from_utf8(leaf.to_vec()).expect("hex digits are ASCII"),
    )
}
fn valid_fanout(name: &[u8]) -> bool {
    name.len() == 2 && name.iter().all(|b| b.is_ascii_hexdigit())
}
fn valid_leaf(name: &[u8]) -> bool {
    name.len() == 38 && name.iter().all(|b| b.is_ascii_hexdigit())
}

pub fn lookup(repo_path: &Path, root: Oid, key: Oid) -> Result<Option<Oid>, EngineError> {
    lookup_in(&repo(repo_path)?, root, key)
}

/// [`lookup`] on an open repository, for callers that resolve many keys.
pub fn lookup_in(r: &gix::Repository, root: Oid, key: Oid) -> Result<Option<Oid>, EngineError> {
    let tree = r
        .find_tree(gix_oid(root))
        .map_err(|_| EngineError::CorruptMetadata)?;
    let (fan, leaf) = key_parts(key);
    let Some(fan_entry) = tree.find_entry(std::str::from_utf8(&fan).unwrap()) else {
        return Ok(None);
    };
    if !fan_entry.mode().is_tree() {
        return Err(EngineError::CorruptMetadata);
    };
    let sub = fan_entry
        .id()
        .object()
        .map_err(|_| EngineError::CorruptMetadata)?
        .try_into_tree()
        .map_err(|_| EngineError::CorruptMetadata)?;
    let leaf_entry = sub.find_entry(leaf.as_str());
    let Some(leaf_entry) = leaf_entry else {
        return Ok(None);
    };
    if !leaf_entry.mode().is_blob() || !valid_leaf(leaf_entry.filename().as_bytes()) {
        return Err(EngineError::CorruptMetadata);
    };
    let blob = leaf_entry
        .id()
        .object()
        .map_err(|_| EngineError::CorruptMetadata)?
        .try_into_blob()
        .map_err(|_| EngineError::CorruptMetadata)?;
    if blob.data.len() != 20 {
        return Err(EngineError::CorruptMetadata);
    };
    let mut out = [0; 20];
    out.copy_from_slice(&blob.data);
    Ok(Some(Oid(out)))
}
pub fn lookup_f2m(repo: &Path, root: Oid, key: Oid) -> Result<Option<Oid>, EngineError> {
    lookup(repo, root, key)
}
pub fn lookup_m2f(repo: &Path, root: Oid, key: Oid) -> Result<Option<Oid>, EngineError> {
    lookup(repo, root, key)
}

fn enumerate_tree(
    r: &gix::Repository,
    tree: &gix::ObjectId,
    prefix: &str,
    out: &mut Vec<(Oid, Oid)>,
) -> Result<(), EngineError> {
    let t = r
        .find_tree(*tree)
        .map_err(|_| EngineError::CorruptMetadata)?;
    for e in t
        .decode()
        .map_err(|_| EngineError::CorruptMetadata)?
        .entries
    {
        let name = e.filename.as_bytes();
        if prefix.is_empty() {
            if !valid_fanout(name) || !e.mode.is_tree() {
                return Err(EngineError::CorruptMetadata);
            };
            enumerate_tree(r, &e.oid.to_owned(), &String::from_utf8_lossy(name), out)?;
        } else {
            if !valid_leaf(name) || !e.mode.is_blob() {
                return Err(EngineError::CorruptMetadata);
            };
            let blob = r
                .find_blob(e.oid)
                .map_err(|_| EngineError::CorruptMetadata)?;
            if blob.data.len() != 20 {
                return Err(EngineError::CorruptMetadata);
            };
            let keyhex = format!("{}{}", prefix, String::from_utf8_lossy(name));
            let key = Oid::from_hex(&keyhex).map_err(|_| EngineError::CorruptMetadata)?;
            let mut val = [0; 20];
            val.copy_from_slice(&blob.data);
            out.push((key, Oid(val)));
        }
    }
    Ok(())
}
pub fn enumerate(repo_path: &Path, root: Oid) -> Result<Vec<(Oid, Oid)>, EngineError> {
    let r = repo(repo_path)?;
    let mut out = Vec::new();
    enumerate_tree(&r, &gix_oid(root), "", &mut out)?;
    out.sort_by_key(|x| x.0);
    Ok(out)
}
fn validate_tree_with_repo(
    r: &gix::Repository,
    tree: &gix::ObjectId,
    prefix: &str,
    valid_blobs: &mut std::collections::HashSet<gix::ObjectId>,
) -> Result<(), EngineError> {
    let t = r
        .find_tree(*tree)
        .map_err(|_| EngineError::CorruptMetadata)?;
    for e in t
        .decode()
        .map_err(|_| EngineError::CorruptMetadata)?
        .entries
    {
        let name = e.filename.as_bytes();
        if prefix.is_empty() {
            if !valid_fanout(name) || !e.mode.is_tree() {
                return Err(EngineError::CorruptMetadata);
            }
            validate_tree_with_repo(
                r,
                &e.oid.to_owned(),
                &String::from_utf8_lossy(name),
                valid_blobs,
            )?;
        } else {
            if !valid_leaf(name) || !e.mode.is_blob() {
                return Err(EngineError::CorruptMetadata);
            }
            let leaf_oid = e.oid.to_owned();
            if valid_blobs.contains(&leaf_oid) {
                continue;
            }
            let blob = r
                .find_blob(leaf_oid)
                .map_err(|_| EngineError::CorruptMetadata)?;
            if blob.data.len() != 20 {
                return Err(EngineError::CorruptMetadata);
            }
            valid_blobs.insert(leaf_oid);
        }
    }
    Ok(())
}
pub fn validate_with_repo(
    repo: &gix::Repository,
    root: Oid,
    valid_blobs: &mut std::collections::HashSet<gix::ObjectId>,
) -> Result<(), EngineError> {
    validate_tree_with_repo(repo, &gix_oid(root), "", valid_blobs)
}

/// The mapping roots (`f2m`, `m2f`) known to be complete, per facet. A root names its whole
/// content, so one check per process is enough. A reader that still meets a damaged object
/// calls `clear`, and the next request checks again.
#[derive(Default)]
pub(crate) struct ValidRoots(Mutex<KnownRoots>);

#[derive(Default)]
struct KnownRoots {
    /// Number of calls to `clear`. Work started under an older number proves nothing any more.
    generation: u64,
    facets: HashMap<Sha256, (Oid, Oid)>,
}

impl ValidRoots {
    pub(crate) fn check(
        &self,
        repo: &gix::Repository,
        facet: Sha256,
        f2m: Oid,
        m2f: Oid,
    ) -> Result<(), EngineError> {
        self.check_with(facet, f2m, m2f, || {
            let mut valid_blobs = HashSet::new();
            validate_with_repo(repo, f2m, &mut valid_blobs)?;
            validate_with_repo(repo, m2f, &mut valid_blobs)
        })
    }

    fn check_with(
        &self,
        facet: Sha256,
        f2m: Oid,
        m2f: Oid,
        validate: impl FnOnce() -> Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        let generation = {
            let known = self.0.lock().map_err(|_| EngineError::Internal)?;
            if known.facets.get(&facet) == Some(&(f2m, m2f)) {
                return Ok(());
            }
            known.generation
        };
        validate()?;
        self.insert(generation, facet, f2m, m2f);
        Ok(())
    }

    /// Read it before the objects that `insert` will vouch for.
    pub(crate) fn generation(&self) -> Result<u64, EngineError> {
        let known = self.0.lock().map_err(|_| EngineError::Internal)?;
        Ok(known.generation)
    }

    /// Remember the roots, unless `clear` was called since `generation` was read.
    pub(crate) fn insert(&self, generation: u64, facet: Sha256, f2m: Oid, m2f: Oid) {
        if let Ok(mut known) = self.0.lock() {
            if known.generation != generation {
                return;
            }
            if known.facets.len() >= 4096 {
                known.facets.clear();
            }
            known.facets.insert(facet, (f2m, m2f));
        }
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut known) = self.0.lock() {
            known.generation += 1;
            known.facets.clear();
        }
    }
}

fn lower_oid(current: Oid, candidate: Oid) -> Oid {
    if candidate < current {
        candidate
    } else {
        current
    }
}

fn reduce_updates(updates: &[(Oid, Oid)]) -> BTreeMap<Oid, Oid> {
    let mut reduced = BTreeMap::<Oid, Oid>::new();
    for &(key, value) in updates {
        reduced
            .entry(key)
            .and_modify(|current| {
                *current = lower_oid(*current, value);
            })
            .or_insert(value);
    }
    reduced
}

fn tree_entries(
    r: &gix::Repository,
    id: gix::ObjectId,
) -> Result<Vec<gix::objs::tree::Entry>, EngineError> {
    Ok(r.find_tree(id)
        .map_err(|_| EngineError::CorruptMetadata)?
        .decode()
        .map_err(|_| EngineError::CorruptMetadata)?
        .entries
        .into_iter()
        .map(Into::into)
        .collect())
}
fn entry(name: &str, mode: u32, id: gix::ObjectId) -> gix::objs::tree::Entry {
    gix::objs::tree::Entry {
        mode: gix::objs::tree::EntryMode::try_from(mode).unwrap(),
        filename: gix::bstr::BString::from(name.as_bytes().to_vec()),
        oid: id,
    }
}
fn write_tree(
    r: &gix::Repository,
    mut entries: Vec<gix::objs::tree::Entry>,
) -> Result<gix::ObjectId, EngineError> {
    entries.sort();
    Ok(r.write_object(gix::objs::Tree { entries })
        .map_err(|_| EngineError::Internal)?
        .detach())
}

pub fn stage_mapping_updates(
    repo_path: &Path,
    existing: Option<Oid>,
    updates: &[(Oid, Oid)],
) -> Result<Oid, EngineError> {
    let r = repo(repo_path)?;
    // A fan-in can emit the same facet bytes for several source commits. Mapping publication is
    // commutative, so reduce collisions before touching any tree object and retain the smallest
    // raw source representative. This also makes restarted and incremental projections agree.
    let reduced = reduce_updates(updates);
    let mut buckets: BTreeMap<String, HashMap<Vec<u8>, gix::ObjectId>> = BTreeMap::new();
    let mut bucket_ids: BTreeMap<String, gix::ObjectId> = BTreeMap::new();
    if let Some(root) = existing {
        let rt = r
            .find_tree(gix_oid(root))
            .map_err(|_| EngineError::CorruptMetadata)?;
        for e in rt
            .decode()
            .map_err(|_| EngineError::CorruptMetadata)?
            .entries
        {
            if !valid_fanout(e.filename.as_bytes()) || !e.mode.is_tree() {
                return Err(EngineError::CorruptMetadata);
            }
            let fan = String::from_utf8_lossy(e.filename.as_bytes()).into_owned();
            // Decode existing bucket trees only if an update later touches them.
            bucket_ids.insert(fan, e.oid.to_owned());
        }
    }
    let mut touched = std::collections::BTreeSet::new();
    let mut val_blobs: HashMap<Oid, gix::ObjectId> = HashMap::new();
    for (&key, &val) in &reduced {
        let (fan_bytes, leaf) = key_parts(key);
        let fan = String::from_utf8(fan_bytes.to_vec()).expect("hex digits are ASCII");
        let blob = match val_blobs.entry(val) {
            std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::hash_map::Entry::Vacant(entry) => *entry.insert(
                r.write_blob(val.as_bytes())
                    .map_err(|_| EngineError::Internal)?
                    .detach(),
            ),
        };
        if !buckets.contains_key(&fan) {
            let mut existing_entries = HashMap::new();
            if let Some(&id) = bucket_ids.get(&fan) {
                for e in tree_entries(&r, id)? {
                    existing_entries.insert(e.filename.to_vec(), e.oid);
                }
            }
            buckets.insert(fan.clone(), existing_entries);
        }
        let entries = buckets.get_mut(&fan).expect("bucket inserted above");
        let leaf_bytes = leaf.into_bytes();
        if let Some(&saved_blob) = entries.get(&leaf_bytes) {
            let saved = r
                .find_blob(saved_blob)
                .map_err(|_| EngineError::CorruptMetadata)?;
            if saved.data.len() != 20 {
                return Err(EngineError::CorruptMetadata);
            }
            let mut saved_bytes = [0u8; 20];
            saved_bytes.copy_from_slice(&saved.data);
            if Oid(saved_bytes) <= val {
                continue;
            }
        }
        entries.insert(leaf_bytes, blob);
        touched.insert(fan);
    }
    for fan in touched {
        let map = buckets.remove(&fan).unwrap_or_default();
        if map.is_empty() {
            bucket_ids.remove(&fan);
        } else {
            let entries = map
                .into_iter()
                .map(|(name, id)| gix::objs::tree::Entry {
                    mode: gix::objs::tree::EntryMode::try_from(0o100644).unwrap(),
                    filename: gix::bstr::BString::from(name),
                    oid: id,
                })
                .collect();
            bucket_ids.insert(fan, write_tree(&r, entries)?);
        }
    }
    let roots = bucket_ids
        .into_iter()
        .map(|(fan, id)| entry(&fan, 0o40000, id))
        .collect();
    write_tree(&r, roots).map(|id| core_oid(id).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oid(last: u8) -> Oid {
        let mut bytes = [0; 20];
        bytes[19] = last;
        Oid(bytes)
    }

    #[test]
    fn damage_met_during_a_check_or_a_projection_is_checked_again() {
        let roots = ValidRoots::default();
        let facet = Sha256([1; 32]);
        let check = |validate: &dyn Fn() -> Result<(), EngineError>| {
            roots.check_with(facet, oid(1), oid(2), validate)
        };
        let damaged = || Err(EngineError::CorruptMetadata);

        // A reader meets damage after this check read the object, before it records the roots.
        check(&|| {
            roots.clear();
            Ok(())
        })
        .unwrap();
        assert!(check(&damaged).is_err());

        // The same between the start of a projection and its publication.
        let started = roots.generation().unwrap();
        roots.clear();
        roots.insert(started, facet, oid(1), oid(2));
        assert!(check(&damaged).is_err());

        check(&|| Ok(())).unwrap();
        check(&damaged).expect("known roots are not checked again");
    }

    #[test]
    fn saved_and_new_collisions_reduce_and_both_roots_remain_readable() {
        let dir = tempfile::tempdir().unwrap();
        gix::init_bare(dir.path()).unwrap();
        let key = oid(1);
        let other_key = oid(2);
        let high = oid(9);
        let low = oid(3);
        let value = oid(4);
        let saved_high = stage_mapping_updates(dir.path(), None, &[(key, high)]).unwrap();
        let updated_from_high = stage_mapping_updates(
            dir.path(),
            Some(saved_high),
            &[(key, low), (key, high), (other_key, value)],
        )
        .unwrap();
        assert_eq!(
            enumerate(dir.path(), updated_from_high).unwrap(),
            vec![(key, low), (other_key, value)]
        );

        let saved_low = stage_mapping_updates(dir.path(), None, &[(key, low)]).unwrap();
        let updated_from_low = stage_mapping_updates(
            dir.path(),
            Some(saved_low),
            &[(key, high), (other_key, value)],
        )
        .unwrap();
        assert_eq!(
            enumerate(dir.path(), updated_from_low).unwrap(),
            vec![(key, low), (other_key, value)]
        );
        assert_eq!(updated_from_high, updated_from_low);

        let reverse = stage_mapping_updates(
            dir.path(),
            None,
            &[(high, key), (low, key), (value, other_key)],
        )
        .unwrap();
        assert_eq!(
            enumerate(dir.path(), reverse).unwrap(),
            vec![(low, key), (value, other_key), (high, key)]
        );
    }

    #[test]
    fn lower_oid_returns_one_of_its_inputs() {
        let a = oid(7);
        let b = oid(9);
        let selected = lower_oid(a, b);
        assert!(selected == a || selected == b);
        assert_eq!(selected, a);
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(24)]
    #[kani::solver(kissat)]
    fn kani_fanout_and_lower_oid_algebraic() {
        let a_bytes = kani::any::<[u8; 4]>();
        let b_bytes = kani::any::<[u8; 4]>();
        let c_bytes = kani::any::<[u8; 4]>();
        let make = |bytes: [u8; 4]| {
            let mut out = [0u8; 20];
            out[..4].copy_from_slice(&bytes);
            Oid(out)
        };
        let a = make(a_bytes);
        let b = make(b_bytes);
        let c = make(c_bytes);
        let ab = lower_oid(a, b);
        assert!(ab == a || ab == b);
        kani::cover!(a == b);
        kani::cover!(a != b);
        assert_eq!(lower_oid(a, b), lower_oid(b, a));
        assert_eq!(lower_oid(lower_oid(a, b), c), lower_oid(a, lower_oid(b, c)));
        assert_eq!(lower_oid(a, a), a);
        assert!(ab <= a && ab <= b);
    }

    #[kani::proof]
    #[kani::unwind(41)]
    fn kani_fanout_split_preserves_every_digit() {
        let key = Oid(kani::any());
        let hex = key.hex_digits();
        let (fan, leaf) = split_key(&hex);
        assert_eq!((fan.len(), leaf.len()), (2, 38));
        let i = kani::any::<usize>() % 40;
        let digit = |n: u8| if n < 10 { b'0' + n } else { b'a' + n - 10 };
        let nibble = if i % 2 == 0 {
            key.0[i / 2] >> 4
        } else {
            key.0[i / 2] & 15
        };
        let actual = if i < 2 { fan[i] } else { leaf[i - 2] };
        assert_eq!(actual, digit(nibble));
        kani::cover!(i < 2);
        kani::cover!(i >= 2);
        assert!(valid_fanout(fan) && valid_leaf(leaf));
    }
}
