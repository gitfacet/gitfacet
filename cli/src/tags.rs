//! `gfct tag`: the tags of `origin` that the signed-in person can see.
//!
//! The gateway already filters what it advertises (ADR-031), so this asks Git for
//! the live list instead of keeping a second, separately authorized path.
use crate::{gitcmd, login::sanitize};
use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use serde::Serialize;
use std::collections::BTreeMap;
use std::process::Stdio;

#[derive(Subcommand)]
pub enum TagCommand {
    /// List the tags of origin that you can see.
    List(ListArgs),
}

#[derive(Args)]
pub struct ListArgs {
    /// Print one machine-readable snapshot.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, PartialEq, Serialize)]
struct Tag {
    name: String,
    /// What the tag ref points to: the tag object of an annotated tag, else the commit.
    oid: String,
    target_oid: String,
    annotated: bool,
}

#[derive(Serialize)]
struct Listing {
    version: u8,
    tags: Vec<Tag>,
}

/// Reads `git ls-remote --tags`: an annotated tag has a second line, `<name>^{}`,
/// with the commit it points to.
fn parse(output: &str) -> Vec<Tag> {
    let mut tags = BTreeMap::<&str, (Option<&str>, Option<&str>)>::new();
    for line in output.lines() {
        let Some((oid, name)) = line.split_once('\t') else {
            continue;
        };
        let Some(name) = name.strip_prefix("refs/tags/") else {
            continue;
        };
        if oid.len() != 40 || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        match name.strip_suffix("^{}") {
            Some(name) => tags.entry(name).or_default().1 = Some(oid),
            None => tags.entry(name).or_default().0 = Some(oid),
        }
    }
    tags.into_iter()
        .filter_map(|(name, (oid, peeled))| {
            let oid = oid?;
            Some(Tag {
                name: name.to_owned(),
                oid: oid.to_owned(),
                target_oid: peeled.unwrap_or(oid).to_owned(),
                annotated: peeled.is_some(),
            })
        })
        .collect()
}

fn list(args: ListArgs) -> Result<()> {
    let root = std::env::current_dir()?;
    let mut cmd = gitcmd::command();
    gitcmd::remote_options(&mut cmd, &root)?;
    // Git explains its own failures (sign-in, network) on stderr.
    let output = cmd
        .args(["ls-remote", "--tags", "origin"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .context("cannot run git")?;
    if !output.status.success() {
        bail!("could not list the tags of origin");
    }
    let tags = parse(std::str::from_utf8(&output.stdout)?);
    if args.json {
        println!("{}", serde_json::to_string(&Listing { version: 1, tags })?);
        return Ok(());
    }
    if tags.is_empty() {
        println!("No visible tags.");
    }
    let width = tags.iter().map(|t| t.name.chars().count()).max();
    for tag in &tags {
        println!(
            "{:width$}  {}  {}",
            sanitize(&tag.name),
            &tag.target_oid[..12],
            if tag.annotated {
                "annotated"
            } else {
                "lightweight"
            },
            width = width.unwrap_or(0),
        );
    }
    Ok(())
}

pub fn run(command: TagCommand) -> Result<()> {
    match command {
        TagCommand::List(args) => list(args),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lightweight_and_annotated_tags_and_ignores_the_rest() {
        let (a, b, c) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
        let output = format!(
            "{a}\trefs/tags/light\n{b}\trefs/tags/rel/1.0\n{c}\trefs/tags/rel/1.0^{{}}\n\
             {a}\trefs/heads/main\nshort\trefs/tags/bad\n{a}\trefs/tags/orphan^{{}}\nnoise\n"
        );
        let tag = |name: &str, oid: &str, target: &str, annotated| Tag {
            name: name.into(),
            oid: oid.into(),
            target_oid: target.into(),
            annotated,
        };
        assert_eq!(
            parse(&output),
            [tag("light", &a, &a, false), tag("rel/1.0", &b, &c, true)]
        );
        assert!(parse("").is_empty());
    }
}
