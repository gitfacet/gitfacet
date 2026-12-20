//! Canonical binary codec for native facet periods.
use crate::EngineError;
use acl::{NativePeriodRule, NativeView};
use gitacl_core::{FacetPeriods, Oid, PeriodRule, Sha256};
use sha2::{Digest, Sha256 as DigestSha256};

const MAGIC: &[u8] = b"GF-FACET-PERIODS\0v1\0";

fn fail() -> EngineError {
    EngineError::CorruptMetadata
}
fn put_u32(out: &mut Vec<u8>, value: usize) {
    out.extend_from_slice(&(value as u32).to_be_bytes());
}
fn read_u32(data: &[u8], pos: &mut usize) -> Result<usize, EngineError> {
    if data.len().saturating_sub(*pos) < 4 {
        return Err(fail());
    }
    let n = u32::from_be_bytes(data[*pos..*pos + 4].try_into().unwrap()) as usize;
    *pos += 4;
    Ok(n)
}
fn read_bytes<'a>(
    data: &'a [u8],
    pos: &mut usize,
    len: usize,
    budget: usize,
) -> Result<&'a [u8], EngineError> {
    if len > budget || data.len().saturating_sub(*pos) < len {
        return Err(fail());
    }
    let out = &data[*pos..*pos + len];
    *pos += len;
    Ok(out)
}
fn canonical_list(out: &mut Vec<u8>, values: &[String]) {
    put_u32(out, values.len());
    for value in values {
        put_u32(out, value.len());
        out.extend_from_slice(value.as_bytes());
    }
}
fn normalized(mut rule: PeriodRule) -> PeriodRule {
    rule.include_dirs.sort();
    rule.include_dirs.dedup();
    rule.include_files.sort();
    rule.include_files.dedup();
    rule.exclude_paths.sort();
    rule.exclude_paths.dedup();
    rule
}
fn rule_payload(rule: &PeriodRule) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(rule.start_main.unwrap_or(Oid::ZERO).as_bytes());
    out.push(rule.history_no_splice as u8);
    canonical_list(&mut out, &rule.include_dirs);
    canonical_list(&mut out, &rule.include_files);
    canonical_list(&mut out, &rule.exclude_paths);
    out
}
fn compute_rule_id(rule: &PeriodRule) -> Sha256 {
    let mut h = DigestSha256::new();
    h.update(rule_payload(rule));
    Sha256(h.finalize().into())
}

/// Encode periods after canonical path-list normalization and deterministic rule-id calculation.
pub fn encode(periods: &[PeriodRule]) -> (Vec<u8>, Sha256) {
    let mut rules: Vec<PeriodRule> = periods.iter().cloned().map(normalized).collect();
    // Preserve the caller's chronological sequence. Commit OIDs are identifiers, not timestamps.
    for rule in &mut rules {
        rule.rule_id = compute_rule_id(rule);
    }
    let mut out = MAGIC.to_vec();
    put_u32(&mut out, rules.len());
    for rule in &rules {
        out.extend_from_slice(&rule.start_main.unwrap_or(Oid::ZERO).0);
        out.push(rule.history_no_splice as u8);
        out.extend_from_slice(&rule.rule_id.0);
        canonical_list(&mut out, &rule.include_dirs);
        canonical_list(&mut out, &rule.include_files);
        canonical_list(&mut out, &rule.exclude_paths);
    }
    let mut hash = DigestSha256::new();
    hash.update(&out);
    (out, Sha256(hash.finalize().into()))
}

/// Decode and validate canonical periods metadata.
pub fn decode_and_verify(
    bytes: &[u8],
    expected_hash: Sha256,
    max_periods: usize,
    max_rule_bytes: usize,
) -> Result<FacetPeriods, EngineError> {
    if bytes.len() > max_rule_bytes {
        return Err(EngineError::BudgetExceeded);
    }
    if !bytes.starts_with(MAGIC) {
        return Err(fail());
    }
    let mut pos = MAGIC.len();
    let count = read_u32(bytes, &mut pos)?;
    if count > max_periods {
        return Err(EngineError::BudgetExceeded);
    }
    let mut rules = Vec::with_capacity(count);
    let mut seen_starts = std::collections::BTreeSet::new();
    for index in 0..count {
        let raw = read_bytes(bytes, &mut pos, 20, 20)?;
        let mut oid = [0u8; 20];
        oid.copy_from_slice(raw);
        let start = if oid == [0; 20] { None } else { Some(Oid(oid)) };
        if index == 0 {
            if start.is_some() {
                return Err(fail());
            }
        } else if start.is_none() || !seen_starts.insert(start.unwrap()) {
            return Err(fail());
        }
        let flags = *read_bytes(bytes, &mut pos, 1, 1)?.first().unwrap();
        if flags & !1 != 0 {
            return Err(fail());
        }
        let rid_raw = read_bytes(bytes, &mut pos, 32, 32)?;
        let mut rid = [0u8; 32];
        rid.copy_from_slice(rid_raw);
        let read_list = |data: &[u8], p: &mut usize| -> Result<Vec<String>, EngineError> {
            let n = read_u32(data, p)?;
            if n > max_periods.saturating_mul(1024) {
                return Err(EngineError::BudgetExceeded);
            }
            let mut values = Vec::with_capacity(n);
            let mut last: Option<String> = None;
            for _ in 0..n {
                let len = read_u32(data, p)?;
                let bytes = read_bytes(data, p, len, max_rule_bytes)?;
                let value = std::str::from_utf8(bytes).map_err(|_| fail())?.to_string();
                if let Some(prev) = &last {
                    if prev >= &value {
                        return Err(fail());
                    }
                }
                last = Some(value.clone());
                values.push(value);
            }
            Ok(values)
        };
        let rule = PeriodRule {
            rule_id: Sha256(rid),
            start_main: start,
            history_no_splice: flags & 1 != 0,
            include_dirs: read_list(bytes, &mut pos)?,
            include_files: read_list(bytes, &mut pos)?,
            exclude_paths: read_list(bytes, &mut pos)?,
        };
        if compute_rule_id(&rule) != rule.rule_id {
            return Err(fail());
        }
        rules.push(rule);
    }
    if pos != bytes.len() {
        return Err(fail());
    }
    let mut h = DigestSha256::new();
    h.update(bytes);
    let hash = Sha256(h.finalize().into());
    if hash != expected_hash {
        return Err(fail());
    }
    Ok(FacetPeriods {
        rules,
        canonical_blob: bytes.to_vec(),
        canonical_blob_oid: Oid::ZERO,
        filter_hash: hash,
    })
}

pub fn from_native_rule(
    rule: &NativePeriodRule,
    resolve_start: impl Fn(&str) -> Option<Oid>,
) -> PeriodRule {
    let mut out = PeriodRule {
        rule_id: Sha256([0; 32]),
        start_main: rule.start_main.as_deref().and_then(resolve_start),
        include_dirs: rule.include_dirs.clone(),
        include_files: rule.include_files.clone(),
        exclude_paths: rule.exclude_paths.clone(),
        history_no_splice: rule.history_no_splice,
    };
    out = normalized(out);
    out.rule_id = compute_rule_id(&out);
    out
}
pub fn from_native_view(
    view: &NativeView,
    resolve_start: impl Fn(&str) -> Option<Oid>,
) -> FacetPeriods {
    let rules: Vec<_> = view
        .periods
        .iter()
        .map(|r| from_native_rule(r, &resolve_start))
        .collect();
    let (blob, hash) = encode(&rules);
    FacetPeriods {
        rules,
        canonical_blob: blob,
        canonical_blob_oid: Oid::ZERO,
        filter_hash: hash,
    }
}

/// Fallible native conversion used at serving boundaries. A non-initial period with an
/// unresolvable main start is corrupt metadata and must fail closed instead of silently turning
/// into a wider rule.
pub fn from_native_view_checked(
    view: &NativeView,
    resolve_start: impl Fn(&str) -> Option<Oid>,
) -> Result<FacetPeriods, EngineError> {
    let mut rules = Vec::with_capacity(view.periods.len());
    for (index, rule) in view.periods.iter().enumerate() {
        let start_main = match rule.start_main.as_deref() {
            None if index == 0 => None,
            None => return Err(EngineError::CorruptMetadata),
            Some(start) => Some(resolve_start(start).ok_or(EngineError::CorruptMetadata)?),
        };
        let mut converted = PeriodRule {
            rule_id: Sha256([0; 32]),
            start_main,
            include_dirs: rule.include_dirs.clone(),
            include_files: rule.include_files.clone(),
            exclude_paths: rule.exclude_paths.clone(),
            history_no_splice: rule.history_no_splice,
        };
        converted = normalized(converted);
        converted.rule_id = compute_rule_id(&converted);
        rules.push(converted);
    }
    let (blob, hash) = encode(&rules);
    Ok(FacetPeriods {
        rules,
        canonical_blob: blob,
        canonical_blob_oid: Oid::ZERO,
        filter_hash: hash,
    })
}

/// Write the canonical periods blob into facets.git and record its object id.
pub fn write_periods_blob(
    facets_repo: &std::path::Path,
    periods: &mut FacetPeriods,
) -> Result<Oid, EngineError> {
    let repo = gix::open(facets_repo).map_err(|_| EngineError::Internal)?;
    let (blob, hash) = encode(&periods.rules);
    periods.canonical_blob = blob.clone();
    periods.filter_hash = hash;
    let id = repo
        .write_blob(&blob)
        .map_err(|_| EngineError::Internal)?
        .detach();
    let mut raw = [0u8; 20];
    raw.copy_from_slice(id.as_bytes());
    periods.canonical_blob_oid = Oid(raw);
    if let Ok(file) = std::fs::File::open(facets_repo.join("objects")) {
        let _ = file.sync_all();
    }
    Ok(periods.canonical_blob_oid)
}

/// Compatibility alias for callers that prefer an explicit name.
pub fn encode_periods(periods: &[PeriodRule]) -> (Vec<u8>, Sha256) {
    encode(periods)
}
