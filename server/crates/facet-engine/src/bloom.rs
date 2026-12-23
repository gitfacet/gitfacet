//! Optional Git commit-graph changed-path filters (gitformat-commit-graph).
//! Only negative answers are useful. Any unsupported or damaged data is a miss.
use gitacl_core::{Oid, PeriodRule};
use std::path::Path;

#[derive(Default)]
pub(crate) struct Filters(Vec<Layer>);

struct Layer {
    oids: Vec<[u8; 20]>,
    ends: Vec<usize>,
    bits: Vec<u8>,
    hashes: u32,
}

fn number(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?))
}

/// Bit read by hash `i` in a filter of `len` bytes. `len` is not zero.
fn bit_position(a: u32, b: u32, i: u32, len: usize) -> usize {
    a.wrapping_add(i.wrapping_mul(b)) as usize % (8 * len)
}

impl Layer {
    fn read(path: &Path) -> Option<Self> {
        // Keep the optional accelerator bounded even for untrusted graph sizes.
        if path.metadata().ok()?.len() > 128 << 20 {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        let (data, trailer) = bytes.split_at_checked(bytes.len().checked_sub(20)?)?;
        if data.get(..6)? != b"CGPH\x01\x01" {
            return None;
        }
        let mut digest = gix::hash::hasher(gix::hash::Kind::Sha1);
        digest.update(data);
        if digest.try_finalize().ok()?.as_bytes() != trailer {
            return None;
        }
        let table = data.get(8..8 + (*data.get(6)? as usize + 1) * 12)?;
        let chunk = |name: &[u8; 4]| {
            let row = table
                .as_chunks::<12>()
                .0
                .iter()
                .position(|row| row[..4] == name[..])?;
            let offset =
                |i| usize::try_from(u64::from_be_bytes(table.get(i..i + 8)?.try_into().ok()?)).ok();
            data.get(offset(row * 12 + 4)?..offset(row * 12 + 16)?)
        };
        let ids = chunk(b"OIDL")?;
        let index = chunk(b"BIDX")?;
        let bloom = chunk(b"BDAT")?;
        let version = number(bloom)?;
        let hashes = number(bloom.get(4..)?)?;
        if !matches!(version, 1 | 2)
            || !(1..=16).contains(&hashes)
            || number(bloom.get(8..)?)? == 0
            || ids.len() % 20 != 0
            || index.len() != ids.len() / 20 * 4
        {
            return None;
        }
        let bits = bloom.get(12..)?.to_vec();
        let ends: Vec<_> = index
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&v| u32::from_be_bytes(v) as usize)
            .collect();
        let oids = ids.as_chunks::<20>().0.to_vec();
        Self::from_parts(oids, ends, bits, hashes)
    }

    fn from_parts(
        oids: Vec<[u8; 20]>,
        ends: Vec<usize>,
        bits: Vec<u8>,
        hashes: u32,
    ) -> Option<Self> {
        if oids.len() != ends.len()
            || !(1..=16).contains(&hashes)
            || ends.last().copied()? != bits.len()
            || !ends.is_sorted()
            || ends.iter().any(|end| *end > bits.len())
        {
            return None;
        }
        Some(Self {
            oids,
            ends,
            bits,
            hashes,
        })
    }

    fn excludes(&self, commit: Oid, paths: &Paths) -> Option<bool> {
        let i = self.oids.binary_search(&commit.0).ok()?;
        if self.hashes == 0 || i >= self.ends.len() {
            return None;
        }
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        let end = self.ends[i];
        if start > end || end > self.bits.len() {
            return None;
        }
        let filter = self
            .bits
            .get(start..end)
            .filter(|filter| !filter.is_empty())?;
        if matches!(filter, [] | [0] | [255]) {
            return Some(false);
        }
        Some(paths.0.iter().all(|&(a, b)| {
            (0..self.hashes).any(|i| {
                let bit = bit_position(a, b, i, filter.len());
                filter[bit / 8] & (1 << (bit % 8)) == 0
            })
        }))
    }
}

impl Filters {
    pub(crate) fn load(repo: &Path) -> Self {
        let info = repo.join("objects/info");
        if let Some(graph) = Layer::read(&info.join("commit-graph")) {
            return Self(vec![graph]);
        }
        let dir = info.join("commit-graphs");
        let Ok(chain) = std::fs::read_to_string(dir.join("commit-graph-chain")) else {
            return Self::default();
        };
        let mut layers = Vec::new();
        let mut budget = 128 << 20;
        for hash in chain.lines().rev().take(64) {
            if hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let file = dir.join(format!("graph-{hash}.graph"));
            let Ok(size) = file.metadata().map(|m| m.len()) else {
                continue;
            };
            if size > budget {
                break;
            }
            budget -= size;
            if let Some(layer) = Layer::read(&file) {
                layers.push(layer);
            }
        }
        Self(layers)
    }

    pub(crate) fn excludes(&self, commit: Oid, paths: &Paths) -> bool {
        self.0
            .iter()
            .find_map(|layer| layer.excludes(commit, paths))
            .unwrap_or(false)
    }
}

pub(crate) struct Paths(Vec<(u32, u32)>);

impl Paths {
    pub(crate) fn new(rule: &PeriodRule) -> Option<Self> {
        // Git inserts the changed path and each ancestor directory without a
        // trailing slash. Raw string prefixes (including root) have no such key.
        if rule.include_dirs.iter().any(|d| !d.ends_with('/')) {
            return None;
        }
        let key = |path: &str| {
            (
                murmur(path.as_bytes(), 0x293a_e76f),
                murmur(path.as_bytes(), 0x7e64_6e2c),
            )
        };
        let mut paths = Vec::new();
        for path in rule.include_dirs.iter().chain(&rule.include_files) {
            let path = path.trim_matches('/');
            // Historical v1 filters depend on the platform signedness of char.
            if path.is_empty() || !path.is_ascii() {
                return None;
            }
            paths.push(key(path));
        }
        if paths.is_empty() {
            return None;
        }
        // The root `.permissions` says whether symbolic links are projected: a commit that only
        // changes it can still change the facet of someone who cannot read it.
        paths.push(key(".permissions"));
        Some(Self(paths))
    }
}

// Git's bloom.c uses MurmurHash3_x86_32 and double hashing with u32 overflow.
fn murmur(path: &[u8], mut h: u32) -> u32 {
    let mix = |x: u32| {
        x.wrapping_mul(0xcc9e_2d51)
            .rotate_left(15)
            .wrapping_mul(0x1b87_3593)
    };
    let (chunks, remainder) = path.as_chunks::<4>();
    for chunk in chunks {
        h ^= mix(u32::from_le_bytes(*chunk));
        h = h.rotate_left(13).wrapping_mul(5).wrapping_add(0xe654_6b64);
    }
    let mut tail = [0; 4];
    tail[..remainder.len()].copy_from_slice(remainder);
    h ^= mix(u32::from_le_bytes(tail)) ^ path.len() as u32;
    h = (h ^ (h >> 16)).wrapping_mul(0x85eb_ca6b);
    h = (h ^ (h >> 13)).wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn git_hashes_ancestor_directories_and_sentinels_are_not_proof() {
        let tmp = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .current_dir(tmp.path())
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{:?}", out.stderr);
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        std::fs::create_dir_all(tmp.path().join("one/two")).unwrap();
        std::fs::write(tmp.path().join("one/two/file"), "first").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "root"]);
        std::fs::write(tmp.path().join("one/two/file"), "second").unwrap();
        git(&["commit", "-qam", "edit"]);
        let edit = Oid::from_hex(&git(&["rev-parse", "HEAD"])).unwrap();
        git(&["commit", "--allow-empty", "-qm", "empty"]);
        let empty = Oid::from_hex(&git(&["rev-parse", "HEAD"])).unwrap();
        for n in 0..520 {
            std::fs::write(tmp.path().join(n.to_string()), "x").unwrap();
        }
        git(&["add", "."]);
        git(&["commit", "-qm", "overflow"]);
        let overflow = Oid::from_hex(&git(&["rev-parse", "HEAD"])).unwrap();
        git(&[
            "commit-graph",
            "write",
            "--reachable",
            "--changed-paths",
            "--split",
        ]);
        let repo = tmp.path().join(".git");
        let filters = Filters::load(&repo);
        let paths = |path: &str| {
            Paths::new(&PeriodRule {
                rule_id: gitacl_core::Sha256([0; 32]),
                start_main: None,
                include_dirs: vec![path.into()],
                include_files: vec![],
                exclude_paths: vec![],
                history_no_splice: false,
            })
        };
        assert!(paths("").is_none());
        assert!(paths("raw").is_none());
        for path in ["one/", "one/two/", "one/two/file/"] {
            assert!(!filters.excludes(edit, &paths(path).unwrap()));
        }
        let hidden = paths("other/").unwrap();
        assert!(filters.excludes(edit, &hidden));
        for commit in [empty, overflow, Oid::ZERO] {
            assert!(!filters.excludes(commit, &hidden));
        }
        let graph = std::fs::read_dir(repo.join("objects/info/commit-graphs"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|ext| ext == "graph"))
            .unwrap();
        let mut bytes = std::fs::read(&graph).unwrap();
        bytes.pop();
        std::fs::remove_file(&graph).unwrap();
        std::fs::write(graph, bytes).unwrap();
        assert!(!Filters::load(&repo).excludes(edit, &hidden));
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(24)]
    fn kani_bloom_indices_in_bounds_and_conservative_on_malformed() {
        let bit_len = 1 + kani::any::<usize>() % 8;
        let hashes = kani::any::<u8>() % 5;
        let h1 = kani::any::<u64>();
        let h2 = kani::any::<u64>();
        let end_a = kani::any::<usize>();
        let end_b = kani::any::<usize>();
        let paths = Paths(vec![(h1 as u32, h2 as u32)]);
        let mut bits = vec![0; 8];
        bits.truncate(bit_len);
        let layer = Layer::from_parts(
            vec![[0; 20], [1; 20]],
            vec![end_a, end_b],
            bits,
            hashes as u32,
        );
        let malformed = hashes == 0 || end_a > end_b || end_b != bit_len || end_a == 0;
        kani::cover!(malformed);
        kani::cover!(!malformed);
        match layer {
            None => assert!(malformed),
            Some(layer) if malformed => assert!(layer.excludes(Oid::ZERO, &paths).is_none()),
            Some(layer) => assert!(layer.excludes(Oid::ZERO, &paths).is_some()),
        }
    }

    #[kani::proof]
    #[kani::unwind(3)]
    fn kani_bloom_position_in_bounds() {
        let len = 1 + kani::any::<usize>() % 8;
        let (a, b, i) = (kani::any::<u32>(), kani::any::<u32>(), kani::any::<u32>());
        let bit = bit_position(a, b, i, len);
        kani::cover!(bit / 8 == len - 1);
        assert!(bit / 8 < len);
    }
}
