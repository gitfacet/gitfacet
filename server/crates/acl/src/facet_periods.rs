//! Native, path-oriented period rules derived from the Josh compatibility compiler.
//!
//! The native representation deliberately keeps the ACL compiler as the semantic oracle. Josh
//! filters are parsed only at this boundary, so callers can use exact path predicates without a
//! URL-size limit.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::{Acl, CompileError, Move, PeriodError, RightsHistory};

/// A single native path rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativePeriodRule {
    /// The main commit at which this period starts. `None` is the initial period.
    pub start_main: Option<String>,
    /// Included folders, with a trailing slash. The root folder is represented by `""`.
    pub include_dirs: Vec<String>,
    /// Included files, matched exactly.
    pub include_files: Vec<String>,
    /// Files or folders hidden from an included item.
    pub exclude_paths: Vec<String>,
    /// Whether this rule is part of a no-splice history filter.
    pub history_no_splice: bool,
}

impl NativePeriodRule {
    /// Sorts and deduplicates path lists canonically.
    pub fn normalize(&mut self) {
        self.include_dirs.sort();
        self.include_dirs.dedup();
        self.include_files.sort();
        self.include_files.dedup();
        self.exclude_paths.sort();
        self.exclude_paths.dedup();
    }

    /// Returns whether `path` is visible under this rule using longest-prefix cell precedence.
    pub fn matches_path(&self, path: &str) -> bool {
        self.matches_parts(path, "")
    }

    // Treat base and suffix as a single path so callers can apply the same precedence
    // without constructing a temporary String.
    fn matches_parts(&self, base: &str, suffix: &str) -> bool {
        let len = base.len() + suffix.len();
        let starts_with = |candidate: &str| {
            base.starts_with(candidate)
                || candidate
                    .strip_prefix(base)
                    .is_some_and(|rest| suffix.starts_with(rest))
        };
        let equals = |candidate: &str| candidate.len() == len && starts_with(candidate);
        if self
            .exclude_paths
            .iter()
            .any(|path| equals(path.trim_end_matches('/')))
        {
            return false;
        }
        if self.include_files.iter().any(|file| equals(file)) {
            return true;
        }
        let Some(inc_len) = self
            .include_dirs
            .iter()
            .filter(|dir| starts_with(dir))
            .map(String::len)
            .max()
        else {
            return false;
        };
        !self.exclude_paths.iter().any(|excluded| {
            let prefix = excluded.trim_end_matches('/');
            let n = prefix.len();
            !prefix.is_empty()
                && n < len
                && n + 1 >= inc_len
                && starts_with(prefix)
                && (if n < base.len() {
                    base.as_bytes()[n]
                } else {
                    suffix.as_bytes()[n - base.len()]
                }) == b'/'
        })
    }

    /// Returns whether a fresh child below directory `prefix` (i.e. `"{prefix}/<fresh>"`) can be
    /// visible, without allocating or probing a reserved filename.
    fn dir_allows_fresh_child(&self, prefix: &str) -> bool {
        let Some(inc_len) = self
            .include_dirs
            .iter()
            .filter(|dir| {
                dir.is_empty()
                    || (dir.len() <= prefix.len() && prefix.starts_with(dir.as_str()))
                    || (dir.len() == prefix.len() + 1
                        && dir.as_bytes()[prefix.len()] == b'/'
                        && dir.starts_with(prefix))
            })
            .map(String::len)
            .max()
        else {
            return false;
        };

        !self.exclude_paths.iter().any(|excluded| {
            let ex = excluded.trim_end_matches('/');
            let n = ex.len();
            !ex.is_empty()
                && n + 1 >= inc_len
                && (ex == prefix
                    || (n < prefix.len() && prefix.starts_with(ex) && prefix.as_bytes()[n] == b'/'))
        })
    }

    /// Returns whether a fresh continuation of an `include_dirs` entry `dir` (`"{dir}<fresh>"`)
    /// can be visible. Entries ending with `'/'` require a child under that directory; raw
    /// prefixes without a trailing `'/'` continue within the same path segment, so an exclusion
    /// matching `dir` itself only blocks paths with `'/'` at `dir.len()`.
    fn include_dir_allows_fresh_path(&self, dir: &str) -> bool {
        if let Some(trimmed) = dir.strip_suffix('/') {
            return self.dir_allows_fresh_child(trimmed);
        }
        let Some(inc_len) = self
            .include_dirs
            .iter()
            .filter(|candidate| dir.starts_with(candidate.as_str()))
            .map(String::len)
            .max()
        else {
            return false;
        };
        !self.exclude_paths.iter().any(|excluded| {
            let ex = excluded.trim_end_matches('/');
            let n = ex.len();
            !ex.is_empty()
                && n + 1 >= inc_len
                && n < dir.len()
                && dir.starts_with(ex)
                && dir.as_bytes()[n] == b'/'
        })
    }

    /// Returns whether every possible path below folder `dir` (not the root) is visible: the
    /// folder is included and nothing at or below it is excluded. An exclusion counts even when
    /// a deeper inclusion lifts part of it, or when nothing exists there yet.
    pub fn covers_dir(&self, dir: &str) -> bool {
        self.dir_allows_fresh_child(dir)
            && !self.exclude_paths.iter().any(|excluded| {
                excluded
                    .strip_prefix(dir)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
    }

    /// Returns whether a directory prefix (e.g. `"rh"` or `""` for root) can contain any
    /// visible descendant file or directory.
    pub fn may_have_visible_descendants(&self, dir_prefix: &str) -> bool {
        let prefix = dir_prefix.trim_end_matches('/');
        if prefix.is_empty() {
            return !self.include_dirs.is_empty() || !self.include_files.is_empty();
        }
        let below = |path: &str| {
            path.strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
        };
        self.dir_allows_fresh_child(prefix)
            || self
                .include_dirs
                .iter()
                .any(|dir| below(dir) && self.include_dir_allows_fresh_path(dir))
            || self
                .include_files
                .iter()
                .any(|file| below(file) && self.matches_path(file))
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(8)]
    #[kani::solver(cadical)]
    fn kani_fresh_child_visibility_is_sound_for_exact_exclusions() {
        let include_dir = if kani::any::<bool>() {
            "docs/"
        } else {
            "docs/_"
        };
        let include_dirs = vec![include_dir.to_string()];
        let exclude_paths = vec!["docs/_".to_string()];
        let rule = NativePeriodRule {
            start_main: None,
            include_dirs,
            include_files: Vec::new(),
            exclude_paths,
            history_no_splice: false,
        };
        assert!(!rule.matches_path("docs/_/item"));
        assert!(!rule.matches_path("docs/_"));
        if include_dir == "docs/" {
            assert!(rule.matches_path("docs/z"));
            assert!(rule.may_have_visible_descendants("docs"));
        }
        let fresh_sibling = rule.matches_path("docs/z");
        let has_visible_descendant = rule.may_have_visible_descendants("docs");
        kani::cover!(fresh_sibling);
        kani::cover!(!fresh_sibling);
        kani::cover!(fresh_sibling && has_visible_descendant);
        if fresh_sibling {
            assert!(has_visible_descendant);
        }
    }
}

/// Native equivalent of [`crate::View`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeView {
    pub periods: Vec<NativePeriodRule>,
    pub bounds: Vec<String>,
}

impl Acl {
    /// Compile the current ACL into an exact native path rule.
    pub fn compile_native(&self, user: &str) -> Result<Option<NativePeriodRule>, CompileError> {
        let Some(filter) = self.compile(user)? else {
            return Ok(None);
        };
        parse_filter(&filter, None, false).map_err(|error| match error {
            PeriodError::Compile(error) => error,
            PeriodError::InvalidHead => CompileError::UnsafePath(filter),
            PeriodError::TooLong { .. } => CompileError::UnsafePath(filter),
        })
    }
}

impl RightsHistory {
    /// Compile the rights history into native path rules without Josh's URL length limit.
    pub fn view_native(&self, user: &str) -> Result<Option<NativeView>, PeriodError> {
        native_view_unbounded(self, user)
    }
}

impl NativeView {
    /// Returns true when the view includes the complete repository from its initial period.
    pub fn is_full_view(&self) -> bool {
        self.bounds.is_empty()
            && self.periods.len() == 1
            && self.periods[0].start_main.is_none()
            && !self.periods[0].history_no_splice
            && self.periods[0]
                .include_dirs
                .iter()
                .any(|dir| dir.is_empty())
            && self.periods[0].exclude_paths.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NativeStart {
    Always,
    At(usize),
}

struct NativeCell {
    start: Option<NativeStart>,
    readable: Vec<bool>,
}

#[derive(Default)]
struct NativeTree {
    children: BTreeMap<String, Vec<String>>,
    files: BTreeMap<String, Vec<String>>,
}

#[derive(Debug)]
struct NativeItem {
    include: String,
    excludes: Vec<String>,
}

impl NativeTree {
    fn from_history(history: &RightsHistory) -> Self {
        let mut dirs = BTreeSet::new();
        let mut files = BTreeSet::new();
        dirs.insert(String::new());
        for acl in history
            .states
            .iter()
            .filter_map(|state| state.acl.as_deref())
        {
            for (dir, permissions) in &acl.perms {
                dirs.insert(dir.clone());
                for name in permissions.files.keys() {
                    files.insert((dir.clone(), name.clone()));
                }
            }
        }
        let mut children = BTreeMap::new();
        for dir in dirs.iter().filter(|dir| !dir.is_empty()) {
            let mut parent = crate::parent_dir(dir).to_string();
            while !parent.is_empty() && !dirs.contains(&parent) {
                parent = crate::parent_dir(&parent).to_string();
            }
            children
                .entry(parent)
                .or_insert_with(Vec::new)
                .push(dir.clone());
        }
        let mut by_dir: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (dir, name) in files {
            by_dir.entry(dir).or_default().insert(name);
        }
        Self {
            children,
            files: by_dir
                .into_iter()
                .map(|(dir, names)| (dir, names.into_iter().collect()))
                .collect(),
        }
    }

    fn items(
        &self,
        vis_dir: &impl Fn(&str) -> bool,
        vis_file: &impl Fn(&str) -> bool,
    ) -> Result<Vec<NativeItem>, CompileError> {
        let mut items = Vec::new();
        self.walk("", None, vis_dir, vis_file, &mut items)?;
        Ok(items)
    }

    fn walk(
        &self,
        dir: &str,
        open: Option<usize>,
        vis_dir: &impl Fn(&str) -> bool,
        vis_file: &impl Fn(&str) -> bool,
        items: &mut Vec<NativeItem>,
    ) -> Result<(), CompileError> {
        let current = match (vis_dir(dir), open) {
            (true, Some(index)) => Some(index),
            (true, None) => {
                let include = if dir.is_empty() {
                    String::new()
                } else {
                    format!("{dir}/")
                };
                crate::check_filter_path(&include)?;
                items.push(NativeItem {
                    include,
                    excludes: vec![],
                });
                Some(items.len() - 1)
            }
            (false, Some(index)) => {
                crate::check_filter_path(dir)?;
                items[index].excludes.push(dir.to_string());
                None
            }
            (false, None) => None,
        };
        for name in self.files.get(dir).into_iter().flatten() {
            let path = if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            };
            let visible = vis_file(&path);
            match current {
                Some(index) if !visible => {
                    crate::check_filter_path(&path)?;
                    items[index].excludes.push(path);
                }
                None if visible => {
                    crate::check_filter_path(&path)?;
                    items.push(NativeItem {
                        include: path,
                        excludes: vec![],
                    });
                }
                _ => {}
            }
        }
        for child in self.children.get(dir).into_iter().flatten() {
            self.walk(child, current, vis_dir, vis_file, items)?;
        }
        Ok(())
    }
}

fn readable(history: &RightsHistory, role: impl Fn(&Acl) -> bool) -> Vec<bool> {
    let direct: Vec<Option<bool>> = history
        .states
        .iter()
        .map(|state| state.acl.as_deref().map(&role))
        .collect();
    let mut next_valid = vec![None; direct.len()];
    let mut next = None;
    for index in (0..direct.len()).rev() {
        if let Some(value) = direct[index] {
            next = Some(value);
        }
        next_valid[index] = next;
    }
    let mut previous = None;
    direct
        .iter()
        .enumerate()
        .map(|(index, value)| match value {
            Some(value) => {
                previous = Some(*value);
                *value
            }
            None => previous == Some(true) && next_valid[index] == Some(true),
        })
        .collect()
}

fn cell_start(readable: &[bool], from_root: bool) -> Option<NativeStart> {
    if !*readable.last()? {
        return None;
    }
    let first = readable
        .iter()
        .rposition(|visible| !visible)
        .map_or(0, |index| index + 1);
    Some(if first == 0 && from_root {
        NativeStart::Always
    } else {
        NativeStart::At(first)
    })
}

fn native_move_keys(history: &RightsHistory) -> Vec<((usize, usize), &Move)> {
    let mut output = Vec::with_capacity(history.moves.len());
    let mut previous: Option<(usize, &str)> = None;
    let mut rank = 0;
    for movement in &history.moves {
        let Some(state) = history.states.get(movement.state) else {
            continue;
        };
        let key = if movement.commit == state.commit {
            (movement.state, 0)
        } else {
            match previous {
                Some((state_index, commit))
                    if state_index == movement.state && commit == movement.commit => {}
                Some((state_index, _)) if state_index == movement.state => rank += 1,
                _ => rank = 1,
            }
            previous = Some((movement.state, movement.commit.as_str()));
            (movement.state, rank)
        };
        output.push((key, movement));
    }
    output
}

fn native_view_unbounded(
    history: &RightsHistory,
    user: &str,
) -> Result<Option<NativeView>, PeriodError> {
    if history
        .states
        .last()
        .and_then(|state| state.acl.as_ref())
        .is_none()
    {
        return Err(PeriodError::InvalidHead);
    }
    let tree = NativeTree::from_history(history);
    let mut dirs = HashMap::new();
    let mut files = HashMap::new();
    for dir in std::iter::once(String::new()).chain(tree.children.values().flatten().cloned()) {
        let visibility = readable(history, |acl| acl.dir_role(user, &dir).is_some());
        let start = cell_start(&visibility, history.from_root);
        dirs.insert(
            dir,
            NativeCell {
                start,
                readable: visibility,
            },
        );
    }
    for (dir, names) in &tree.files {
        for name in names {
            let path = if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            };
            let visibility = readable(history, |acl| acl.file_role(user, &path).is_some());
            let start = cell_start(&visibility, history.from_root);
            files.insert(
                path,
                NativeCell {
                    start,
                    readable: visibility,
                },
            );
        }
    }
    let cell_of = |path: &str| -> &NativeCell {
        if let Some(cell) = files.get(path) {
            return cell;
        }
        let mut dir = crate::parent_dir(path);
        loop {
            if let Some(cell) = dirs.get(dir) {
                return cell;
            }
            dir = crate::parent_dir(dir);
        }
    };
    let move_keys = native_move_keys(history);
    let mut retained = Vec::new();
    for (key, movement) in move_keys.iter().rev() {
        let (state, rank) = *key;
        let target_visible = match cell_of(&movement.to).start {
            Some(NativeStart::Always) => true,
            Some(NativeStart::At(index)) => index <= state,
            None => false,
        } && !retained.iter().any(
            |(other_key, path): &((usize, usize), String)| {
                *other_key > *key && path == &movement.to
            },
        );
        if target_visible {
            continue;
        }
        let before = if rank == 0 { state } else { state + 1 };
        if cell_of(&movement.from).readable[..before]
            .iter()
            .any(|visible| *visible)
        {
            retained.push((*key, movement.from.clone()));
        }
    }
    let mut bounds = BTreeMap::new();
    for cell in dirs.values().chain(files.values()) {
        if let Some(NativeStart::At(index)) = cell.start {
            if let Some(state) = history.states.get(index) {
                bounds.insert((index, 0), state.commit.clone());
            }
        }
    }
    for (key, movement) in &move_keys {
        if retained
            .iter()
            .any(|(retained_key, path)| retained_key == key && path == &movement.from)
        {
            bounds
                .entry(*key)
                .or_insert_with(|| movement.commit.clone());
        }
    }
    if bounds.is_empty() {
        let Some(head) = history.states.last().and_then(|state| state.acl.as_ref()) else {
            return Ok(None);
        };
        let rule = head
            .compile_native(user)
            .map_err(PeriodError::Compile)?
            .map(|mut rule| {
                rule.history_no_splice = false;
                rule
            });
        return Ok(rule.map(|rule| NativeView {
            periods: vec![rule],
            bounds: vec![],
        }));
    }
    if dirs
        .values()
        .chain(files.values())
        .all(|cell| cell.start.is_none())
    {
        return Ok(None);
    }
    let start_of_dir = |path: &str| dirs.get(path).and_then(|cell| cell.start);
    let start_of_file = |path: &str| files.get(path).and_then(|cell| cell.start);
    let period = |limit: Option<(usize, usize)>| -> Result<NativePeriodRule, CompileError> {
        let keep = |start: Option<NativeStart>| match (start, limit) {
            (Some(NativeStart::Always), _) => true,
            (Some(NativeStart::At(index)), Some(bound)) => (index, 0) < bound,
            (Some(NativeStart::At(_)), None) => true,
            (None, _) => false,
        };
        let mut items = tree.items(&|dir| keep(start_of_dir(dir)), &|file| {
            keep(start_of_file(file))
        })?;
        if let Some(bound) = limit {
            for (_, path) in retained.iter().filter(|(key, _)| *key >= bound) {
                mask_native(&mut items, path)?;
            }
        }
        let mut rule = NativePeriodRule {
            start_main: None,
            include_dirs: vec![],
            include_files: vec![],
            exclude_paths: vec![],
            history_no_splice: true,
        };
        for item in items {
            if item.include.is_empty() || item.include.ends_with('/') {
                rule.include_dirs.push(item.include);
            } else {
                rule.include_files.push(item.include);
            }
            rule.exclude_paths.extend(item.excludes);
        }
        rule.normalize();
        Ok(rule)
    };
    let bound_commits: Vec<String> = bounds.values().cloned().collect();
    let mut periods = Vec::with_capacity(bound_commits.len() + 1);
    for (index, (&key, _)) in bounds.iter().enumerate() {
        let mut rule = period(Some(key)).map_err(PeriodError::Compile)?;
        // The root has no preceding period to splice. Keep its encoding
        // stable when a first GRANT appends a boundary to a single-rule view.
        rule.history_no_splice = index != 0;
        rule.start_main = index
            .checked_sub(1)
            .map(|previous| bound_commits[previous].clone());
        periods.push(rule);
    }
    let mut final_rule = period(None).map_err(PeriodError::Compile)?;
    final_rule.start_main = bound_commits.last().cloned();
    periods.push(final_rule);
    Ok(Some(NativeView {
        periods,
        bounds: bound_commits,
    }))
}

fn mask_native(items: &mut Vec<NativeItem>, path: &str) -> Result<(), CompileError> {
    let covers =
        |include: &str| include.is_empty() || (include.ends_with('/') && path.starts_with(include));
    if let Some(index) = items.iter().position(|item| item.include == path) {
        items.remove(index);
        return Ok(());
    }
    let Some(index) = items
        .iter()
        .enumerate()
        .filter(|(_, item)| covers(&item.include))
        .max_by_key(|(_, item)| item.include.len())
        .map(|(index, _)| index)
    else {
        return Ok(());
    };
    if !items[index].excludes.iter().any(|excluded| {
        excluded == path || path.starts_with(&format!("{}/", excluded.trim_end_matches('/')))
    }) {
        crate::check_filter_path(path)?;
        items[index].excludes.push(path.to_string());
    }
    Ok(())
}

#[allow(dead_code)]
fn empty_rule(start_main: Option<String>, history_no_splice: bool) -> NativePeriodRule {
    NativePeriodRule {
        start_main,
        include_dirs: vec![],
        include_files: vec![],
        exclude_paths: vec![],
        history_no_splice,
    }
}

#[allow(dead_code)]
fn parse_view(filter: &str, bounds: &[String]) -> Result<NativeView, PeriodError> {
    if bounds.is_empty() {
        let rule = parse_filter(filter, None, false)?.unwrap_or_else(|| empty_rule(None, false));
        return Ok(NativeView {
            periods: vec![rule],
            bounds: vec![],
        });
    }

    let marker = filter
        .find(":rev(")
        .ok_or_else(|| PeriodError::Compile(CompileError::UnsafePath(filter.to_string())))?;
    let start = marker + ":rev(".len();
    let close = matching_paren(filter, marker + ":rev".len())
        .ok_or_else(|| PeriodError::Compile(CompileError::UnsafePath(filter.to_string())))?;
    let body = &filter[start..close];
    let parts = split_top_level(body);
    if parts.len() != bounds.len() + 1 {
        return Err(PeriodError::Compile(CompileError::UnsafePath(
            filter.to_string(),
        )));
    }

    let mut periods = Vec::with_capacity(parts.len());
    for (index, part) in parts.into_iter().enumerate() {
        let (_, expression) = part
            .split_once(':')
            .ok_or_else(|| PeriodError::Compile(CompileError::UnsafePath(part.to_string())))?;
        let parsed = parse_filter(expression, None, true)?;
        periods.push(parsed.unwrap_or_else(|| {
            let start_main = index.checked_sub(1).map(|i| bounds[i].clone());
            empty_rule(start_main, true)
        }));
        if index > 0 {
            periods[index].start_main = Some(bounds[index - 1].clone());
        }
    }
    Ok(NativeView {
        periods,
        bounds: bounds.to_vec(),
    })
}

#[allow(dead_code)]
fn matching_paren(input: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (index, byte) in input.bytes().enumerate().skip(open) {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_filter(
    filter: &str,
    start_main: Option<String>,
    history_no_splice: bool,
) -> Result<Option<NativePeriodRule>, PeriodError> {
    let filter = filter.trim();
    if filter == "empty" {
        return Ok(None);
    }
    let body = if filter == "nop" {
        ":/"
    } else if let Some(inner) = filter.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        // A one-item period can be rendered as `[::path]`.
        return parse_items(inner, start_main, history_no_splice);
    } else if let Some(inner) = filter.strip_prefix(":").and_then(|s| s.strip_prefix('[')) {
        let inner = inner
            .strip_suffix(']')
            .ok_or_else(|| PeriodError::Compile(CompileError::UnsafePath(filter.to_string())))?;
        return parse_items(inner, start_main, history_no_splice);
    } else if let Some(inner) = filter.strip_prefix("exclude[") {
        let inner = inner
            .strip_suffix(']')
            .ok_or_else(|| PeriodError::Compile(CompileError::UnsafePath(filter.to_string())))?;
        return parse_item(":/", inner, start_main, history_no_splice);
    } else {
        filter
    };
    parse_items(body, start_main, history_no_splice)
}

fn parse_items(
    body: &str,
    start_main: Option<String>,
    history_no_splice: bool,
) -> Result<Option<NativePeriodRule>, PeriodError> {
    let mut rule = NativePeriodRule {
        start_main,
        include_dirs: vec![],
        include_files: vec![],
        exclude_paths: vec![],
        history_no_splice,
    };
    for item in split_top_level(body) {
        parse_item_into(&item, &mut rule)?;
    }
    rule.normalize();
    if rule.include_dirs.is_empty() && rule.include_files.is_empty() {
        Ok(None)
    } else {
        Ok(Some(rule))
    }
}

fn parse_item(
    base: &str,
    excludes: &str,
    start_main: Option<String>,
    history_no_splice: bool,
) -> Result<Option<NativePeriodRule>, PeriodError> {
    let mut rule = NativePeriodRule {
        start_main,
        include_dirs: vec![],
        include_files: vec![],
        exclude_paths: vec![],
        history_no_splice,
    };
    parse_base(base, &mut rule)?;
    parse_excludes(excludes, &mut rule)?;
    rule.normalize();
    Ok(Some(rule))
}

fn parse_item_into(item: &str, rule: &mut NativePeriodRule) -> Result<(), PeriodError> {
    let item = item.trim();
    if item.is_empty() {
        return Ok(());
    }
    if let Some(index) = item.find(":exclude[") {
        let base = &item[..index];
        let excludes = item[index + ":exclude[".len()..]
            .strip_suffix(']')
            .ok_or_else(|| PeriodError::Compile(CompileError::UnsafePath(item.to_string())))?;
        parse_base(base, rule)?;
        parse_excludes(excludes, rule)?;
    } else if let Some(excludes) = item.strip_prefix("exclude[") {
        let excludes = excludes
            .strip_suffix(']')
            .ok_or_else(|| PeriodError::Compile(CompileError::UnsafePath(item.to_string())))?;
        parse_base(":/", rule)?;
        parse_excludes(excludes, rule)?;
    } else {
        parse_base(item, rule)?;
    }
    Ok(())
}

fn parse_base(base: &str, rule: &mut NativePeriodRule) -> Result<(), PeriodError> {
    let path = if base == ":/" || base == "nop" {
        ""
    } else if let Some(path) = base.strip_prefix("::") {
        path
    } else {
        return Err(PeriodError::Compile(CompileError::UnsafePath(
            base.to_string(),
        )));
    };
    crate::check_filter_path(path).map_err(PeriodError::Compile)?;
    if path.is_empty() || path.ends_with('/') {
        rule.include_dirs.push(path.to_string());
    } else {
        rule.include_files.push(path.to_string());
    }
    Ok(())
}

fn parse_excludes(excludes: &str, rule: &mut NativePeriodRule) -> Result<(), PeriodError> {
    for excluded in split_top_level(excludes) {
        let path = excluded
            .trim()
            .strip_prefix("::")
            .ok_or_else(|| PeriodError::Compile(CompileError::UnsafePath(excluded.clone())))?;
        crate::check_filter_path(path).map_err(PeriodError::Compile)?;
        rule.exclude_paths.push(path.to_string());
    }
    Ok(())
}

fn split_top_level(input: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    for (index, byte) in input.bytes().enumerate() {
        match byte {
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                parts.push(input[start..index].to_string());
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(input[start..].to_string());
    parts
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{Acl, Move, RightsState};

    fn state(commit: &str, permissions: &str) -> RightsState {
        RightsState {
            commit: commit.to_string(),
            acl: Some(Arc::new(
                Acl::from_files([
                    (".org/users.yaml", "version: 2\nusers:\n  alice:\n    email: alice@example.test\n  bob:\n    email: bob@example.test\n"),
                    (".permissions", permissions),
                ])
                .expect("valid permissions"),
            )),
        }
    }

    #[test]
    fn native_rule_matches_exact_files_and_folder_prefixes() {
        let rule = NativePeriodRule {
            start_main: None,
            include_dirs: vec!["docs/".into()],
            include_files: vec!["README.md".into()],
            exclude_paths: vec!["docs/private".into()],
            history_no_splice: false,
        };
        assert!(rule.matches_path("README.md"));
        assert!(rule.matches_path("docs/guide.md"));
        assert!(!rule.matches_path("README.md.bak"));
        assert!(!rule.matches_path("docs/private"));
        assert!(!rule.matches_path("docs/private/notes.md"));
    }

    #[test]
    fn compile_native_preserves_closed_folder_and_file_override() {
        let acl = Acl::from_files([
            (".org/users.yaml", "version: 2\nusers:\n  alice:\n    email: alice@example.test\n  bob:\n    email: bob@example.test\n"),
            (
                ".permissions",
                "version: 2\ngrants:\n  \"@all\": read\nfiles:\n  secret.txt:\n    inherit: false\n",
            ),
            (
                "private/.permissions",
                "version: 2\ninherit: false\ngrants:\n  bob: read\n",
            ),
        ])
        .expect("valid permissions");
        let rule = acl
            .compile_native("alice")
            .expect("compile")
            .expect("visible");
        assert!(rule.matches_path("README.md"));
        assert!(!rule.matches_path("secret.txt"));
        assert!(!rule.matches_path("private/file.txt"));
        assert!(rule.exclude_paths.iter().any(|path| path == "private"));
    }

    #[test]
    fn view_native_keeps_period_bounds_without_a_filter_length_cap() {
        let history = RightsHistory {
            states: vec![
                state("0000000000000000000000000000000000000001", "version: 2\n"),
                state(
                    "0000000000000000000000000000000000000002",
                    "version: 2\ngrants:\n  alice: read\n",
                ),
            ],
            from_root: true,
            moves: vec![],
        };
        let view = history
            .view_native("alice")
            .expect("view")
            .expect("visible");
        assert_eq!(
            view.bounds,
            vec!["0000000000000000000000000000000000000002"]
        );
        assert_eq!(view.periods.len(), 2);
        assert_eq!(view.periods[0].start_main, None);
        assert_eq!(
            view.periods[1].start_main.as_deref(),
            Some(view.bounds[0].as_str())
        );
        assert!(view.periods[1].history_no_splice);
        assert!(view.periods[1].matches_path("README.md"));
        assert!(!view.periods[0].matches_path("README.md"));
    }

    #[test]
    fn retained_move_masks_the_source_path_in_native_periods() {
        let history = RightsHistory {
            states: vec![
                state(
                    "0000000000000000000000000000000000000001",
                    "version: 2\ngrants:\n  alice: read\n",
                ),
                RightsState {
                    commit: "0000000000000000000000000000000000000002".into(),
                    acl: Some(Arc::new(
                        Acl::from_files([
                            (".org/users.yaml", "version: 2\nusers:\n  alice:\n    email: alice@example.test\n  bob:\n    email: bob@example.test\n"),
                            (".permissions", "version: 2\ngrants:\n  alice: read\n"),
                            ("new/.permissions", "version: 2\ninherit: false\ngrants:\n  bob: read\n"),
                        ])
                        .unwrap(),
                    )),
                },
            ],
            from_root: true,
            moves: vec![Move {
                commit: "0000000000000000000000000000000000000002".into(),
                state: 1,
                from: "old.txt".into(),
                to: "new/moved.txt".into(),
            }],
        };
        let view = history
            .view_native("alice")
            .expect("view")
            .expect("visible");
        assert!(view.periods[0]
            .exclude_paths
            .iter()
            .any(|path| path == "old.txt"));
        assert!(!view.periods[0].matches_path("old.txt"));
        assert!(view.periods[1].matches_path("old.txt"));
        assert!(!view.periods[1].matches_path("new/moved.txt"));
    }

    #[test]
    fn reopened_subfolder_and_file_inside_closed_folder_match_longest_prefix() {
        let acl = Acl::from_files([
            (
                ".org/users.yaml",
                "version: 2\nusers:\n  alice:\n    email: alice@example.test\n  bob:\n    email: bob@example.test\n",
            ),
            (".permissions", "version: 2\ngrants:\n  \"@all\": read\n"),
            (
                "rh/.permissions",
                "version: 2\ninherit: false\ngrants:\n  bob: read\nfiles:\n  handbook.md:\n    grants:\n      alice: read\n",
            ),
            (
                "rh/public/.permissions",
                "version: 2\ninherit: false\ngrants:\n  alice: read\n",
            ),
            (
                "rh/public/secret/.permissions",
                "version: 2\ninherit: false\ngrants:\n  bob: read\n",
            ),
        ])
        .expect("valid permissions");

        let rule = acl
            .compile_native("alice")
            .expect("compile")
            .expect("visible");
        assert!(rule.matches_path("README.md"));
        assert!(!rule.matches_path("rh/salaries.md"));
        assert!(rule.matches_path("rh/handbook.md"));
        assert!(rule.matches_path("rh/public/guide.md"));
        assert!(!rule.matches_path("rh/public/secret/plan.md"));
        assert!(rule.may_have_visible_descendants(""));
        assert!(rule.may_have_visible_descendants("rh"));
        assert!(rule.may_have_visible_descendants("rh/public"));
        assert!(!rule.may_have_visible_descendants("rh/public/secret"));
    }

    #[test]
    fn descendant_visibility_matches_exhaustive_path_probes() {
        let dirs = ["", "a/", "a/f", "a/b/c/", "foobar/", "é/"];
        let files = ["a/b/exact", "foo/file", "a/b/_"];
        let excludes = ["a/", "a/f", "a/b", "a/b/c/", "a/b/exact", "a/b/_/"];
        let prefixes = [
            "", "a", "a/f", "a/b", "a/b/c", "a/b/c/d", "a/bb", "foo", "foobar", "é", "other",
        ];
        // Enumerate all subsets, including ties, exact file overrides and a literal "_" file.
        for mask in 0..1usize << (dirs.len() + files.len() + excludes.len()) {
            let mut bits = mask;
            let mut subset = |values: &[&str]| {
                values
                    .iter()
                    .filter_map(|&value| {
                        let set = bits & 1 != 0;
                        bits >>= 1;
                        set.then(|| value.to_owned())
                    })
                    .collect()
            };
            let rule = NativePeriodRule {
                start_main: None,
                include_dirs: subset(&dirs),
                include_files: subset(&files),
                exclude_paths: subset(&excludes),
                history_no_splice: false,
            };
            for prefix in prefixes {
                let expected = if prefix.is_empty() {
                    !rule.include_dirs.is_empty() || !rule.include_files.is_empty()
                } else {
                    // Independent witness oracle via `matches_path`: `"fresh"` does not appear in
                    // `dirs`, `files`, or `excludes`, so it witnesses whether an unexcluded child
                    // below `prefix` or below any deeper included directory is visible.
                    let slash = format!("{prefix}/");
                    let witness_visible = rule.matches_path(&format!("{slash}fresh"))
                        || rule.include_dirs.iter().any(|dir| {
                            dir.starts_with(&slash) && rule.matches_path(&format!("{dir}fresh"))
                        })
                        || rule
                            .include_files
                            .iter()
                            .any(|file| file.starts_with(&slash) && rule.matches_path(file));
                    for probe in [
                        format!("{slash}fresh"),
                        format!("{slash}_"),
                        format!("{slash}exact"),
                    ] {
                        if rule.matches_path(&probe) {
                            assert!(witness_visible, "soundness probe {probe:?} {rule:?}");
                        }
                    }
                    witness_visible
                };
                if !prefix.is_empty() {
                    // Every path below is visible, but for exclusions that change nothing.
                    let slash = format!("{prefix}/");
                    let probes = ["fresh", "fresh/x", "_", "_/x", "exact", "f/x", "b", "b/x"];
                    let below = excludes.iter().chain(&files).chain(&dirs);
                    let all_visible = probes
                        .into_iter()
                        .map(|probe| format!("{slash}{probe}"))
                        .chain(below.filter(|p| p.starts_with(&slash)).flat_map(|p| {
                            let p = p.trim_end_matches('/');
                            [p.to_owned(), format!("{p}/fresh")]
                        }))
                        .filter(|probe| *probe != slash.trim_end_matches('/'))
                        .all(|probe| rule.matches_path(&probe));
                    let excluded_below = rule
                        .exclude_paths
                        .iter()
                        .any(|excluded| excluded.starts_with(&slash));
                    assert_eq!(
                        rule.covers_dir(prefix),
                        all_visible && !excluded_below,
                        "{prefix:?} {rule:?}"
                    );
                }
                for input in [
                    prefix.to_owned(),
                    format!("{prefix}/"),
                    format!("{prefix}//"),
                ] {
                    assert_eq!(
                        rule.may_have_visible_descendants(&input),
                        expected,
                        "{input:?} {rule:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn fresh_child_visibility_does_not_depend_on_a_reserved_filename() {
        let root_with_literal_exclusions = NativePeriodRule {
            start_main: None,
            include_dirs: vec!["".into()],
            include_files: vec![],
            exclude_paths: vec!["docs/_".into(), "docs/__gitfacet_fresh_child__".into()],
            history_no_splice: false,
        };
        assert!(root_with_literal_exclusions.dir_allows_fresh_child("docs"));
        assert!(root_with_literal_exclusions.may_have_visible_descendants("docs"));
        assert!(!root_with_literal_exclusions.dir_allows_fresh_child("docs/_"));
        assert!(!root_with_literal_exclusions.may_have_visible_descendants("docs/_"));
        assert!(root_with_literal_exclusions.matches_path("docs/item"));
        assert!(!root_with_literal_exclusions.matches_path("docs/_/secret"));

        for excluded in ["docs", "docs/"] {
            let rule = NativePeriodRule {
                start_main: None,
                include_dirs: vec!["".into()],
                include_files: vec![],
                exclude_paths: vec![excluded.into()],
                history_no_splice: false,
            };
            assert!(!rule.dir_allows_fresh_child("docs"));
            assert!(!rule.may_have_visible_descendants("docs"));
        }

        let included_directory_excluded_at_its_root = NativePeriodRule {
            start_main: None,
            include_dirs: vec!["docs/".into()],
            include_files: vec![],
            exclude_paths: vec!["docs".into()],
            history_no_splice: false,
        };
        assert!(!included_directory_excluded_at_its_root.dir_allows_fresh_child("docs"));
        assert!(!included_directory_excluded_at_its_root.may_have_visible_descendants("docs"));

        let reopened = NativePeriodRule {
            start_main: None,
            include_dirs: vec!["docs/sub/".into()],
            include_files: vec![],
            exclude_paths: vec!["docs".into()],
            history_no_splice: false,
        };
        assert!(reopened.dir_allows_fresh_child("docs/sub"));
        assert!(reopened.may_have_visible_descendants("docs"));
        assert!(reopened.matches_path("docs/sub/file"));

        let file_override = NativePeriodRule {
            start_main: None,
            include_dirs: vec![],
            include_files: vec!["docs/item".into()],
            exclude_paths: vec!["docs".into()],
            history_no_splice: false,
        };
        assert!(file_override.matches_path("docs/item"));
        assert!(file_override.may_have_visible_descendants("docs"));

        // Raw (non-trailing-slash) include prefixes match fresh continuations in the same segment
        // even when an exclusion shares the exact prefix name.
        let raw_prefix = NativePeriodRule {
            start_main: None,
            include_dirs: vec!["a/f".into()],
            include_files: vec![],
            exclude_paths: vec!["a/f".into()],
            history_no_splice: false,
        };
        assert!(raw_prefix.matches_path("a/fresh"));
        assert!(!raw_prefix.matches_path("a/f/child"));
        assert!(raw_prefix.may_have_visible_descendants("a"));
        assert!(!raw_prefix.may_have_visible_descendants("a/f"));
    }

    #[test]
    fn excluded_probe_never_becomes_readable_and_included_directory_is_visible() {
        let excluded_probe = NativePeriodRule {
            start_main: None,
            include_dirs: vec!["docs/".into()],
            include_files: vec![],
            exclude_paths: vec!["docs/_".into()],
            history_no_splice: false,
        };
        assert!(!excluded_probe.matches_path("docs/_/item"));
        assert!(!excluded_probe.matches_path("docs/_"));
        assert!(excluded_probe.matches_path("docs/z"));
        assert!(excluded_probe.may_have_visible_descendants("docs"));
    }

    #[test]
    fn may_have_visible_descendants_handles_completely_hidden_subtrees() {
        let rule = NativePeriodRule {
            start_main: None,
            include_dirs: vec!["".into()],
            include_files: vec![],
            exclude_paths: vec!["direction".into()],
            history_no_splice: false,
        };
        assert!(rule.may_have_visible_descendants(""));
        assert!(rule.may_have_visible_descendants("dev"));
        assert!(!rule.may_have_visible_descendants("direction"));
        assert!(!rule.may_have_visible_descendants("direction/nested"));
    }

    #[test]
    fn native_view_preserves_invalid_intermediate_state_semantics() {
        let history = RightsHistory {
            states: vec![
                state(
                    "0000000000000000000000000000000000000001",
                    "version: 2\ngrants:\n  alice: read\n",
                ),
                RightsState {
                    commit: "0000000000000000000000000000000000000002".into(),
                    acl: None,
                },
                state(
                    "0000000000000000000000000000000000000003",
                    "version: 2\ngrants:\n  alice: read\n",
                ),
            ],
            from_root: true,
            moves: vec![],
        };
        let view = history
            .view_native("alice")
            .expect("view")
            .expect("visible");
        assert!(view.bounds.is_empty());
        assert!(view.periods[0].matches_path("README.md"));
    }

    #[test]
    fn native_view_keeps_chained_move_boundaries() {
        let history = RightsHistory {
            states: vec![
                state(
                    "0000000000000000000000000000000000000001",
                    "version: 2\ngrants:\n  alice: read\n",
                ),
                RightsState {
                    commit: "0000000000000000000000000000000000000002".into(),
                    acl: Some(Arc::new(
                        Acl::from_files([
                            (".org/users.yaml", "version: 2\nusers:\n  alice:\n    email: alice@example.test\n  bob:\n    email: bob@example.test\n"),
                            (".permissions", "version: 2\ngrants:\n  alice: read\n"),
                            ("new/.permissions", "version: 2\ninherit: false\ngrants:\n  bob: read\n"),
                        ])
                        .unwrap(),
                    )),
                },
            ],
            from_root: true,
            moves: vec![
                Move {
                    commit: "0000000000000000000000000000000000000002".into(),
                    state: 1,
                    from: "old.txt".into(),
                    to: "middle.txt".into(),
                },
                Move {
                    commit: "0000000000000000000000000000000000000002".into(),
                    state: 1,
                    from: "middle.txt".into(),
                    to: "new.txt".into(),
                },
            ],
        };
        let view = history
            .view_native("alice")
            .expect("view")
            .expect("visible");
        assert!(view
            .periods
            .iter()
            .any(|period| period.exclude_paths.iter().any(|path| path == "new")));
    }

    #[test]
    fn empty_native_view_is_none() {
        let history = RightsHistory::single(
            "0000000000000000000000000000000000000001",
            Arc::new(
                Acl::from_files([
                    (
                        ".org/users.yaml",
                        "version: 2\nusers:\n  alice:\n    email: alice@example.test\n",
                    ),
                    (".permissions", "version: 2\n"),
                ])
                .unwrap(),
            ),
        );
        assert!(history.view_native("alice").unwrap().is_none());
    }

    #[test]
    fn secret_declaration_only_edit_preserves_visibility_and_periods() {
        let dir = "version: 3\nidentities:\n  alice:\n    email: alice@example.test\n  carole:\n    email: carole@example.test\n  agent-deploy:\n    type: service\n    sub: svc-deploy\n    owner: carole\n";
        let root = "version: 2\ngrants:\n  \"@all\": read\n  carole: admin\n";
        let prod_v1 = "version: 2\ninherit: false\ngrants:\n  carole: admin\n  agent-deploy: read\nsecrets:\n  ci:\n    - STRIPE_LIVE_KEY\n";
        let prod_v2 = "version: 2\ninherit: false\ngrants:\n  carole: admin\n  agent-deploy: read\nsecrets:\n  ci:\n    - RAILWAY_DEPLOY_TOKEN\n    - STRIPE_LIVE_KEY\n";
        let prod_v3_grant = "version: 2\ninherit: false\ngrants:\n  carole: admin\n  alice: read\n  agent-deploy: read\nsecrets:\n  ci:\n    - RAILWAY_DEPLOY_TOKEN\n    - STRIPE_LIVE_KEY\n";

        let acl1 = Arc::new(
            Acl::from_files([
                (".org/identities.yaml", dir),
                (".permissions", root),
                ("app/prod/.permissions", prod_v1),
            ])
            .unwrap(),
        );
        let acl2 = Arc::new(
            Acl::from_files([
                (".org/identities.yaml", dir),
                (".permissions", root),
                ("app/prod/.permissions", prod_v2),
            ])
            .unwrap(),
        );
        let acl3 = Arc::new(
            Acl::from_files([
                (".org/identities.yaml", dir),
                (".permissions", root),
                ("app/prod/.permissions", prod_v3_grant),
            ])
            .unwrap(),
        );

        assert!(acl1.visibility_eq(&acl2));
        assert!(!acl2.visibility_eq(&acl3));

        let secret_only_history = RightsHistory {
            states: vec![
                RightsState {
                    commit: "0000000000000000000000000000000000000001".into(),
                    acl: Some(Arc::clone(&acl1)),
                },
                RightsState {
                    commit: "0000000000000000000000000000000000000002".into(),
                    acl: Some(Arc::clone(&acl2)),
                },
            ],
            from_root: true,
            moves: vec![],
        };
        for identity in ["alice", "carole", "agent-deploy"] {
            let view = secret_only_history
                .view_native(identity)
                .expect("view")
                .expect("visible");
            assert_eq!(view.periods.len(), 1, "identity {identity}");
            assert!(view.bounds.is_empty(), "identity {identity}");
        }

        let grant_history = RightsHistory {
            states: vec![
                RightsState {
                    commit: "0000000000000000000000000000000000000001".into(),
                    acl: Some(acl1),
                },
                RightsState {
                    commit: "0000000000000000000000000000000000000002".into(),
                    acl: Some(acl2),
                },
                RightsState {
                    commit: "0000000000000000000000000000000000000003".into(),
                    acl: Some(acl3),
                },
            ],
            from_root: true,
            moves: vec![],
        };
        let alice_view = grant_history
            .view_native("alice")
            .expect("view")
            .expect("visible");
        assert_eq!(alice_view.periods.len(), 2);
        assert_eq!(
            alice_view.bounds,
            vec!["0000000000000000000000000000000000000003"]
        );
    }
}
