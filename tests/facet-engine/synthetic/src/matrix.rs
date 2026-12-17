use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct FacetSpec {
    pub name: String,
    pub filter_hash: String,
    pub person: String,
    pub target_folder: String,
    pub expected_visible_paths: Vec<String>,
    pub expected_hidden_paths: Vec<String>,
    pub k_target: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct GrantRevokeEvent {
    pub action: String,
    pub k: usize,
    pub target_folder: String,
    pub commit_index: u64,
    pub impacted_facets: usize,
    pub affected_people: Vec<String>,
    pub commit_oid: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MoveEvent {
    pub direction: String,
    pub from: String,
    pub to: String,
    pub commit_index: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Manifest {
    pub format: u32,
    pub seed: u64,
    pub profile: String,
    pub total_commits: u64,
    pub persons: usize,
    pub facets: Vec<FacetSpec>,
    pub grant_revoke_events: Vec<GrantRevokeEvent>,
    pub move_commits: Vec<MoveEvent>,
    pub reassignment_commits: Vec<u64>,
    pub hidden_oids: Vec<String>,
    pub k_target_folders: Vec<String>,
    pub visible_sample_paths: Vec<String>,
    pub hidden_sample_paths: Vec<String>,
    pub secret_markers: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct Profile {
    pub total_commits: u64,
    pub reduced_content: bool,
}

pub fn profile(name: &str) -> Option<Profile> {
    match name {
        "quick" => Some(Profile { total_commits: 2_000, reduced_content: false }),
        "month" => Some(Profile { total_commits: 200_000, reduced_content: false }),
        "year" => Some(Profile { total_commits: 2_000_000, reduced_content: true }),
        _ => None,
    }
}

/// Four independent FNV lanes provide a stable, dependency-free 256-bit namespace identifier.
/// The value is an identifier for the fixture, not a cryptographic authorization primitive.
pub fn stable_hash(seed: u64, name: &str, index: usize) -> String {
    let mut out = String::with_capacity(64);
    for lane in 0..4u64 {
        let mut h = 0xcbf29ce484222325u64 ^ seed.rotate_left((lane * 11) as u32);
        h ^= index as u64;
        for byte in format!("{name}:{lane}").bytes() {
            h ^= byte as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        out.push_str(&format!("{h:016x}"));
    }
    out
}

pub fn persons() -> Vec<String> {
    let mut people = Vec::with_capacity(500);
    people.push("admin".to_string());
    for i in 1..500 {
        people.push(format!("person{i:04}"));
    }
    people
}

pub fn facets(seed: u64, people: &[String]) -> Vec<FacetSpec> {
    (0..500)
        .map(|i| {
            let person = people[i % people.len()].clone();
            let target_folder = format!("facet-{i:03}");
            FacetSpec {
                name: format!("facet-{i:03}"),
                filter_hash: stable_hash(seed, &person, i),
                person,
                target_folder: target_folder.clone(),
                expected_visible_paths: vec![
                    format!("{target_folder}/marker.txt"),
                    "shared-10/public.txt".to_string(),
                ],
                expected_hidden_paths: vec![
                    "closed-l1/closed-l2/closed-l3/secret.txt".to_string(),
                    "hidden-only/secret.txt".to_string(),
                ],
                k_target: match i % 4 {
                    0 => 1,
                    1 => 10,
                    2 => 100,
                    _ => 500,
                },
            }
        })
        .collect()
}
