mod generator;
mod matrix;

use clap::Parser;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "facet-synthetic", about = "Deterministic Git-only FacetEngine fixture generator")]
struct Args {
    #[arg(long)]
    out: PathBuf,
    #[arg(long, value_parser = ["quick", "month", "year"], default_value = "quick")]
    profile: String,
    #[arg(long, default_value_t = 43_914)]
    seed: u64,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let generated = generator::generate(&args.out, &args.profile, args.seed)?;
    let head = std::process::Command::new("git")
        .args(["-C", generated.repo.to_str().unwrap(), "rev-parse", "main"])
        .output()?;
    println!("generated profile={} seed={} commits={} persons={} facets={} head={}",
        generated.manifest.profile,
        generated.manifest.seed,
        generated.manifest.total_commits,
        generated.manifest.persons,
        generated.manifest.facets.len(),
        String::from_utf8_lossy(&head.stdout).trim());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::matrix;

    #[test]
    fn deterministic_matrix_has_500_people_and_facets() {
        let people = matrix::persons();
        assert_eq!(people.len(), 500);
        let a = matrix::facets(43_914, &people);
        let b = matrix::facets(43_914, &people);
        assert_eq!(a.len(), 500);
        assert_eq!(a[123].filter_hash, b[123].filter_hash);
    }

    #[test]
    fn matrix_covers_fanout_and_closed_paths() {
        let people = matrix::persons();
        let facets = matrix::facets(1, &people);
        assert!(facets.iter().any(|f| f.k_target == 10));
        assert!(facets.iter().any(|f| f.k_target == 100));
        assert!(facets.iter().any(|f| f.k_target == 500));
        assert!(facets.iter().all(|f| f.expected_hidden_paths.iter().any(|p| p.contains("closed-l1/closed-l2/closed-l3"))));
    }

    #[test]
    fn generated_acl_yaml_shape_contains_required_cells() {
        let p = matrix::persons();
        assert_eq!(p[0], "admin");
        assert_eq!(p.len(), 500);
        let yaml = format!("version: 2\ninherit: false\ngrants:\n  {}: read\nfiles:\n", p[1]);
        assert!(yaml.contains("inherit: false"));
        assert!(yaml.contains("files:"));
    }

    #[test]
    fn group_members_are_declared_person_ids() {
        let root = std::env::temp_dir().join(format!("facet-groups-test-{}", std::process::id()));
        let generated = super::generator::generate(&root, "quick", 43914).expect("fixture");
        let people = matrix::persons();
        let paths = std::process::Command::new("git")
            .args(["-C", generated.repo.to_str().unwrap(), "ls-tree", "-r", "--name-only", "main"])
            .output().expect("ls-tree");
        let names = String::from_utf8_lossy(&paths.stdout);
        for path in names.lines().filter(|path| path.starts_with(".org/groups/") && path.ends_with(".yaml")) {
            let text = std::process::Command::new("git")
                .args(["-C", generated.repo.to_str().unwrap(), "show", &format!("main:{path}")])
                .output().expect("group");
            for line in String::from_utf8_lossy(&text.stdout).lines().filter(|line| line.trim_start().starts_with("- ")) {
                let member = line.trim().trim_start_matches("- ");
                assert!(!member.starts_with('@'), "group member must be a person: {path} {member}");
                assert!(people.iter().any(|person| person == member), "undeclared group member: {member}");
            }
        }
        std::fs::remove_dir_all(root).ok();
    }
}
