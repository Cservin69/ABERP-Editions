//! The §3 invariant checks per ADR-0035.
//!
//! Owns the SEMANTIC verification: takes the parsed bundle and runs
//! every check the verifier performs from the bundle's bytes alone.
//! Per-check OK / FAIL / NOTE outcomes accumulate on a
//! [`crate::report::Report`] which `crate::main` (or a library
//! consumer) renders at the end.
//!
//! Per ADR-0035 §7 + CLAUDE.md rule 12: the verifier surfaces EVERY
//! check that ran, not just the first failure. An operator reading
//! the output sees the full diagnostic picture so they can
//! triage — silent stop-on-first-fail would hide divergences whose
//! pattern matters.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use aberp_audit_ledger::{compute_entry_hash, genesis_hash, Entry, EventKind, TenantId};
use serde::Deserialize;

use crate::bundle::{
    nav_archive_path, parse_chain_jsonl, parse_manifest, qc_archive_path, reconstruct_entry,
    Archive, BundleScope, ChainJsonlLine, Manifest, SUPPORTED_MANIFEST_VERSIONS,
};
use crate::report::{CheckOutcome, Report};

/// The set of `mirror_file_status` strings the verifier recognises.
/// Per ADR-0030 §5 + ADR-0029 §3 commentary the bundle writer emits
/// one of these three. An unknown string triggers a FAIL on the
/// manifest-invariants check (catches a future writer-side rename
/// the verifier doesn't yet know about).
const KNOWN_MIRROR_STATUSES: &[&str] = &[
    "verified-agreement",
    "absent-pre-pr-17",
    // The retired pre-PR-17 placeholder. The verifier still accepts
    // it for backwards-compatibility on bundles produced by older
    // ABERP builds (ADR-0029 §3 originally pinned this string).
    "deferred-per-f10",
];

/// Canonical `signature_status` for PR-22-era bundles per ADR-0029
/// §4. F5 has NOT fired; every bundle's `signed` is false and
/// `signature_status` is this exact string.
const SIGNATURE_STATUS_DEFERRED_PER_F5: &str = "deferred-per-f5";

/// Permissive probe over an audit-ledger entry's payload bytes,
/// mirror of the bundle writer's `BundleMembershipProbe` (the
/// any-id-field-equality posture per ADR-0029 §2). Identical field
/// set MUST hold — a future writer-side field addition that's
/// missed here would silently let entries slip through the
/// bundle-membership pin (§3 check 12). Pinned by
/// `tests::membership_probe_field_set_mirrors_writer`.
#[derive(Debug, Deserialize)]
struct MembershipProbe {
    invoice_id: Option<String>,
    storno_invoice_id: Option<String>,
    modification_invoice_id: Option<String>,
    base_invoice_id: Option<String>,
}

impl MembershipProbe {
    fn matches(&self, target: &str) -> bool {
        if target.is_empty() {
            return false;
        }
        [
            self.invoice_id.as_deref(),
            self.storno_invoice_id.as_deref(),
            self.modification_invoice_id.as_deref(),
            self.base_invoice_id.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .any(|f| f == target)
    }
}

/// Permissive probe for the SHIPMENT bundle's membership rule, mirror of
/// the writer's `ShipmentMembershipProbe` (ADR-0122 §D1).
///
/// **The field set MUST stay identical to the writer's.** A dispatch is
/// named by three different field names because the payloads do not agree
/// on one: `dsp_id` (dispatch + QC-attach kinds), `shipment_id`
/// (`export.shipment_logged`), and `entity_id` + `entity_kind == "dispatch"`
/// (`export.access_check`). The writer's round-1 review caught a
/// single-field version of this rule dropping the whole `export.*` family
/// out of a defense evidence bundle silently; a verifier that mirrored only
/// one field would fail every bundle that correctly contains them.
///
/// `export.classification_set` is deliberately NOT matched: its
/// `entity_kind` is `"product"` and its id a `prd_*`, so it is a
/// determination about a commodity rather than about this shipment.
#[derive(Debug, Default, Deserialize)]
struct ShipmentMembershipProbe {
    dsp_id: Option<String>,
    shipment_id: Option<String>,
    entity_id: Option<String>,
    entity_kind: Option<String>,
    qcr_id: Option<String>,
}

impl ShipmentMembershipProbe {
    fn names_dispatch(&self, target: &str) -> bool {
        if target.is_empty() {
            return false;
        }
        let eq =
            |f: &Option<String>| matches!(f.as_deref(), Some(v) if !v.is_empty() && v == target);
        if eq(&self.dsp_id) || eq(&self.shipment_id) {
            return true;
        }
        if eq(&self.entity_id) {
            return match self.entity_kind.as_deref() {
                None => true,
                Some(k) => k == "dispatch",
            };
        }
        false
    }

    fn qcr_id(&self) -> Option<&str> {
        self.qcr_id.as_deref().filter(|s| !s.is_empty())
    }
}

/// Run every ADR-0035 §3 check against the unpacked bundle. The
/// resulting [`Report`] carries one outcome per check.
///
/// The bundle path is taken purely for inclusion in the report's
/// header (the actual reading already happened in
/// `bundle::read_archive`); this keeps the signature explicit about
/// what's being checked.
pub fn run_checks(bundle_path: &Path, archive: &Archive) -> Report {
    let mut report = Report::new(bundle_path.to_path_buf());

    // §3 check 1 — archive shape. The presence of `manifest.json` +
    // `chain.jsonl` and the `bundle/` root were enforced by
    // `bundle::read_archive` before we got here; a STRUCTURAL failure
    // would have bailed before `run_checks` was called.
    report.push(CheckOutcome::ok(
        "archive shape",
        format!(
            "bundle/ root + manifest.json + chain.jsonl + {} nav/*.xml files \
             + {} qc/*.pdf files",
            archive.nav_files.len(),
            archive.qc_files.len()
        ),
    ));

    // §3 check 2 — manifest version.
    let manifest = match parse_manifest(&archive.manifest_bytes) {
        Ok(m) => m,
        Err(e) => {
            report.push(CheckOutcome::fail(
                "manifest parse",
                format!("could not parse bundle/manifest.json: {e:#}"),
            ));
            return report;
        }
    };
    if SUPPORTED_MANIFEST_VERSIONS.contains(&manifest.version) {
        report.push(CheckOutcome::ok(
            "manifest version",
            format!("{} (supported)", manifest.version),
        ));
    } else {
        report.push(CheckOutcome::fail(
            "manifest version",
            format!(
                "manifest version {} unknown to aberp-verify (supports {:?}); \
                 a newer aberp-verify may understand this bundle",
                manifest.version, SUPPORTED_MANIFEST_VERSIONS
            ),
        ));
    }

    // ADR-0122 §D5 — resolve what the bundle is a slice OF, normalising
    // a v1 manifest (which predates the shipment bundle and is therefore
    // an invoice bundle by construction). Every check below keys on this
    // rather than on `manifest.invoice_id`, so none of them has to know
    // which manifest version it is reading.
    //
    // An unresolvable scope is fatal, not a Fail-and-continue: the
    // membership check has nothing to compare against, and a report that
    // said "0 entries do not reference <unknown>" would read as a pass.
    let scope = match manifest.scope() {
        Ok(s) => s,
        Err(e) => {
            report.push(CheckOutcome::fail(
                "manifest scope",
                format!("could not resolve what this bundle is a slice of: {e:#}"),
            ));
            return report;
        }
    };
    report.push(CheckOutcome::ok(
        "manifest scope",
        format!("{} {}", scope.label(), scope.id()),
    ));

    // §3 check 3 — manifest field set. Implicit: if `parse_manifest`
    // succeeded, every required field per `Manifest`'s shape was
    // present (serde raises on absent required fields). Surfacing
    // the count explicitly here so an inspector sees the check ran.
    report.push(CheckOutcome::ok(
        "manifest field set",
        "13/13 ADR-0029 §3 fields present".to_string(),
    ));

    // §3 check 4 — manifest invariants.
    check_manifest_invariants(&manifest, &mut report);

    // §3 check 5/6 — chain.jsonl line count + per-entry decode.
    let lines = match parse_chain_jsonl(&archive.chain_jsonl_bytes) {
        Ok(ls) => ls,
        Err(e) => {
            report.push(CheckOutcome::fail(
                "chain.jsonl parse",
                format!("could not parse bundle/chain.jsonl: {e:#}"),
            ));
            return report;
        }
    };
    if lines.len() as u64 == manifest.entries_in_bundle {
        report.push(CheckOutcome::ok(
            "chain.jsonl entries",
            format!("{} (matches manifest.entries_in_bundle)", lines.len()),
        ));
    } else {
        report.push(CheckOutcome::fail(
            "chain.jsonl entries",
            format!(
                "chain.jsonl has {} line(s) but manifest.entries_in_bundle is {}",
                lines.len(),
                manifest.entries_in_bundle
            ),
        ));
    }

    let entries = reconstruct_entries(&lines, &mut report);

    // §3 check 7 — per-entry tenant pin.
    check_tenant_pin(&manifest, &entries, &mut report);

    // §3 check 8 — per-entry hash recomputation.
    check_per_entry_hash(&entries, &mut report);

    // §3 check 9/10/11 — consecutive-seq chain links + genesis
    // anchor + gap NOTEs.
    let tenant = match TenantId::new(manifest.tenant_id.clone()) {
        Some(t) => Some(t),
        None => {
            report.push(CheckOutcome::fail(
                "tenant_id validity",
                format!(
                    "manifest.tenant_id {:?} is empty or contains a null byte — \
                     ADR-0008 §\"Storage\" + TenantId::new contract",
                    manifest.tenant_id
                ),
            ));
            None
        }
    };
    if let Some(t) = tenant.as_ref() {
        check_chain_links_and_gaps(&entries, t, &mut report);
    }

    // §3 check 12 — bundle-membership pin.
    check_bundle_membership(&scope, &entries, &mut report);

    // §3 check 13/14 — per-NAV-bearing-entry XML pin + cross-totals.
    check_nav_xml_pins(&entries, &archive.nav_files, &mut report);

    // ADR-0199 §D7 — per-QC-report SHA pin + cross-totals.
    check_qc_report_pins(&entries, &archive.qc_files, &mut report);

    // Echo the deferred-gate posture so an inspector reading the
    // report sees them named alongside every other check (per
    // ADR-0035 §6 + §"Adversarial review" #5 — the mirror line is an
    // ECHO, not a re-verification).
    report.push(CheckOutcome::ok(
        "deferred-gate echo",
        format!(
            "signed=false (F5 unchanged); mirror_file_status={:?} (echoed from manifest, \
             not re-verified — mirror lives outside the bundle per ADR-0030)",
            manifest.mirror_file_status
        ),
    ));

    report.set_summary_scope(scope.label(), scope.id().to_string());
    report
}

/// §3 check 4 — manifest invariants. Asserts:
///   - `chain_verified == true` (ADR-0029 §6 — a tampered chain at
///     bundle-write time would have refused the bundle).
///   - `signed == false` AND `signature_status ==
///     "deferred-per-f5"` (PR-22-era invariant per ADR-0029 §4 +
///     ADR-0035 §6).
///   - `mirror_file_status` is one of the three known strings.
fn check_manifest_invariants(m: &Manifest, report: &mut Report) {
    if m.chain_verified {
        report.push(CheckOutcome::ok(
            "manifest chain_verified",
            "true (ABERP-build-time full-chain verification claim)".to_string(),
        ));
    } else {
        report.push(CheckOutcome::fail(
            "manifest chain_verified",
            "false — a tampered chain at bundle-write time would have refused \
             the bundle per ADR-0029 §6; the manifest claims otherwise, which is \
             a contradiction that must be investigated"
                .to_string(),
        ));
    }

    if !m.signed && m.signature_status == SIGNATURE_STATUS_DEFERRED_PER_F5 {
        report.push(CheckOutcome::ok(
            "manifest signing posture",
            format!(
                "signed=false, signature_status={SIGNATURE_STATUS_DEFERRED_PER_F5:?} \
                 (F5 unchanged per ADR-0029 §4)"
            ),
        ));
    } else if m.signed {
        report.push(CheckOutcome::fail(
            "manifest signing posture",
            format!(
                "manifest claims signed={} with signature_status={:?} — but PR-22's \
                 aberp-verify does NOT know how to verify a signature (F5 deferred); \
                 a newer aberp-verify with --public-key support may understand this bundle",
                m.signed, m.signature_status
            ),
        ));
    } else {
        report.push(CheckOutcome::fail(
            "manifest signing posture",
            format!(
                "signed=false but signature_status={:?} — expected {:?} per ADR-0029 §4 + \
                 ADR-0035 §6; unexpected string surfaces loud per CLAUDE.md rule 12",
                m.signature_status, SIGNATURE_STATUS_DEFERRED_PER_F5
            ),
        ));
    }

    if KNOWN_MIRROR_STATUSES.contains(&m.mirror_file_status.as_str()) {
        report.push(CheckOutcome::ok(
            "manifest mirror_file_status",
            format!("{:?} (recognised)", m.mirror_file_status),
        ));
    } else {
        report.push(CheckOutcome::fail(
            "manifest mirror_file_status",
            format!(
                "mirror_file_status={:?} is not one of the known strings {:?} — \
                 a future ADR-0030 amendment may have added a new status the \
                 verifier does not yet recognise",
                m.mirror_file_status, KNOWN_MIRROR_STATUSES
            ),
        ));
    }
}

/// Reconstruct typed [`Entry`] values from chain.jsonl lines, pushing
/// FAIL outcomes for any line that fails the structural decode.
/// Returns the successfully-reconstructed entries in input order
/// (line order = seq order per ADR-0029 §3).
fn reconstruct_entries(lines: &[ChainJsonlLine], report: &mut Report) -> Vec<Entry> {
    let mut entries = Vec::with_capacity(lines.len());
    let mut decode_failures = 0;
    for (idx, line) in lines.iter().enumerate() {
        match reconstruct_entry(line) {
            Ok(entry) => entries.push(entry),
            Err(e) => {
                decode_failures += 1;
                report.push(CheckOutcome::fail(
                    "per-entry decode",
                    format!("chain.jsonl line {} (seq={}): {:#}", idx + 1, line.seq, e),
                ));
            }
        }
    }
    if decode_failures == 0 {
        report.push(CheckOutcome::ok(
            "per-entry decode",
            format!(
                "{}/{} chain.jsonl lines decoded cleanly",
                entries.len(),
                lines.len()
            ),
        ));
    }
    entries
}

/// §3 check 7 — per-entry tenant pin.
fn check_tenant_pin(manifest: &Manifest, entries: &[Entry], report: &mut Report) {
    let mut divergent: Vec<u64> = Vec::new();
    for entry in entries {
        if entry.tenant_id.as_str() != manifest.tenant_id {
            divergent.push(entry.seq.as_u64());
        }
    }
    if divergent.is_empty() {
        report.push(CheckOutcome::ok(
            "per-entry tenant pin",
            format!(
                "{}/{} entries carry tenant_id={:?}",
                entries.len(),
                entries.len(),
                manifest.tenant_id
            ),
        ));
    } else {
        report.push(CheckOutcome::fail(
            "per-entry tenant pin",
            format!(
                "{} entries have tenant_id mismatched against manifest.tenant_id={:?} \
                 (cross-tenant contamination): seqs {:?}",
                divergent.len(),
                manifest.tenant_id,
                divergent
            ),
        ));
    }
}

/// §3 check 8 — recompute every entry's entry_hash via the canonical
/// CBOR encoder + SHA-256 (the one-place encoder per ADR-0021 §A12
/// re-exported by ADR-0035 §8); compare against the claimed
/// `entry_hash`. Per-entry tamper detection.
fn check_per_entry_hash(entries: &[Entry], report: &mut Report) {
    let mut failures: Vec<u64> = Vec::new();
    for entry in entries {
        let recomputed = compute_entry_hash(entry);
        if recomputed != entry.entry_hash {
            failures.push(entry.seq.as_u64());
            report.push(CheckOutcome::fail(
                "per-entry hash recomputation",
                format!(
                    "seq={}: recomputed entry_hash {} does not match claimed entry_hash {} \
                     (entry has been tampered with after it was written)",
                    entry.seq.as_u64(),
                    hex::encode(recomputed.as_bytes()),
                    hex::encode(entry.entry_hash.as_bytes()),
                ),
            ));
        }
    }
    if failures.is_empty() {
        report.push(CheckOutcome::ok(
            "per-entry hash recomputation",
            format!("{}/{} entries", entries.len(), entries.len()),
        ));
    }
}

/// §3 check 9/10/11 — consecutive-seq chain links + genesis anchor +
/// gap NOTEs. Per ADR-0035 §"Surfaced conflict 3" Reading B + §5.
fn check_chain_links_and_gaps(entries: &[Entry], tenant: &TenantId, report: &mut Report) {
    if entries.is_empty() {
        // Empty slice; the entries-count FAIL on check 5 already
        // surfaces this. No links to check.
        return;
    }
    // Genesis anchor (only fires if seq=1 is in the slice).
    let first = &entries[0];
    if first.seq.as_u64() == 1 {
        let genesis = genesis_hash(tenant);
        if first.prev_hash == genesis {
            report.push(CheckOutcome::ok(
                "genesis anchor (seq=1)",
                format!(
                    "prev_hash matches genesis_hash for tenant {:?}",
                    tenant.as_str()
                ),
            ));
        } else {
            report.push(CheckOutcome::fail(
                "genesis anchor (seq=1)",
                format!(
                    "seq=1 entry's prev_hash {} does not match genesis_hash {} \
                     for tenant {:?} — the chain's foundation is broken",
                    hex::encode(first.prev_hash.as_bytes()),
                    hex::encode(genesis.as_bytes()),
                    tenant.as_str()
                ),
            ));
        }
    }
    // Consecutive-seq link checks + gap NOTEs.
    let mut consecutive_ok = 0usize;
    let mut consecutive_fail = 0usize;
    let mut gap_count = 0usize;
    for w in entries.windows(2) {
        let (prev, next) = (&w[0], &w[1]);
        let p_seq = prev.seq.as_u64();
        let n_seq = next.seq.as_u64();
        if n_seq == p_seq + 1 {
            if next.prev_hash == prev.entry_hash {
                consecutive_ok += 1;
            } else {
                consecutive_fail += 1;
                report.push(CheckOutcome::fail(
                    "consecutive chain link",
                    format!(
                        "seq={} -> seq={}: next.prev_hash {} does not match prev.entry_hash {} \
                         (chain link broken at the slice's contiguous boundary)",
                        p_seq,
                        n_seq,
                        hex::encode(next.prev_hash.as_bytes()),
                        hex::encode(prev.entry_hash.as_bytes()),
                    ),
                ));
            }
        } else if n_seq > p_seq + 1 {
            gap_count += 1;
            report.push(CheckOutcome::note(
                "seq gap",
                format!(
                    "seq {} -> {} (delegated to manifest.chain_verified=true — \
                     the slice cannot re-verify across the gap from bundle bytes alone)",
                    p_seq, n_seq
                ),
            ));
        } else {
            // n_seq <= p_seq — out of order or duplicate.
            report.push(CheckOutcome::fail(
                "slice seq ordering",
                format!(
                    "seq {} appears after seq {} — chain.jsonl is not in ascending seq order \
                     (ADR-0029 §3 requires seq-ordered oldest-first)",
                    n_seq, p_seq
                ),
            ));
        }
    }
    if consecutive_fail == 0 {
        report.push(CheckOutcome::ok(
            "consecutive chain links",
            format!(
                "{}/{} consecutive pairs verified ({} gap(s) NOTED above)",
                consecutive_ok,
                consecutive_ok + consecutive_fail,
                gap_count
            ),
        ));
    }
}

/// §3 check 12 — every slice entry must be explained by the bundle's
/// scope.
///
/// For an **invoice** bundle this is ADR-0029 §2's any-id-field-equality
/// posture, mirrored: every entry's payload must reference the invoice
/// id in at least one id-shaped field.
///
/// For a **dispatch** bundle (ADR-0122) the rule is the writer's two-pass
/// one, mirrored in [`check_shipment_membership`].
fn check_bundle_membership(scope: &BundleScope, entries: &[Entry], report: &mut Report) {
    let invoice_id = match scope {
        BundleScope::Invoice(id) => id,
        BundleScope::Dispatch(id) => {
            check_shipment_membership(id, entries, report);
            return;
        }
    };
    let mut not_referencing: Vec<u64> = Vec::new();
    for entry in entries {
        let probe: Result<MembershipProbe, _> = serde_json::from_slice(&entry.payload);
        let matches = match probe {
            Ok(p) => p.matches(invoice_id),
            Err(_) => false,
        };
        if !matches {
            not_referencing.push(entry.seq.as_u64());
        }
    }
    if not_referencing.is_empty() {
        report.push(CheckOutcome::ok(
            "bundle membership",
            format!(
                "{}/{} entries reference invoice id {:?}",
                entries.len(),
                entries.len(),
                invoice_id
            ),
        ));
    } else {
        report.push(CheckOutcome::fail(
            "bundle membership",
            format!(
                "{} entries do not reference manifest scope id {:?} in any \
                 id-shaped field (silent-omission failure mode per CLAUDE.md rule 12): seqs {:?}",
                not_referencing.len(),
                invoice_id,
                not_referencing
            ),
        ));
    }
}

/// §3 check 12, shipment scope — the mirror of ADR-0122 §D1's two passes.
///
/// Pass 1: every entry naming the dispatch, over the three-field set.
/// Pass 2: every entry whose `qcr_id` is one pass 1 collected — ONE declared
/// hop, no closure, so an entry cannot justify itself by naming a report the
/// bundle does not otherwise explain.
///
/// The hop is why `qcr.report_issued` is legitimately in a shipment bundle
/// while carrying no `dsp_id`: it is the entry that pins `rendered_sha256`,
/// and without it in `chain.jsonl` the QC-document check has nothing to
/// verify a bundled PDF against.
fn check_shipment_membership(dsp_id: &str, entries: &[Entry], report: &mut Report) {
    let probes: Vec<ShipmentMembershipProbe> = entries
        .iter()
        .map(|e| serde_json::from_slice(&e.payload).unwrap_or_default())
        .collect();

    let mut explained: Vec<bool> = Vec::with_capacity(entries.len());
    let mut report_ids: BTreeSet<&str> = BTreeSet::new();
    for probe in &probes {
        let hit = probe.names_dispatch(dsp_id);
        if hit {
            // Empties never enter the set: this set is built FROM payloads,
            // so one row carrying `"qcr_id": ""` would otherwise explain
            // every entry with an empty `qcr_id`.
            if let Some(q) = probe.qcr_id() {
                report_ids.insert(q);
            }
        }
        explained.push(hit);
    }
    for (i, probe) in probes.iter().enumerate() {
        if !explained[i] {
            if let Some(q) = probe.qcr_id() {
                explained[i] = report_ids.contains(q);
            }
        }
    }

    let unexplained: Vec<u64> = entries
        .iter()
        .zip(&explained)
        .filter(|(_, ok)| !**ok)
        .map(|(e, _)| e.seq.as_u64())
        .collect();
    if unexplained.is_empty() {
        report.push(CheckOutcome::ok(
            "bundle membership",
            format!(
                "{}/{} entries belong to dispatch {dsp_id} (named directly, or reached by \
                 the one declared qcr_id hop)",
                entries.len(),
                entries.len()
            ),
        ));
    } else {
        report.push(CheckOutcome::fail(
            "bundle membership",
            format!(
                "{} entries neither name dispatch {dsp_id} nor carry a qcr_id this bundle \
                 explains (silent-omission failure mode per CLAUDE.md rule 12): seqs {:?}",
                unexplained.len(),
                unexplained
            ),
        ));
    }
}

/// §3 check 13/14 — per-NAV-bearing-entry XML pin + cross-totals.
///
/// For each entry whose EventKind carries verbatim NAV bytes per
/// ADR-0035 §4 + the bundle writer's `extract_nav_xml` exhaustive
/// match: find the matching `nav/<seq>_<kind>.xml` file in the
/// archive, decode the payload's request_xml or response_xml,
/// compare bytes, and check the root element matches the per-kind
/// expected list.
fn check_nav_xml_pins(
    entries: &[Entry],
    nav_files: &HashMap<String, Vec<u8>>,
    report: &mut Report,
) {
    let mut consumed_paths: BTreeSet<String> = BTreeSet::new();
    let mut ok_count = 0usize;
    let mut fail_count = 0usize;

    for entry in entries {
        let extraction = match extract_nav_xml(entry) {
            Ok(x) => x,
            Err(e) => {
                fail_count += 1;
                report.push(CheckOutcome::fail(
                    "NAV-XML payload decode",
                    format!("seq={}: {:#}", entry.seq.as_u64(), e),
                ));
                continue;
            }
        };
        let Some(payload_xml) = extraction.bytes else {
            // No NAV bytes expected for this entry (non-NAV-bearing
            // kind OR optional response_xml absent on a failure-class
            // entry).
            continue;
        };

        let archive_path = nav_archive_path(entry.seq.as_u64(), entry.kind.clone());
        consumed_paths.insert(archive_path.clone());
        let Some(file_bytes) = nav_files.get(&archive_path) else {
            fail_count += 1;
            report.push(CheckOutcome::fail(
                "NAV-XML file presence",
                format!(
                    "seq={} (kind={}): expected archive entry {} but it is absent from the bundle",
                    entry.seq.as_u64(),
                    entry.kind.as_str(),
                    archive_path
                ),
            ));
            continue;
        };
        if file_bytes != &payload_xml {
            fail_count += 1;
            report.push(CheckOutcome::fail(
                "NAV-XML byte equality",
                format!(
                    "seq={} (kind={}): payload's {} bytes do NOT match {} bytes \
                     (the bundle writer's verbatim-bytes contract is broken)",
                    entry.seq.as_u64(),
                    entry.kind.as_str(),
                    extraction.field_name,
                    archive_path,
                ),
            ));
            continue;
        }
        // Root-element pin per ADR-0035 §4 + ADR-0034 §10 Reading A
        // (two-root-element acceptance for InvoiceSubmissionResponse).
        if let Err(why) =
            check_root_element(entry.kind.clone(), extraction.field_name, &payload_xml)
        {
            fail_count += 1;
            report.push(CheckOutcome::fail(
                "NAV-XML root element pin",
                format!(
                    "seq={} (kind={}): {}",
                    entry.seq.as_u64(),
                    entry.kind.as_str(),
                    why
                ),
            ));
            continue;
        }
        ok_count += 1;
    }

    // Aggregate OK summary line (when no per-entry failure surfaced).
    if fail_count == 0 {
        report.push(CheckOutcome::ok(
            "NAV-XML pins",
            format!(
                "{} NAV-bearing entries verified (byte-equality + root-element pin per kind)",
                ok_count
            ),
        ));
    }

    // §3 check 14 — cross-totals. Surplus nav/*.xml files (those not
    // referenced by any entry) are a structural divergence per
    // CLAUDE.md rule 12 — surfacing the count loud rather than
    // silently ignoring orphaned files.
    let archive_nav_paths: BTreeSet<&String> = nav_files.keys().collect();
    let consumed_refs: BTreeSet<&String> = consumed_paths.iter().collect();
    let orphans: Vec<String> = archive_nav_paths
        .difference(&consumed_refs)
        .map(|s| (*s).clone())
        .collect();
    if orphans.is_empty() {
        report.push(CheckOutcome::ok(
            "NAV-XML file cross-totals",
            format!(
                "every nav/*.xml in the archive ({} file(s)) is referenced by an entry",
                nav_files.len()
            ),
        ));
    } else {
        report.push(CheckOutcome::fail(
            "NAV-XML file cross-totals",
            format!(
                "{} nav/*.xml file(s) in archive not referenced by any entry: {:?} \
                 (orphaned files surface loud per CLAUDE.md rule 12 — silent inclusion \
                 of unreferenced bytes is the wrong affordance)",
                orphans.len(),
                orphans
            ),
        ));
    }
}

/// ADR-0199 §D7 — the QC-report retention check.
///
/// ## What is being proved
///
/// ABERP stores **no PDF bytes**. It stores the SHA-256 of the bytes it
/// emitted at issuance, inside a hash-chained `qcr.report_issued` entry.
/// A `qc/<qcr_id>.pdf` file in a bundle is therefore a re-render handed to
/// an auditor, and the only question worth asking about it is: *do these
/// bytes hash to what the chain says was issued?*
///
/// Two independent things have to hold for a `PASS` here, and the check
/// fails loud on either:
///
/// 1. The bundled PDF's SHA-256 equals the `rendered_sha256` on the
///    matching `qcr.report_issued` entry. A tampered PDF fails.
/// 2. The chain entry itself is intact — but that is check 8's job, and
///    it runs on every entry including this one. Editing
///    `rendered_sha256` to match a doctored PDF therefore breaks the
///    entry hash, which breaks the chain link. **Both halves have to be
///    forged at once, and the second is what the hash chain exists to
///    make infeasible.**
///
/// A `qc/` file with no matching issued entry is a FAIL, not a NOTE: an
/// unexplained document in an evidence bundle is exactly the thing an
/// evidence bundle must not contain.
///
/// An issued report with no bundled PDF is NOT a failure — bundles are
/// per-invoice slices and most of them carry no QC document at all.
fn check_qc_report_pins(
    entries: &[Entry],
    qc_files: &HashMap<String, Vec<u8>>,
    report: &mut Report,
) {
    use sha2::{Digest, Sha256};

    /// The subset of the `qcr.report_issued` payload this check reads.
    #[derive(Deserialize)]
    struct IssuedPayload {
        qcr_id: String,
        rendered_sha256: Option<String>,
        report_number: Option<String>,
    }

    let mut checked = 0usize;
    let mut expected_paths: BTreeSet<String> = BTreeSet::new();

    for entry in entries {
        if entry.kind != EventKind::QcReportIssued {
            continue;
        }
        let issued: IssuedPayload = match serde_json::from_slice(&entry.payload) {
            Ok(p) => p,
            Err(e) => {
                report.push(CheckOutcome::fail(
                    "qc report payload",
                    format!(
                        "seq {} qcr.report_issued payload does not decode: {e}",
                        entry.seq.as_u64()
                    ),
                ));
                continue;
            }
        };
        let path = qc_archive_path(&issued.qcr_id);
        expected_paths.insert(path.clone());
        let Some(bytes) = qc_files.get(&path) else {
            // Not bundled — legitimate and common. Nothing to check.
            continue;
        };
        let Some(pinned) = issued.rendered_sha256.as_deref() else {
            report.push(CheckOutcome::fail(
                "qc report SHA pin",
                format!(
                    "bundle carries {path} but its qcr.report_issued entry (seq {}) \
                     records no rendered_sha256 — the document cannot be verified",
                    entry.seq.as_u64()
                ),
            ));
            continue;
        };
        let actual = hex::encode(Sha256::digest(bytes));
        if actual.eq_ignore_ascii_case(pinned.trim()) {
            checked += 1;
        } else {
            report.push(CheckOutcome::fail(
                "qc report SHA pin",
                format!(
                    "{path} hashes to {actual} but the chain pins {pinned} \
                     (report {} , seq {}) — the bundled document is NOT the one that \
                     was issued",
                    issued.report_number.as_deref().unwrap_or("(unnumbered)"),
                    entry.seq.as_u64()
                ),
            ));
        }
    }

    // Cross-total: every qc/ file must be explained by an issued entry.
    let archive_paths: BTreeSet<&String> = qc_files.keys().collect();
    let orphans: Vec<&&String> = archive_paths
        .iter()
        .filter(|p| !expected_paths.contains(**p))
        .collect();
    if orphans.is_empty() {
        report.push(CheckOutcome::ok(
            "qc report SHA pin",
            format!(
                "{checked}/{} bundled QC report(s) hash to their chain-pinned SHA-256",
                qc_files.len()
            ),
        ));
    } else {
        report.push(CheckOutcome::fail(
            "qc report cross-totals",
            format!(
                "{} qc/ file(s) have no matching qcr.report_issued entry: {}",
                orphans.len(),
                orphans
                    .iter()
                    .map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
}

/// The verbatim NAV bytes extracted from an entry's payload (if
/// any), plus the field name they came from. The field name is
/// used in operator-visible diagnostics so an inspector reading a
/// FAIL knows whether the divergence was on the request side or
/// the response side.
struct NavExtraction {
    bytes: Option<Vec<u8>>,
    field_name: &'static str,
}

/// Extract the verbatim NAV bytes from an entry's typed payload.
/// Returns `Ok(NavExtraction { bytes: None, .. })` for non-NAV-
/// bearing kinds OR for kinds where the verbatim bytes are
/// optional and the payload's field is absent. Returns `Err(_)`
/// only when the payload bytes fail typed JSON decode — that's a
/// schema-drift concern the verifier must surface.
///
/// The match is exhaustive on EventKind so a future variant
/// addition forces a contributor decision: does the new kind carry
/// NAV bytes? Mirrors the bundle writer's `extract_nav_xml`
/// exhaustive match.
fn extract_nav_xml(entry: &Entry) -> anyhow::Result<NavExtraction> {
    use anyhow::Context;

    // Minimal per-kind payload shapes — only the verbatim-byte
    // fields the verifier needs. Per CLAUDE.md rule 2 the verifier
    // does NOT pull in the full audit_payloads types from
    // apps/aberp; it deserializes against the minimal field set.
    #[derive(Deserialize)]
    struct WithRequestXml {
        request_xml: Vec<u8>,
    }
    #[derive(Deserialize)]
    struct WithResponseXml {
        response_xml: Vec<u8>,
    }
    #[derive(Deserialize)]
    struct WithOptionalResponseXml {
        response_xml: Option<Vec<u8>>,
    }
    #[derive(Deserialize)]
    struct CheckPerformedShape {
        // request_xml is required per ADR-0033 §2; response_xml is
        // Option per the same. The verifier surfaces only the
        // response side as the per-entry nav file (mirror of the
        // bundle writer's posture per `extract_nav_xml`).
        response_xml: Option<Vec<u8>>,
    }

    let bytes_and_field: (Option<Vec<u8>>, &'static str) = match entry.kind {
        EventKind::InvoiceSubmissionAttempt => {
            let p: WithRequestXml = serde_json::from_slice(&entry.payload)
                .context("decode InvoiceSubmissionAttempt request_xml")?;
            (Some(p.request_xml), "request_xml")
        }
        EventKind::InvoiceSubmissionResponse => {
            let p: WithResponseXml = serde_json::from_slice(&entry.payload)
                .context("decode InvoiceSubmissionResponse response_xml")?;
            (Some(p.response_xml), "response_xml")
        }
        EventKind::InvoiceAckStatus => {
            let p: WithResponseXml = serde_json::from_slice(&entry.payload)
                .context("decode InvoiceAckStatus response_xml")?;
            (Some(p.response_xml), "response_xml")
        }
        EventKind::InvoiceAnnulmentSubmissionAttempt => {
            let p: WithRequestXml = serde_json::from_slice(&entry.payload)
                .context("decode InvoiceAnnulmentSubmissionAttempt request_xml")?;
            (Some(p.request_xml), "request_xml")
        }
        EventKind::InvoiceAnnulmentSubmissionResponse => {
            let p: WithResponseXml = serde_json::from_slice(&entry.payload)
                .context("decode InvoiceAnnulmentSubmissionResponse response_xml")?;
            (Some(p.response_xml), "response_xml")
        }
        EventKind::InvoiceAnnulmentAckStatus => {
            let p: WithResponseXml = serde_json::from_slice(&entry.payload)
                .context("decode InvoiceAnnulmentAckStatus response_xml")?;
            (Some(p.response_xml), "response_xml")
        }
        EventKind::InvoiceAnnulmentReceiverConfirmation => {
            let p: WithResponseXml = serde_json::from_slice(&entry.payload)
                .context("decode InvoiceAnnulmentReceiverConfirmation response_xml")?;
            (Some(p.response_xml), "response_xml")
        }
        EventKind::InvoiceSubmissionAttemptFailed => {
            let p: WithOptionalResponseXml = serde_json::from_slice(&entry.payload)
                .context("decode InvoiceSubmissionAttemptFailed response_xml")?;
            (p.response_xml, "response_xml")
        }
        EventKind::InvoiceCheckPerformed => {
            let p: CheckPerformedShape = serde_json::from_slice(&entry.payload)
                .context("decode InvoiceCheckPerformed response_xml")?;
            (p.response_xml, "response_xml")
        }
        // Non-NAV-bearing kinds — no archive file expected. The
        // match is exhaustive per the bundle writer's mirror; a
        // future EventKind variant requires a contributor decision
        // here AND in the writer.
        EventKind::Test
        | EventKind::InvoiceSequenceReserved
        | EventKind::InvoiceDraftCreated
        | EventKind::InvoiceRetryRequested
        | EventKind::InvoiceMarkedAbandoned
        | EventKind::InvoiceStornoIssued
        | EventKind::InvoiceModificationIssued
        | EventKind::InvoiceTechnicalAnnulmentRequested
        // PR-70 / ADR-0039 §2 — operational mark-as-paid carries no
        // NAV-side XML (purely local audit metadata); mirrors the
        // bundle writer's "no nav/ file" arm in
        // `export_invoice_bundle::extract_nav_xml`.
        | EventKind::InvoicePaymentRecorded
        // PR-92 / ADR-0047 §4 — operational SMTP-emailed entry; no
        // NAV-side XML (the audit payload carries the recipient +
        // subject + outcome only). Mirrors the bundle writer.
        | EventKind::InvoiceEmailedSent
        // S166 — system-lifecycle first-prod-launch acknowledgement;
        // no NAV-side XML. Mirrors the bundle writer's no-bytes arm.
        | EventKind::FirstProdLaunchAcknowledged
        // S171 — system-lifecycle upgrade-snapshot mismatch; no
        // NAV-side XML. Mirrors the bundle writer's no-bytes arm.
        | EventKind::UpgradeSnapshotMismatch
        // S177 / PR-177 — AP-side incoming-invoice events. The raw
        // NAV InvoiceData XML for incoming invoices (when present) is
        // stored on the filesystem at
        // `~/.aberp/<tenant>/ap-artifacts/<apinv_id>.xml`, NOT in the
        // audit payload. The payload's `nav_xml_sha256` is the
        // tamper-detection hash; the verifier mirrors the bundle
        // writer's no-bytes posture for these kinds. They are also
        // `system.`-prefixed so they never reach a per-outgoing-
        // invoice export bundle anyway.
        | EventKind::IncomingInvoiceIngested
        | EventKind::IncomingInvoiceStatusChanged
        // S178 / PR-178 — AP-side auto-sync cycle-completion event.
        // Same posture as the other AP-side kinds: `system.`-scoped,
        // no NAV-side XML on the payload (cycle summary only).
        | EventKind::IncomingInvoiceSyncCycleCompleted
        // S180 / PR-180 — NAV-as-DR restore event. Same posture as the
        // AP-side kinds: `system.`-scoped, no NAV-side XML on the
        // payload (v1 is digest-only). A future v2 that calls
        // queryInvoiceData per row could pin XML bytes on disk; today
        // the verifier mirrors the bundle writer's no-bytes posture.
        | EventKind::InvoiceRestoredFromNav
        // S210 / PR-204 — quote-intake daemon cycle event.
        // `system.`-scoped; the payload is poll telemetry, not NAV
        // XML bytes. Same no-bytes posture as the other system kinds.
        | EventKind::QuoteIntakePollCompleted
        // S213 / PR-209 — graceful-shutdown coordinator's per-shutdown
        // event. `system.`-scoped; the payload names registered
        // daemons + their clean/timeout outcome, not NAV bytes.
        | EventKind::DaemonShutdownCompleted
        // S220 / PR-217 — buyer-backfill cycle event. `system.`-scoped;
        // the payload carries cycle counters, not NAV bytes (the
        // per-row NAV bytes ride the row's NULL→filled customer_name
        // delta, observed via list_restored).
        | EventKind::RestoreBuyerBackfillCycleCompleted
        // S220 / PR-217 — operator-paced manual partner link on a
        // restored row. `system.`-scoped; the payload is an
        // operator-decision record, no NAV bytes.
        | EventKind::ExtNavPartnerManualLink
        // S261 / PR-250 — aggregate restore-batch-summary event. One
        // per confirmed wizard run; `system.`-scoped. Payload carries
        // batch counters + the NAV invoice-number-list checksum, NOT
        // NAV XML bytes (the per-row `InvoiceRestoredFromNav` entries
        // carry the per-invoice lineage). Same no-bytes posture.
        | EventKind::RestoreFromNavRun
        // S228 / PR-224 / ADR-0060 — Stage 3 manufacturing-execution
        // adapter event. `mes.`-prefixed (not invoice / not system —
        // a third prefix family); the payload carries the canonical
        // event subtype + adapter name, no NAV bytes. The `mes.*`
        // prefix means these entries never enter a per-outgoing-
        // invoice export bundle in the first place (the bundle
        // writer's `invoice.*` glob excludes them), but the
        // exhaustive match still requires acknowledgement here.
        | EventKind::MesAdapterEvent
        // S231 / PR-227 / ADR-0061 — inventory stock-movement event.
        // Same `mes.*` prefix family as MesAdapterEvent (Stage 3
        // modules share the prefix per ADR-0061 §4); payload carries
        // typed inventory deltas, no NAV bytes. Excluded from the
        // per-OUTGOING-invoice bundle by the `invoice.*` glob; this
        // arm exists for exhaustiveness only.
        | EventKind::StockMovementRecorded
        // S232 / PR-228 / ADR-0062 — Work Order create + state-change
        // + per-op state-change events. `mes.*` family per ADR-0062 §4
        // — shop-floor lifecycle, never an outgoing-invoice surface.
        // Payloads carry typed lifecycle deltas (wo_id, from_state,
        // to_state, routing_op_ids, actor); no NAV bytes. Excluded
        // from the per-OUTGOING-invoice bundle by the `invoice.*` glob;
        // this arm exists for exhaustiveness only.
        | EventKind::WorkOrderCreated
        | EventKind::WorkOrderStateChanged
        | EventKind::RoutingOpStateChanged
        // S233 / PR-229 / ADR-0063 — QA-queue events. `mes.*` family
        // per ADR-0063 §5; QA inspections belong to routing-ops on
        // work orders, never to an outgoing invoice. Excluded from
        // the per-OUTGOING-invoice bundle by the `invoice.*` glob;
        // this arm exists for exhaustiveness only.
        | EventKind::QaInspectionCreated
        | EventKind::QaInspectionDecided
        // S234 / PR-230 / ADR-0064 — Dispatch-board events. `mes.*`
        // family per ADR-0064 §6; dispatches belong to work orders on
        // the manufacturing side, never to an outgoing invoice. The
        // `spawned_invoice_id` field on `DispatchShipped` points AT a
        // Stage 1 invoice draft but does NOT carry NAV bytes itself.
        // Excluded from the per-OUTGOING-invoice bundle by the
        // `invoice.*` glob; this arm exists for exhaustiveness only.
        | EventKind::DispatchCreated
        | EventKind::DispatchShipped
        // S236 / PR-230b — pre-allocation invoice-draft staging event.
        // Payload is keyed by a `drf_<ULID>` id, not an `inv_<ULID>`;
        // staged-then-deleted drafts never get a NAV-bound invoice id
        // and so never reach a per-OUTGOING-invoice bundle. On promotion
        // the operator's Issue click fires the canonical
        // `InvoiceSequenceReserved` + `InvoiceDraftCreated` pair against
        // the freshly minted `inv_*`. Mirror of the bundle writer's
        // posture in `export_invoice_bundle::extract_nav_xml`.
        | EventKind::InvoiceStaged
        // S239 / PR-233 — pre-allocation invoice-draft DELETION event.
        // Same prefix-family + bundle-exclusion rationale as
        // `InvoiceStaged`: payload is keyed by `drf_<ULID>` not
        // `inv_<ULID>`, so the per-OUTGOING-invoice bundle's id-filter
        // never matches a draft-deletion row. No NAV bytes carried.
        | EventKind::InvoiceDraftDeleted
        // S255 / PR-244 — quote-pickup event. Same `drf_<ULID>` keying
        // (the payload references the staged draft); bundle excludes
        // by the standard `inv_<ULID>` id-filter. No NAV bytes.
        | EventKind::InvoicePickedUpFromQuote
        // S256 / PR-245 — quote-intake hardening kinds. `system.`-scoped
        // sister-service staging telemetry (per-cycle heartbeat, per-row
        // arrival, structured failure); poll counters + quote_ids, never
        // NAV XML bytes. Same no-bytes posture as
        // `QuoteIntakePollCompleted` (which these supersede / accompany).
        | EventKind::QuoteIntakePollAttempted
        | EventKind::QuoteIntakeRowAdded
        | EventKind::QuoteIntakePollFailed
        // S257 / PR-246 — adapter-config CRUD kinds. `mes.`-scoped
        // operator configuration (kind / host / port / friendly name);
        // never carry NAV XML bytes, never sweep a per-OUTGOING-invoice
        // bundle.
        | EventKind::AdapterAdded
        | EventKind::AdapterUpdated
        | EventKind::AdapterRemoved
        // S258 / PR-247 — adapter health-transition telemetry. `mes.`-
        // scoped runtime observation (adapter_id / from_state / to_state
        // / ts); never carries NAV XML bytes, never sweeps a per-
        // OUTGOING-invoice bundle.
        | EventKind::AdapterHealthTransitioned
        // S266 / PR-255 — material-catalogue CRUD + storefront-push
        // kinds (`quote.*`). Auto-quoting tunable-table operator
        // configuration / outbound notification; never carry NAV XML
        // bytes, never sweep a per-OUTGOING-invoice bundle.
        | EventKind::MaterialCatalogueChanged
        | EventKind::MaterialCataloguePushed
        // S267 / PR-256 — quoting tunables CRUD kinds (`quote.*`):
        // complexity rules, tolerance multipliers, global parameters
        // singleton, and per-material × stock-status price adjustments.
        // Same posture as the S266 catalogue kinds — operator-managed
        // tunable-table edits; never carry NAV XML bytes, never sweep a
        // per-OUTGOING-invoice bundle.
        | EventKind::ComplexityRulesChanged
        | EventKind::ToleranceMultipliersChanged
        | EventKind::ParametersChanged
        | EventKind::StockAdjustmentsChanged
        // S271 / PR-260 — EVE addendum 2 stale-stock guard
        // (`quote.*`). Carries the quote_id + the snapshot/current
        // stock_status strings the SPA list route observed; no NAV
        // XML bytes. Same posture as the S266/S267 kinds above —
        // operator-display recompute outcome, never sweeps a per-
        // OUTGOING-invoice bundle.
        | EventKind::QuoteStockAlertTriggered
        // S272 / PR-261 — DEAL-saga kinds (`quote.*`). The three ride
        // a single tx — top-level `QuoteDealIssued` + the SO/WO
        // placeholder kinds. Quote-scoped operator action; no NAV
        // bytes; never swept by the per-OUTGOING-invoice bundle.
        | EventKind::QuoteDealIssued
        | EventKind::QuoteSalesOrderCreated
        | EventKind::QuoteWorkOrderCreated
        // S273 / PR-262 / ADR-0069 — material-state-machine kinds
        // (`inventory.*`). The DEAL saga emits `MaterialCommitted`
        // alongside the three `quote.*` siblings; the other three are
        // defined for future handlers (storefront indicative-quote
        // hook, workshop Work-Order-Complete hook, operator reservation
        // cancel). All inventory-strand operator/system actions; no
        // NAV bytes; never swept by the per-OUTGOING-invoice bundle.
        | EventKind::MaterialReserved
        | EventKind::MaterialCommitted
        | EventKind::MaterialConsumed
        | EventKind::MaterialReleased
        // S279 / PR-265 — pricing-pipeline kinds (`quote.*`). Six-stage
        // daemon-driven auto-quoting flow (fetch → extract → price →
        // render → post / failed). Same posture as the S271/S272 kinds —
        // quote-strand telemetry, no NAV XML bytes carried, never sweeps
        // a per-OUTGOING-invoice bundle.
        | EventKind::QuotePricingFetched
        | EventKind::QuotePricingExtracted
        | EventKind::QuotePricingPriced
        | EventKind::QuotePricingRendered
        | EventKind::QuotePricingPosted
        | EventKind::QuotePricingFailed
        // S281 / PR-266 — email-relay kinds (`email.*` family). Per
        // ADR-0007 the storefront emails relay through ABERP's SMTP
        // via `POST /api/internal/send-email`. The audit payload
        // carries `submitter` + `recipient_hash` + `subject` +
        // `byte_size` — never NAV XML bytes. The `email.*` prefix
        // family excludes the per-OUTGOING-invoice bundle by glob;
        // this arm exists for exhaustiveness only.
        | EventKind::EmailRelayQueued
        | EventKind::EmailRelaySent
        | EventKind::EmailRelayFailed
        // S282 / PR-267 — pipeline-python-resolve kind (`quote.*`).
        // Daemon-spawn telemetry; payload carries resolution_kind /
        // resolved_path / module_importable, never NAV XML bytes.
        // Never sweeps a per-OUTGOING-invoice bundle.
        | EventKind::PipelinePythonResolved
        // S286 / PR-268 — pricing-daemon-panicked kind (`quote.*`).
        // Supervisor-recovery telemetry; payload carries panic_msg /
        // restart_count / last_known_quote_id, never NAV XML bytes.
        // Never sweeps a per-OUTGOING-invoice bundle.
        | EventKind::QuotePricingDaemonPanicked
        // S288 / PR-269 — one-shot pricing-jobs index-migrated kind
        // (`quote.*`). Boot-time migration record; payload carries
        // tenant_id / index_name / dropped_at, never NAV XML bytes.
        // Never sweeps a per-OUTGOING-invoice bundle.
        | EventKind::QuotePricingJobsIndexMigrated
        // S290 / PR-271 — failure-classifier verdict kind (`quote.*`).
        // Companion to QuotePricingFailed; payload carries failure_kind /
        // last_error / attempt_n, never NAV XML bytes. Never sweeps a
        // per-OUTGOING-invoice bundle.
        | EventKind::QuotePricingFailureClassified
        // S307 / PR-276 — email-outbox poll-daemon kinds (`quote.*` family).
        // Daemon polls the storefront `/api/internal/email-queue` per
        // ADR-0009 and delivers via ABERP's SMTP. Payload carries
        // submitter / queue_row_id / recipient_hash / subject / byte_size /
        // outcome — never NAV XML bytes. Exhaustiveness arm only; this
        // family's verifier is the bytes-trip checked elsewhere via the
        // payload type's serde round-trip pin.
        | EventKind::EmailOutboxFetched
        | EventKind::EmailOutboxClaimed
        | EventKind::EmailOutboxSent
        | EventKind::EmailOutboxFailed
        // S325 / PR-25 — customer-PDF re-render audit family. App-layer
        // JSON payloads (quote_id / feature_graph_hash / outcome /
        // failure_kind), never NAV XML bytes. Exhaustiveness arm only.
        | EventKind::QuotePdfRerenderEnqueued
        | EventKind::QuotePdfRerendered
        | EventKind::QuotePdfRerenderFailed
        // S347 / PR-39 — priced-writeback transport verdict. App-layer JSON
        // payload (quote_id / outcome tag / http_status / content_type /
        // body_excerpt), never NAV XML bytes. Exhaustiveness arm only.
        | EventKind::QuotePricedWritebackOutcome
        // S348 / PR-39 — list-poll transport verdict. Same app-layer JSON
        // shape minus quote_id; never NAV XML bytes. Exhaustiveness arm only.
        | EventKind::QuotePollOutcome
        // S350 / PR-39 — operator material-grade edit. App-layer JSON
        // payload (quote_id / old_grade / new_grade / previous_state /
        // operator_user_id), never NAV XML bytes. Exhaustiveness arm only.
        | EventKind::QuotePricingMaterialEdited
        // S391/F — operator deletion of a Failed pricing-job row. App-layer
        // JSON payload (quote_id / previous_state / attempt_n / error_*),
        // never NAV XML bytes. Exhaustiveness arm only.
        | EventKind::QuotePricingFailureDeleted
        // S354 / PR-42 — operator accept-on-behalf. App-layer JSON
        // payload (quote_id / channel / note / operator_user_id /
        // outcome tag), never NAV XML bytes. Exhaustiveness arm only.
        | EventKind::QuotePricingOperatorAccepted
        // S403 — operator REFUSE-with-reason. App-layer JSON payload
        // (quote_id / reason / operator_user_id / refused_at), never
        // NAV XML bytes. Exhaustiveness arm only.
        | EventKind::QuoteOperatorRefused
        // S355 / PR-43 — personnel.* access-trail family (ADR-0073).
        // Defense-grade identity / signature / access-decision rows;
        // app-layer JSON payloads (operator_id / resource_kind /
        // signature_algorithm / …), never NAV XML bytes. `personnel.*`-not-
        // `invoice.*` posture; never sweeps a per-OUTGOING-invoice bundle.
        // Exhaustiveness arm only.
        | EventKind::PersonnelIdRegistered
        | EventKind::PersonnelSignatureApplied
        | EventKind::PersonnelAccessGranted
        | EventKind::PersonnelAccessDenied
        // S357 / PR-44 — material.* traceability family (ADR-0074).
        // Cert-attach record + heat/lot-assign state transition; app-layer
        // JSON payloads (material_id / cert_kind / lot_id / heat_id / …),
        // never NAV XML bytes. `material.*`-not-`invoice.*` posture; never
        // sweeps a per-OUTGOING-invoice bundle. Exhaustiveness arm only.
        | EventKind::MaterialCertAttached
        | EventKind::MaterialHeatLotAssigned
        // S432 (ADR-0085) — heat-lot traceability firing-site kinds.
        | EventKind::MaterialWoBlockedNoHeatLot
        | EventKind::MaterialMtrUploaded
        | EventKind::MaterialTraceabilityViewed
        // S358 / PR-45 — part.* per-unit serialization family (ADR-0075).
        // Serial-assign record + UID-mark state transition; app-layer JSON
        // payloads (part_id / serial_number / uid_iri / uid_construct_code / …),
        // never NAV XML bytes. `part.*`-not-`invoice.*` posture; never sweeps a
        // per-OUTGOING-invoice bundle. Exhaustiveness arm only.
        | EventKind::PartSerialAssigned
        | EventKind::PartUidMarked
        // S438 (ADR-0089) — part.* per-unit UID-marking firing-site kinds:
        // shipment refusal when units are unmarked + the Part UID Lookup
        // record-of-access. Same `part.*` JSON-payload posture; never NAV XML
        // bytes. Exhaustiveness arm only.
        | EventKind::WoBlockedNoPartUid
        | EventKind::PartTraceabilityViewed
        // S359 / PR-46 — export.* export-control family (ADR-0076).
        // Classification record + access-check decision + shipment-logged
        // export; app-layer JSON payloads (entity_kind / jurisdiction / eccn /
        // decision / shipment_id / …), never NAV XML bytes. `export.*`-not-
        // `invoice.*` posture; never sweeps a per-OUTGOING-invoice bundle.
        // Exhaustiveness arm only.
        | EventKind::ExportClassificationSet
        | EventKind::ExportAccessCheck
        | EventKind::ExportShipmentLogged
        // S360 / PR-47 — cui.* Controlled-Unclassified-Information family
        // (ADR-0077). Marking-applied record + access-event decision; app-layer
        // JSON payloads (entity_kind / cui_marking_str / decision / …), never
        // NAV XML bytes, and never the controlled content itself. `cui.*`-not-
        // `invoice.*` posture; never sweeps a per-OUTGOING-invoice bundle.
        // Exhaustiveness arm only.
        | EventKind::CuiMarkingApplied
        | EventKind::CuiAccessEvent
        // S361 / PR-48 — supplier.* Approved-Vendor-List family (ADR-0078).
        // DPAS-priority-set record + export-screened decision; app-layer JSON
        // payloads (partner_id / dpas_rating / screening_result / …), never NAV
        // XML bytes. `supplier.*`-not-`invoice.*` posture; never sweeps a
        // per-OUTGOING-invoice bundle. Exhaustiveness arm only.
        | EventKind::SupplierDpasPrioritySet
        | EventKind::SupplierExportScreened
        // S431 (ADR-0084) — supplier.* AVL CRUD + vendor-status PO-gate family.
        // Vendor id / partner id / status tokens / category tokens / reviewer
        // login / overdue + block stamps; app-layer JSON payloads, never NAV XML
        // bytes. `supplier.*`-not-`invoice.*` posture; never sweeps a
        // per-OUTGOING-invoice bundle. Exhaustiveness arm only.
        | EventKind::AvlVendorAdded
        | EventKind::AvlVendorStatusChanged
        | EventKind::AvlVendorRevoked
        | EventKind::AvlScreeningOverdue
        | EventKind::PoBlockedByVendorStatus
        // S362 / PR-49 — incident.* cyber-incident-reporting family (ADR-0079).
        // Cyber-incident-detected record (DFARS 252.204-7012(c)(1) 72-hour
        // clock); app-layer JSON payloads (detected_at_ms / severity /
        // cdi_affected / detection_source / …), never NAV XML bytes, and never
        // raw log dumps. `incident.*`-not-`invoice.*` posture; never sweeps a
        // per-OUTGOING-invoice bundle. Exhaustiveness arm only.
        | EventKind::IncidentCyberDetected
        // S394 — operator changed the `[seller.numbering]` template. App-layer
        // JSON payload (old/new start_value / reset_policy / rendered_preview /
        // actor), never NAV XML bytes. `system.*`-not-`invoice.*` posture; a
        // config-lifecycle row, never swept by a per-OUTGOING-invoice bundle.
        // Exhaustiveness arm only.
        | EventKind::NumberingTemplateChanged
        // S426 / ADR-0082 — snapshot.* DB-snapshot operations family. Seq /
        // timestamp / source-SHA-256 / counts; app-layer JSON payloads, never
        // NAV XML bytes. `snapshot.*`-not-`invoice.*` posture; never sweeps a
        // per-OUTGOING-invoice bundle. Exhaustiveness arm only.
        | EventKind::SnapshotCreated
        | EventKind::SnapshotValidationFailed
        | EventKind::SnapshotRestored
        | EventKind::SnapshotPruned
        // ADR-0116 D2 — evidence.* recovery-evidence lifecycle family.
        // Source/destination paths, byte size, verified SHA-256, incident
        // tag; app-layer JSON payload, never NAV XML bytes. A durability-ops
        // row, never swept by a per-OUTGOING-invoice bundle. Exhaustiveness
        // arm only.
        | EventKind::EvidenceArchived
        | EventKind::DbAutoRecovered
        // S427 — mes.* machine master-data + quote.* lead-time family.
        // Machine id / name / family / capacity knobs, quote id + day
        // counts, fallback hours; app-layer JSON payloads, never NAV XML
        // bytes. Master-data / pricing-ops rows, never sweep a
        // per-OUTGOING-invoice bundle. Exhaustiveness arm only.
        | EventKind::MachineCreated
        | EventKind::MachineEdited
        | EventKind::MachineArchived
        | EventKind::QuoteLeadTimeOverridden
        | EventKind::QuotingMachinesEmptyFallback
        // S428 — partner.customer_type + quote.* margin-profile / margin
        // family. Partner id + customer type, profile id + margin knobs,
        // quote id + realized/floor margin %; app-layer JSON payloads,
        // never NAV XML bytes. Master-data / pricing-ops rows, never sweep
        // a per-OUTGOING-invoice bundle. Exhaustiveness arm only.
        | EventKind::PartnerCustomerTypeChanged
        | EventKind::MarginProfileCreated
        | EventKind::MarginProfileEdited
        | EventKind::MarginProfileArchived
        | EventKind::QuoteMarginBelowFloor
        | EventKind::QuoteUsingGlobalMargin
        | EventKind::QuoteMarginOverridden
        | EventKind::QuoteMarginFloorOverridden
        // S429 — calibration audit rows: app-layer JSON, never NAV XML.
        | EventKind::QuoteCalibrationSampleRecorded
        | EventKind::QuoteCalibrationSampleSkipped
        | EventKind::QuoteCalibrationApplied
        | EventKind::QuoteCalibrationCoefficientShifted
        // S430 — CAD-blob crypto/read-audit rows: app-layer JSON, never NAV XML.
        | EventKind::CadBlobKeyProvisioned
        | EventKind::CadBlobRead
        | EventKind::CadBlobLegacyPlaintextRead
        | EventKind::TenantCreated
        | EventKind::TenantSwitchRequested
        | EventKind::TenantSwitched
        | EventKind::TenantArchived
        | EventKind::TenantRestored
        | EventKind::TenantDemoSeeded
        // S434 — NAV-off tenant/invoice rows: app-layer JSON, never NAV XML.
        | EventKind::TenantNavToggled
        | EventKind::TenantSellerSetupOptional
        | EventKind::TenantSellerRegionConfigured
        | EventKind::InvoiceLocalOnlyEmitted
        // S439 (ADR-0090) — ncr.* / capa.* quality-management family. NCR
        // lifecycle + escalation + open-NCR shipment block + CAPA lifecycle;
        // app-layer JSON payloads (ncr_id / severity / state tokens / capa_id /
        // verdict / …), never NAV XML bytes. `ncr.*`/`capa.*`-not-`invoice.*`
        // posture; never sweeps a per-OUTGOING-invoice bundle. Exhaustiveness
        // arm only.
        | EventKind::NcrCreated
        | EventKind::NcrStateChanged
        | EventKind::NcrEscalated
        | EventKind::NcrClosed
        | EventKind::WoBlockedByOpenNcr
        | EventKind::NcrShipmentWaiverGranted
        | EventKind::NcrShipmentWaiverRevoked
        // ADR-0129 — cam.* CNC program records: app-layer JSON, never NAV XML.
        | EventKind::CamProgramDrafted
        | EventKind::CamProgramStateChanged
        | EventKind::CapaCreated
        | EventKind::CapaApproved
        | EventKind::CapaEffectivenessReviewed
        | EventKind::CapaClosed
        // S440 (ADR-0068) — po.* purchase-order rows carry app-layer JSON
        // (po_id / po_number / line + receipt data), never NAV XML bytes.
        // Exhaustiveness arm only.
        | EventKind::PoCreated
        | EventKind::PoLineAdded
        | EventKind::PoIssued
        | EventKind::PoReceiptRecorded
        | EventKind::PoPartiallyReceived
        | EventKind::PoReceived
        | EventKind::PoClosed
        | EventKind::PoCancelled
        | EventKind::PoIncomingInspectionFailed
        // S441 (ADR-0086/0087/0088) — DÁP/QES audit-chain rows (auth.* /
        // audit.*) carry app-layer JSON (session ids, pubkeys, anchor
        // metadata), NEVER NAV XML bytes. Exhaustiveness arm only.
        | EventKind::DapLoginInitiated
        | EventKind::DapLoginCompleted
        | EventKind::DapLoginFailed
        | EventKind::DapLoginFallback
        | EventKind::SessionOpened
        | EventKind::SessionClosed
        | EventKind::SessionCrashRecovered
        | EventKind::TimestampAnchorTaken
        | EventKind::TimestampAnchorDelayed
        | EventKind::ServiceSessionOpened
        | EventKind::ServiceSessionEndorsed
        | EventKind::ServiceSessionClosed
        // S443 (ADR-0092) — QC inspection / probe ingestion kinds carry no
        // NAV invoice bytes (quality/manufacturing, not the §169 path).
        | EventKind::QcInspectionRecorded
        | EventKind::QcInspectionPassed
        | EventKind::QcInspectionFailed
        | EventKind::QcAutoNcrCreated
        | EventKind::QcProbeCalibrationStaleWarning
        | EventKind::QcProbeIngestionFailed
        // D-PRICEQ — pricing-pipeline cycle roll-up + operator Retry click.
        // Both are quoting-daemon operational events on the storefront side
        // of the house; neither ever carries NAV invoice bytes (a quote is
        // not an invoice — nothing on this path has been near the §169 XML).
        | EventKind::QuotePricingCycleOutcome
        | EventKind::QuotePricingJobRetried
        // ADR-0199 — the `qcr.*` QC-report family. NO NAV bytes: a QC
        // report is a customer- and auditor-facing manufacturing record
        // that never reaches a NAV endpoint. `qcr.report_issued` carries a
        // `rendered_sha256`, NOT document bytes — the bytes are never
        // stored anywhere (ADR-0199 §D7), so there is nothing here for the
        // NAV extractor to find. Decided deliberately per ADR-0081, not
        // folded into the no-NAV group by default.
        | EventKind::QcReportDrafted
        | EventKind::QcReportIssued
        | EventKind::QcReportAttachedToShipment
        | EventKind::QcReportRendered
        | EventKind::QcReportShipmentBlocked
        | EventKind::QcReportVoided => (None, ""),
    };

    Ok(NavExtraction {
        bytes: bytes_and_field.0,
        field_name: bytes_and_field.1,
    })
}

/// S364 / ADR-0081 — coverage drift tripwire.
///
/// `extract_nav_xml` above is exhaustive on `EventKind`, so adding a
/// variant already breaks the build until an arm exists. But the
/// compiler only forces *an* arm, not a *correct* one — a contributor
/// could lazily fold a new variant into the no-NAV `(None, "")` group
/// without deciding whether it actually carries NAV bytes. This
/// `const _` pins the variant count: when `EventKind::ALL_KINDS_COUNT`
/// changes, this assertion fails at compile time, forcing a deliberate
/// revisit of the arm above for the new variant. Belt-and-braces with
/// the per-family `*_no_nav_bytes` runtime tests below.
const _: () = {
    assert!(
        EventKind::ALL_KINDS_COUNT == 200,
        "EventKind count changed — re-review aberp-verify::extract_nav_xml \
         for the new variant's NAV decision, then bump this pin (ADR-0081)"
    );
};

/// Check that the verbatim XML bytes start with one of the expected
/// root-element local names per ADR-0035 §4. Namespaces are matched
/// at the local-name level (`<ns0:ManageInvoiceResponse>` accepts
/// alongside `<ManageInvoiceResponse>`). Returns `Err(_)` with an
/// operator-visible diagnostic on mismatch.
///
/// **Two-root-element acceptance per ADR-0034 §10 Reading A.**
/// `InvoiceSubmissionResponse` accepts BOTH `ManageInvoiceResponse`
/// (PR-7-B-3 manageInvoice path) AND `QueryInvoiceDataResponse`
/// (PR-21 recover-from-nav path). The two-element acceptance is
/// the load-bearing ADR-0035 §"Surfaced conflict 2" Reading A pick.
///
/// **`InvoiceSubmissionAttemptFailed`** has NO root-element pin —
/// the response body shape varies across failure classes per
/// ADR-0032 §2; an operator-visible diagnostic-only failure-class
/// XML body has no canonical root.
fn check_root_element(
    kind: EventKind,
    field_name: &'static str,
    bytes: &[u8],
) -> Result<(), String> {
    let expected: &[&str] = match (kind.clone(), field_name) {
        (EventKind::InvoiceSubmissionAttempt, "request_xml") => &["ManageInvoiceRequest"],
        (EventKind::InvoiceSubmissionResponse, "response_xml") => {
            // ADR-0034 §10 Reading A — two-root-element acceptance.
            &["ManageInvoiceResponse", "QueryInvoiceDataResponse"]
        }
        (EventKind::InvoiceAckStatus, "response_xml") => &["QueryTransactionStatusResponse"],
        (EventKind::InvoiceAnnulmentSubmissionAttempt, "request_xml") => {
            &["ManageAnnulmentRequest"]
        }
        (EventKind::InvoiceAnnulmentSubmissionResponse, "response_xml") => {
            &["ManageAnnulmentResponse"]
        }
        (EventKind::InvoiceAnnulmentAckStatus, "response_xml") => {
            &["QueryTransactionStatusResponse"]
        }
        (EventKind::InvoiceAnnulmentReceiverConfirmation, "response_xml") => {
            &["QueryInvoiceDataResponse"]
        }
        (EventKind::InvoiceSubmissionAttemptFailed, _) => {
            // Failure-class response bodies vary; no root pin per
            // ADR-0035 §4.
            return Ok(());
        }
        (EventKind::InvoiceCheckPerformed, "response_xml") => &["QueryInvoiceCheckResponse"],
        // Any other combination shouldn't reach here (the call site
        // only invokes check_root_element when extract_nav_xml
        // returned bytes); be defensive anyway.
        _ => return Ok(()),
    };

    let actual = first_element_local_name(bytes)
        .ok_or_else(|| "could not find an opening XML tag in the bytes".to_string())?;
    if expected.iter().any(|e| *e == actual) {
        Ok(())
    } else {
        Err(format!(
            "root element {:?} not in expected list {:?} (per ADR-0035 §4)",
            actual, expected
        ))
    }
}

/// Find the local name of the first opening XML element in `bytes`.
/// Skips the optional XML prolog (`<?xml ... ?>`) and any leading
/// whitespace; returns the substring between `<` (or `<ns:`) and
/// the next `>`, `' '`, `/`, or `\t`. Per ADR-0035 §4: namespaces
/// are matched at the local-name level, so `<ns0:Foo>` returns
/// `"Foo"`.
fn first_element_local_name(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut cursor = text;
    loop {
        cursor = cursor.trim_start();
        if cursor.starts_with("<?") {
            // Skip XML prolog.
            let end = cursor.find("?>")?;
            cursor = &cursor[end + 2..];
            continue;
        }
        if cursor.starts_with("<!--") {
            // Skip a comment.
            let end = cursor.find("-->")?;
            cursor = &cursor[end + 3..];
            continue;
        }
        break;
    }
    let rest = cursor.strip_prefix('<')?;
    // Read the element name up to the first non-name character.
    let end = rest
        .find(['>', ' ', '\t', '/', '\n', '\r'])
        .unwrap_or(rest.len());
    let qualified = &rest[..end];
    // Strip a namespace prefix `ns:` if present.
    let local = qualified.rsplit(':').next()?;
    if local.is_empty() {
        None
    } else {
        Some(local.to_string())
    }
}

// ──────────────────────────────────────────────────────────────────────
// Tests — invariant-check building blocks. Per-check coverage at the
// micro level; the integration tests under tests/ exercise run_checks
// end-to-end against a synthetic Ledger fixture.
// ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use aberp_audit_ledger::{Actor, BinaryHash, EntryHash, Ledger, TenantId};
    use std::collections::BTreeSet;

    fn fixture_ledger() -> (Ledger, Actor) {
        let tenant = TenantId::new("t1".to_string()).unwrap();
        let bh = BinaryHash::from_bytes([0u8; 32]);
        let ledger = Ledger::open_in_memory(tenant, bh).unwrap();
        let actor = Actor::from_local_cli("sess".to_string(), "test-user");
        (ledger, actor)
    }

    /// Build a tiny in-memory entry, recompute its hash, assert
    /// `compute_entry_hash` agrees with the Ledger-stored
    /// `entry_hash`. End-to-end check that the canonical encoder's
    /// re-exported pub use works as expected.
    #[test]
    fn re_exported_compute_entry_hash_matches_ledger_stored_hash() {
        let (mut ledger, actor) = fixture_ledger();
        let payload = br#"{"invoice_id":"inv_X"}"#.to_vec();
        ledger
            .append(EventKind::Test, payload, actor, None)
            .unwrap();
        let entries = ledger.entries().unwrap();
        let entry = &entries[0];
        let recomputed = compute_entry_hash(entry);
        assert_eq!(
            recomputed, entry.entry_hash,
            "compute_entry_hash pub-use must produce the same hash the Ledger stored"
        );
    }

    /// Genesis-anchor sanity: the re-exported genesis_hash is per-
    /// tenant and matches the value the Ledger uses internally for
    /// the seq=1 entry's prev_hash.
    #[test]
    fn re_exported_genesis_hash_matches_first_entry_prev_hash() {
        let (mut ledger, actor) = fixture_ledger();
        ledger
            .append(EventKind::Test, b"{}".to_vec(), actor, None)
            .unwrap();
        let entries = ledger.entries().unwrap();
        let tenant = TenantId::new("t1".to_string()).unwrap();
        let expected = genesis_hash(&tenant);
        assert_eq!(
            entries[0].prev_hash, expected,
            "seq=1 entry's prev_hash must equal genesis_hash(tenant)"
        );
    }

    /// Membership probe mirrors the writer's field set verbatim.
    /// A future writer-side rename of one of the four fields would
    /// silently let entries fall out of the bundle-membership pin —
    /// the test guards the mirror.
    #[test]
    fn membership_probe_field_set_mirrors_writer() {
        // Round-trip each known id-shaped field.
        for field in [
            "invoice_id",
            "storno_invoice_id",
            "modification_invoice_id",
            "base_invoice_id",
        ] {
            let json = format!(r#"{{"{field}":"inv_TEST"}}"#);
            let p: MembershipProbe = serde_json::from_str(&json).unwrap();
            assert!(p.matches("inv_TEST"), "probe must match on {field}");
        }
        // Empty target rejected.
        let p: MembershipProbe = serde_json::from_str(r#"{"invoice_id":""}"#).unwrap();
        assert!(!p.matches(""));
        assert!(!p.matches("inv_TEST"));
    }

    /// ADR-0034 §10 Reading A — the load-bearing two-root-element
    /// acceptance. Both `<ManageInvoiceResponse>` AND
    /// `<QueryInvoiceDataResponse>` are accepted root elements for
    /// `InvoiceSubmissionResponse` entries.
    #[test]
    fn invoice_submission_response_accepts_both_root_elements_per_adr_0034_10() {
        let manage = b"<ManageInvoiceResponse/>";
        let query = b"<QueryInvoiceDataResponse/>";
        assert!(
            check_root_element(EventKind::InvoiceSubmissionResponse, "response_xml", manage)
                .is_ok(),
            "ManageInvoiceResponse root must be accepted (PR-7-B-3 manageInvoice path)"
        );
        assert!(
            check_root_element(EventKind::InvoiceSubmissionResponse, "response_xml", query).is_ok(),
            "QueryInvoiceDataResponse root must be accepted (PR-21 recover-from-nav path) \
             per ADR-0034 §10 Reading A"
        );
    }

    /// ADR-0035 §4 negative-side pin: an UNEXPECTED root element on
    /// an `InvoiceSubmissionResponse` entry FAILs loud.
    #[test]
    fn invoice_submission_response_rejects_unrelated_root_element() {
        let other = b"<SomeOtherResponse/>";
        let err = check_root_element(EventKind::InvoiceSubmissionResponse, "response_xml", other)
            .unwrap_err();
        assert!(
            err.contains("SomeOtherResponse")
                && err.contains("ManageInvoiceResponse")
                && err.contains("QueryInvoiceDataResponse"),
            "FAIL message must name both expected roots and the rejected one: {err}"
        );
    }

    /// ADR-0035 §4 single-root pins (sanity on the rest of the
    /// per-kind table).
    #[test]
    fn other_kinds_have_canonical_single_root_pin() {
        // ManageInvoiceRequest is the only valid request_xml root.
        assert!(check_root_element(
            EventKind::InvoiceSubmissionAttempt,
            "request_xml",
            b"<ManageInvoiceRequest/>"
        )
        .is_ok());
        // QueryTransactionStatusResponse — shared by ack-status
        // kinds.
        assert!(check_root_element(
            EventKind::InvoiceAckStatus,
            "response_xml",
            b"<QueryTransactionStatusResponse/>"
        )
        .is_ok());
        assert!(check_root_element(
            EventKind::InvoiceAnnulmentAckStatus,
            "response_xml",
            b"<QueryTransactionStatusResponse/>"
        )
        .is_ok());
        // Wrong-root surfaces loud.
        let err = check_root_element(
            EventKind::InvoiceAckStatus,
            "response_xml",
            b"<ManageInvoiceResponse/>",
        )
        .unwrap_err();
        assert!(err.contains("QueryTransactionStatusResponse"));
    }

    /// `InvoiceSubmissionAttemptFailed` has NO root-element pin per
    /// ADR-0035 §4 (failure-class bodies vary). Any bytes accept.
    #[test]
    fn attempt_failed_has_no_root_element_pin() {
        assert!(check_root_element(
            EventKind::InvoiceSubmissionAttemptFailed,
            "response_xml",
            b"<NavGeneralErrorResponse/>"
        )
        .is_ok());
        assert!(check_root_element(
            EventKind::InvoiceSubmissionAttemptFailed,
            "response_xml",
            b"plain text? whatever"
        )
        .is_ok());
    }

    /// Namespace-prefixed root elements match at the local-name
    /// level per ADR-0035 §4: `<ns0:ManageInvoiceResponse>` accepts
    /// alongside `<ManageInvoiceResponse>`.
    #[test]
    fn namespace_prefixed_root_elements_match_at_local_name_level() {
        let prefixed = b"<ns0:ManageInvoiceResponse xmlns:ns0='x'/>";
        assert!(check_root_element(
            EventKind::InvoiceSubmissionResponse,
            "response_xml",
            prefixed
        )
        .is_ok());
    }

    /// XML prolog + leading whitespace must not throw off the
    /// root-element extractor.
    #[test]
    fn first_element_local_name_skips_prolog_and_whitespace() {
        let bytes = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n  <ManageInvoiceResponse/>";
        let name = first_element_local_name(bytes).unwrap();
        assert_eq!(name, "ManageInvoiceResponse");
    }

    /// XML comments before the root element are skipped.
    #[test]
    fn first_element_local_name_skips_comments() {
        let bytes = b"<!-- generated --><ManageInvoiceResponse/>";
        let name = first_element_local_name(bytes).unwrap();
        assert_eq!(name, "ManageInvoiceResponse");
    }

    /// The verifier's exhaustive EventKind match in extract_nav_xml
    /// MUST cover every variant `EventKind::from_storage_str` knows.
    /// A future contributor adding a new variant that they expect
    /// to carry NAV bytes will find the match arm and decide
    /// explicitly; a variant that doesn't appear in either branch
    /// fails the Rust exhaustiveness check at build time.
    ///
    /// This test pins the OTHER side: every known EventKind storage
    /// string can be parsed AND the verifier's match handles it.
    /// The exhaustiveness is enforced by Rust; this test is the
    /// belt-and-braces canary for the from_storage_str round trip
    /// the verifier depends on.
    #[test]
    fn extract_nav_xml_handles_every_known_event_kind() {
        let known_kinds: &[&str] = &[
            "test",
            "invoice.sequence_reserved",
            "invoice.draft_created",
            "invoice.submission_attempt",
            "invoice.submission_response",
            "invoice.ack_status",
            "invoice.retry_requested",
            "invoice.marked_abandoned",
            "invoice.storno_issued",
            "invoice.modification_issued",
            "invoice.technical_annulment_requested",
            "invoice.annulment_submission_attempt",
            "invoice.annulment_submission_response",
            "invoice.annulment_ack_status",
            "invoice.annulment_receiver_confirmation",
            "invoice.submission_attempt_failed",
            "invoice.check_performed",
        ];
        let mut parsed = BTreeSet::new();
        for k in known_kinds {
            let kind = EventKind::from_storage_str(k).expect("known kind must parse");
            parsed.insert(kind.as_str());
        }
        assert_eq!(
            parsed.len(),
            known_kinds.len(),
            "round-trip count must match known kinds"
        );
    }

    /// The nine NAV-bearing kinds whose payloads carry verbatim NAV XML
    /// bytes (request_xml / response_xml). Every OTHER `EventKind` must
    /// produce `NavExtraction { bytes: None, .. }` — that is the
    /// no-leakage invariant the per-family tests below pin. Kept in one
    /// place so the `all_kinds_no_nav_bytes` sweep and the per-family
    /// tests agree on the allowlist.
    const NAV_BEARING: &[EventKind] = &[
        EventKind::InvoiceSubmissionAttempt,
        EventKind::InvoiceSubmissionResponse,
        EventKind::InvoiceAckStatus,
        EventKind::InvoiceAnnulmentSubmissionAttempt,
        EventKind::InvoiceAnnulmentSubmissionResponse,
        EventKind::InvoiceAnnulmentAckStatus,
        EventKind::InvoiceAnnulmentReceiverConfirmation,
        EventKind::InvoiceSubmissionAttemptFailed,
        EventKind::InvoiceCheckPerformed,
    ];

    /// Build a one-entry ledger of `kind` carrying `payload`, return the
    /// reconstructed `Entry` the verifier sees. Non-NAV kinds ignore the
    /// payload in `extract_nav_xml`, so `b"{}"` is a sufficient stand-in.
    fn entry_of(kind: EventKind, payload: &[u8]) -> Entry {
        let (mut ledger, actor) = fixture_ledger();
        ledger
            .append(kind, payload.to_vec(), actor, None)
            .expect("append");
        ledger.entries().expect("entries").remove(0)
    }

    // ═════════════════════════════════════════════════════════════════
    // ADR-0199 §D7 / §AC10 — the QC-report retention pin.
    //
    // The safety-critical claim: **tampering the rendered bytes or the
    // pinned SHA fails LOUD.** These tests drive `check_qc_report_pins`
    // directly against a real in-memory Ledger, so the assertion is about
    // the check's behaviour, not about a mocked report object.
    // ═════════════════════════════════════════════════════════════════

    /// Append one `qcr.report_issued` entry pinning `sha` for `qcr_id`.
    fn issued_entry(qcr_id: &str, sha: &str) -> Vec<Entry> {
        let (mut ledger, actor) = fixture_ledger();
        let payload = serde_json::json!({
            "qcr_id": qcr_id,
            "report_number": "QCR-2026-0001",
            "rendered_sha256": sha,
            "renderer_version": "aberp-qc-pdf@0.0.0",
            "disposition": "accept",
        });
        ledger
            .append(
                EventKind::QcReportIssued,
                serde_json::to_vec(&payload).unwrap(),
                actor,
                None,
            )
            .unwrap();
        ledger.entries().unwrap()
    }

    fn sha_of(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(bytes))
    }

    /// The rendered report text — `compose_for_test` is the public read
    /// surface on `Report`, so the assertions below read the same lines an
    /// inspector reads rather than reaching into private state.
    fn rendered(report: &Report) -> String {
        report.compose_for_test()
    }

    /// An untampered bundled report PASSES. The positive control: without
    /// it, a check that always failed would satisfy every negative test
    /// below.
    #[test]
    fn an_intact_qc_report_passes_the_sha_pin() {
        let bytes = b"%PDF-1.5 genuine report bytes".to_vec();
        let entries = issued_entry("qcr_A", &sha_of(&bytes));
        let mut files = HashMap::new();
        files.insert("qc/qcr_A.pdf".to_string(), bytes);

        let mut report = Report::new(std::path::PathBuf::from("t.tar.zst"));
        check_qc_report_pins(&entries, &files, &mut report);
        assert!(
            report.is_ok(),
            "an intact bundled QC report must verify:\n{}",
            rendered(&report)
        );
    }

    /// **Tampering the PDF fails loud.** One byte flipped in the bundled
    /// document and the check FAILs, naming both hashes.
    #[test]
    fn a_tampered_qc_report_pdf_fails_loud() {
        let genuine = b"%PDF-1.5 genuine report bytes".to_vec();
        let entries = issued_entry("qcr_A", &sha_of(&genuine));

        let mut tampered = genuine.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01; // ONE bit.
        let mut files = HashMap::new();
        files.insert("qc/qcr_A.pdf".to_string(), tampered);

        let mut report = Report::new(std::path::PathBuf::from("t.tar.zst"));
        check_qc_report_pins(&entries, &files, &mut report);
        assert!(!report.is_ok(), "a tampered QC report must NOT verify");
        let text = rendered(&report);
        assert!(
            text.contains("NOT the one that"),
            "the failure must say the document is not the issued one:\n{text}"
        );
    }

    /// **Tampering the PINNED SHA fails loud too** — the other direction.
    ///
    /// Editing `rendered_sha256` in the chain to match a doctored PDF is
    /// the obvious attack on the check above. It fails here because the
    /// forged pin no longer matches the genuine bytes; and forging BOTH
    /// halves at once additionally breaks the entry hash, which
    /// `check_per_entry_hash` catches. Two independent failures, one
    /// forgery.
    #[test]
    fn a_tampered_sha_pin_fails_loud_and_breaks_the_entry_hash() {
        let genuine = b"%PDF-1.5 genuine report bytes".to_vec();
        let mut entries = issued_entry("qcr_A", &sha_of(&genuine));

        // Rewrite the pin in the payload, leaving the bytes alone.
        let forged = serde_json::json!({
            "qcr_id": "qcr_A",
            "report_number": "QCR-2026-0001",
            "rendered_sha256": "0".repeat(64),
            "renderer_version": "aberp-qc-pdf@0.0.0",
            "disposition": "accept",
        });
        entries[0].payload = serde_json::to_vec(&forged).unwrap();

        let mut files = HashMap::new();
        files.insert("qc/qcr_A.pdf".to_string(), genuine);

        let mut report = Report::new(std::path::PathBuf::from("t.tar.zst"));
        check_qc_report_pins(&entries, &files, &mut report);
        assert!(!report.is_ok(), "a forged SHA pin must NOT verify");

        // …and the payload edit also broke the entry hash, so the chain
        // itself refuses it independently of the QC check.
        let mut hash_report = Report::new(std::path::PathBuf::from("t.tar.zst"));
        check_per_entry_hash(&entries, &mut hash_report);
        assert!(
            !hash_report.is_ok(),
            "editing a payload must break the entry hash — that is what makes \
             forging both halves at once infeasible"
        );
    }

    /// An issued report with NO `rendered_sha256` cannot be verified, so a
    /// bundle carrying its PDF fails rather than silently accepting an
    /// unverifiable document.
    #[test]
    fn a_bundled_report_with_no_pinned_sha_fails() {
        let (mut ledger, actor) = fixture_ledger();
        ledger
            .append(
                EventKind::QcReportIssued,
                serde_json::to_vec(&serde_json::json!({ "qcr_id": "qcr_A" })).unwrap(),
                actor,
                None,
            )
            .unwrap();
        let entries = ledger.entries().unwrap();
        let mut files = HashMap::new();
        files.insert("qc/qcr_A.pdf".to_string(), b"anything".to_vec());

        let mut report = Report::new(std::path::PathBuf::from("t.tar.zst"));
        check_qc_report_pins(&entries, &files, &mut report);
        assert!(!report.is_ok());
    }

    /// A `qc/` file with no matching issued entry is a FAIL — an
    /// unexplained document in an evidence bundle is exactly what an
    /// evidence bundle must not contain.
    #[test]
    fn an_orphan_qc_file_fails_the_cross_totals() {
        let bytes = b"%PDF-1.5".to_vec();
        let entries = issued_entry("qcr_A", &sha_of(&bytes));
        let mut files = HashMap::new();
        files.insert("qc/qcr_A.pdf".to_string(), bytes);
        files.insert(
            "qc/qcr_SMUGGLED.pdf".to_string(),
            b"%PDF-1.5 other".to_vec(),
        );

        let mut report = Report::new(std::path::PathBuf::from("t.tar.zst"));
        check_qc_report_pins(&entries, &files, &mut report);
        assert!(
            !report.is_ok(),
            "an unexplained qc/ file must fail the bundle"
        );
    }

    /// An issued report whose PDF is simply NOT bundled is fine — bundles
    /// are per-invoice slices and most carry no QC document at all.
    #[test]
    fn an_issued_report_with_no_bundled_pdf_is_not_a_failure() {
        let entries = issued_entry("qcr_A", &"ab".repeat(32));
        let mut report = Report::new(std::path::PathBuf::from("t.tar.zst"));
        check_qc_report_pins(&entries, &HashMap::new(), &mut report);
        assert!(report.is_ok());
    }

    /// Assert every kind in `family` extracts to no NAV bytes. Shared by
    /// the per-family pins below (S364 / ADR-0081 belt-and-braces — the
    /// exhaustive match already forces an arm at compile time; this pins
    /// that the arm's verdict is actually "no NAV bytes" at runtime).
    fn assert_family_no_nav(family: &[EventKind]) {
        for kind in family {
            let entry = entry_of(kind.clone(), b"{}");
            let extraction = extract_nav_xml(&entry).expect("non-NAV kind decodes");
            assert!(
                extraction.bytes.is_none(),
                "{} leaked NAV bytes from the verifier's extract_nav_xml",
                kind.as_str()
            );
        }
    }

    #[test]
    fn personnel_no_nav_bytes() {
        assert_family_no_nav(&[
            EventKind::PersonnelIdRegistered,
            EventKind::PersonnelSignatureApplied,
            EventKind::PersonnelAccessGranted,
            EventKind::PersonnelAccessDenied,
        ]);
    }

    #[test]
    fn material_no_nav_bytes() {
        assert_family_no_nav(&[
            EventKind::MaterialCertAttached,
            EventKind::MaterialHeatLotAssigned,
            EventKind::MaterialWoBlockedNoHeatLot,
            EventKind::MaterialMtrUploaded,
            EventKind::MaterialTraceabilityViewed,
        ]);
    }

    #[test]
    fn part_no_nav_bytes() {
        assert_family_no_nav(&[
            EventKind::PartSerialAssigned,
            EventKind::PartUidMarked,
            EventKind::WoBlockedNoPartUid,
            EventKind::PartTraceabilityViewed,
        ]);
    }

    #[test]
    fn quality_no_nav_bytes() {
        assert_family_no_nav(&[
            EventKind::NcrCreated,
            EventKind::NcrStateChanged,
            EventKind::NcrEscalated,
            EventKind::NcrClosed,
            EventKind::WoBlockedByOpenNcr,
            EventKind::NcrShipmentWaiverGranted,
            EventKind::NcrShipmentWaiverRevoked,
            EventKind::CamProgramDrafted,
            EventKind::CamProgramStateChanged,
            EventKind::CapaCreated,
            EventKind::CapaApproved,
            EventKind::CapaEffectivenessReviewed,
            EventKind::CapaClosed,
        ]);
    }

    #[test]
    fn purchase_order_no_nav_bytes() {
        assert_family_no_nav(&[
            EventKind::PoCreated,
            EventKind::PoLineAdded,
            EventKind::PoIssued,
            EventKind::PoReceiptRecorded,
            EventKind::PoPartiallyReceived,
            EventKind::PoReceived,
            EventKind::PoClosed,
            EventKind::PoCancelled,
            EventKind::PoIncomingInspectionFailed,
        ]);
    }

    // S441 — the twelve DÁP/QES audit-chain kinds carry app-layer JSON, no
    // NAV XML bytes (ADR-0086/0087/0088).
    #[test]
    fn dap_audit_chain_no_nav_bytes() {
        assert_family_no_nav(&[
            EventKind::DapLoginInitiated,
            EventKind::DapLoginCompleted,
            EventKind::DapLoginFailed,
            EventKind::DapLoginFallback,
            EventKind::SessionOpened,
            EventKind::SessionClosed,
            EventKind::SessionCrashRecovered,
            EventKind::TimestampAnchorTaken,
            EventKind::TimestampAnchorDelayed,
            EventKind::ServiceSessionOpened,
            EventKind::ServiceSessionEndorsed,
            EventKind::ServiceSessionClosed,
        ]);
    }

    // S443 (ADR-0092) — the six QC inspection kinds carry app-layer JSON, no
    // NAV XML bytes.
    #[test]
    fn qc_inspection_no_nav_bytes() {
        assert_family_no_nav(&[
            EventKind::QcInspectionRecorded,
            EventKind::QcInspectionPassed,
            EventKind::QcInspectionFailed,
            EventKind::QcAutoNcrCreated,
            EventKind::QcProbeCalibrationStaleWarning,
            EventKind::QcProbeIngestionFailed,
        ]);
    }

    // ADR-0199 — the six QC REPORT kinds (`qcr.*`) carry app-layer JSON, no
    // NAV XML bytes. `qcr.report_issued` carries a `rendered_sha256`, not
    // document bytes: the PDF is never stored anywhere (ADR-0199 §D7), so a
    // QC report can never produce a `nav/` file.
    #[test]
    fn qc_report_no_nav_bytes() {
        assert_family_no_nav(&[
            EventKind::QcReportDrafted,
            EventKind::QcReportIssued,
            EventKind::QcReportAttachedToShipment,
            EventKind::QcReportRendered,
            EventKind::QcReportShipmentBlocked,
            EventKind::QcReportVoided,
        ]);
    }

    #[test]
    fn export_no_nav_bytes() {
        assert_family_no_nav(&[
            EventKind::ExportClassificationSet,
            EventKind::ExportAccessCheck,
            EventKind::ExportShipmentLogged,
        ]);
    }

    #[test]
    fn cui_no_nav_bytes() {
        assert_family_no_nav(&[EventKind::CuiMarkingApplied, EventKind::CuiAccessEvent]);
    }

    #[test]
    fn supplier_no_nav_bytes() {
        assert_family_no_nav(&[
            EventKind::SupplierDpasPrioritySet,
            EventKind::SupplierExportScreened,
            EventKind::AvlVendorAdded,
            EventKind::AvlVendorStatusChanged,
            EventKind::AvlVendorRevoked,
            EventKind::AvlScreeningOverdue,
            EventKind::PoBlockedByVendorStatus,
        ]);
    }

    #[test]
    fn incident_no_nav_bytes() {
        assert_family_no_nav(&[EventKind::IncidentCyberDetected]);
    }

    /// S364 / ADR-0081 — the future-proof sweep. Every variant in
    /// `EventKind::ALL_KINDS` that is NOT on the `NAV_BEARING` allowlist
    /// MUST extract to no NAV bytes. A *new* variant automatically lands
    /// here: if its `extract_nav_xml` arm wrongly routes it to a
    /// NAV-decode path, the `b"{}"` payload fails to deserialize and the
    /// `expect` panics; if it returns bytes, the assert fires. Either way
    /// a leak fails the test without anyone remembering to add a
    /// per-family pin. Also pins that `NAV_BEARING` itself stays a subset
    /// of the known kinds.
    #[test]
    fn all_kinds_no_nav_bytes() {
        for kind in EventKind::ALL_KINDS {
            if NAV_BEARING.contains(kind) {
                continue;
            }
            let entry = entry_of(kind.clone(), b"{}");
            let extraction = extract_nav_xml(&entry)
                .unwrap_or_else(|e| panic!("{} should decode as non-NAV: {e}", kind.as_str()));
            assert!(
                extraction.bytes.is_none(),
                "{} is not on the NAV_BEARING allowlist yet leaked NAV bytes — \
                 re-review extract_nav_xml (ADR-0081)",
                kind.as_str()
            );
        }
        // Every allowlisted kind must be a real, known variant.
        for kind in NAV_BEARING {
            assert!(
                EventKind::ALL_KINDS.contains(kind),
                "NAV_BEARING lists a kind absent from ALL_KINDS: {}",
                kind.as_str()
            );
        }
    }

    /// End-to-end smoke: build a one-entry ledger, recompute its
    /// hash, confirm the check_per_entry_hash flow surfaces OK.
    #[test]
    fn check_per_entry_hash_surfaces_ok_on_untampered_entry() {
        let (mut ledger, actor) = fixture_ledger();
        ledger
            .append(EventKind::Test, b"{}".to_vec(), actor, None)
            .unwrap();
        let entries = ledger.entries().unwrap();
        let mut report = Report::new("/tmp/test".into());
        check_per_entry_hash(&entries, &mut report);
        assert!(report.is_ok(), "untampered entry must produce OK");
    }

    /// Tampering: mutate the payload, leave the entry_hash claim,
    /// confirm the recomputation flags the divergence.
    #[test]
    fn check_per_entry_hash_surfaces_fail_on_tampered_payload() {
        let (mut ledger, actor) = fixture_ledger();
        ledger
            .append(EventKind::Test, b"{}".to_vec(), actor, None)
            .unwrap();
        let entries = ledger.entries().unwrap();
        // Tamper: mutate payload but keep the original entry_hash.
        let mut tampered = entries[0].clone();
        tampered.payload = b"{\"tampered\":true}".to_vec();
        let mut report = Report::new("/tmp/test".into());
        check_per_entry_hash(&[tampered], &mut report);
        assert!(
            !report.is_ok(),
            "tampered payload must produce FAIL on hash recomputation"
        );
        let composed = report.compose_for_test();
        assert!(
            composed.contains("tampered with"),
            "FAIL diagnostic must name the tampering: {composed}"
        );
    }

    /// Genesis-anchor positive path: seq=1 entry's prev_hash equals
    /// `genesis_hash(tenant)`.
    #[test]
    fn check_chain_links_passes_genesis_anchor_on_real_ledger() {
        let (mut ledger, actor) = fixture_ledger();
        ledger
            .append(EventKind::Test, b"{}".to_vec(), actor, None)
            .unwrap();
        let entries = ledger.entries().unwrap();
        let tenant = TenantId::new("t1".to_string()).unwrap();
        let mut report = Report::new("/tmp/test".into());
        check_chain_links_and_gaps(&entries, &tenant, &mut report);
        assert!(report.is_ok(), "real ledger must pass the genesis anchor");
    }

    /// Genesis-anchor negative path: a forged seq=1 entry whose
    /// prev_hash does NOT match the tenant genesis must surface FAIL.
    #[test]
    fn check_chain_links_fails_on_forged_seq_1_prev_hash() {
        let (mut ledger, actor) = fixture_ledger();
        ledger
            .append(EventKind::Test, b"{}".to_vec(), actor, None)
            .unwrap();
        let mut entries = ledger.entries().unwrap();
        entries[0].prev_hash = EntryHash::from_bytes([0xAA; 32]);
        let tenant = TenantId::new("t1".to_string()).unwrap();
        let mut report = Report::new("/tmp/test".into());
        check_chain_links_and_gaps(&entries, &tenant, &mut report);
        assert!(!report.is_ok(), "forged prev_hash must surface FAIL");
    }

    /// Gap NOTE path: non-consecutive seqs emit NOTE (not FAIL).
    #[test]
    fn check_chain_links_emits_note_for_seq_gap_not_fail() {
        // Build two real entries (seq 1, 2), then drop seq 2 to
        // create a 1 -> 3 gap. Forge a seq-3 entry with consistent
        // hash so the only thing the verifier sees is the gap.
        let (mut ledger, actor) = fixture_ledger();
        ledger
            .append(EventKind::Test, b"{}".to_vec(), actor.clone(), None)
            .unwrap();
        ledger
            .append(EventKind::Test, b"{}".to_vec(), actor.clone(), None)
            .unwrap();
        ledger
            .append(EventKind::Test, b"{}".to_vec(), actor, None)
            .unwrap();
        let mut all = ledger.entries().unwrap();
        // Drop the middle entry (seq=2) to create a gap.
        all.remove(1);
        let tenant = TenantId::new("t1".to_string()).unwrap();
        let mut report = Report::new("/tmp/test".into());
        check_chain_links_and_gaps(&all, &tenant, &mut report);
        // Gap NOTE is informational; bundle remains OK on a slice
        // that has gaps (per ADR-0035 §"Surfaced conflict 3" Reading B).
        assert!(report.is_ok(), "gap should not fail the slice");
        let composed = report.compose_for_test();
        assert!(
            composed.contains("NOTE") && composed.contains("seq gap"),
            "gap NOTE must appear in the report: {composed}"
        );
    }

    /// Bundle-membership pin: an entry whose payload doesn't
    /// reference the manifest's invoice_id must FAIL.
    #[test]
    fn check_bundle_membership_fails_on_non_referencing_entry() {
        let (mut ledger, actor) = fixture_ledger();
        ledger
            .append(
                EventKind::Test,
                br#"{"invoice_id":"inv_OTHER"}"#.to_vec(),
                actor,
                None,
            )
            .unwrap();
        let entries = ledger.entries().unwrap();
        let mut report = Report::new("/tmp/test".into());
        check_bundle_membership(
            &BundleScope::Invoice("inv_TARGET".to_string()),
            &entries,
            &mut report,
        );
        assert!(
            !report.is_ok(),
            "entry referencing inv_OTHER cannot appear in inv_TARGET's bundle"
        );
    }
}
