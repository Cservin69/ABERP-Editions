//! ADR-0129 P1 — the CNC program release ceremony end to end on a real
//! tenant DuckDB: draft → dry run → signed release → first article, and every
//! refusal on the way (missing clearance, wrong bytes, tampered blob,
//! incomplete dry run, two-person rule, illegal order).

use aberp_audit_ledger::{BinaryHash, TenantId};
use aberp_digital_id::{DigitalId, DigitalIdProvider, MockProvider, ProviderError, Signature};

use aberp::cad_blob::CadBlobKey;
use aberp::cam_programs::{
    self, CamBlobStore, CamCtx, CamProgramError, CamState, DryRunInput, FirstArticleInput,
    NewDraft, ReleaseInput, WithdrawInput,
};

const TENANT: &str = "cam_ceremony_test";

const GOOD: &str = "%
O1001 (JOB)
G17 G54 G40 G49 G80 G90 G94
G21
M6 T5
M3 S2000
G0 G43 Z22.000 H5
G0 X20.000 Y20.000
G98
G81 X20.000 Y20.000 Z-3.403 F120.000 R14.000
G80
G0 Z22.000
M05
M30
%
";

/// An operator the test names, with the scopes the test gives it.
struct Person {
    id: &'static str,
    scopes: Vec<String>,
}

impl DigitalIdProvider for Person {
    fn name(&self) -> &str {
        "test-person"
    }
    fn current_operator(&self) -> Result<DigitalId, ProviderError> {
        Ok(DigitalId {
            id: self.id.to_string(),
            display_name: format!("Test {}", self.id),
            issuer: "test".to_string(),
            scope: self.scopes.clone(),
            issued_at_ms: 0,
        })
    }
    fn sign(&self, payload: &[u8]) -> Result<Signature, ProviderError> {
        Ok(Signature {
            algorithm: "test-sha256".to_string(),
            bytes: cam_programs::sha256_hex(payload).into_bytes(),
            signer_id: self.id.to_string(),
            signed_at_ms: 1,
        })
    }
    fn verify(&self, _: &[u8], _: &Signature) -> Result<bool, ProviderError> {
        Ok(true)
    }
}

fn cleared(id: &'static str) -> Person {
    Person {
        id,
        scopes: vec!["operator".into(), "cam-release".into()],
    }
}

struct Env {
    _dir: tempfile::TempDir,
    db: aberp_db::HandleArc,
    blobs: CamBlobStore,
    blob_root: std::path::PathBuf,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("aberp.duckdb");
    let tenant = TenantId::new(TENANT.to_string()).unwrap();
    let db = aberp::serve::open_tenant_handle(&db_path, tenant).unwrap();
    let blob_root = CamBlobStore::root_for_db(&db_path);
    let blobs = CamBlobStore::new(&blob_root, CadBlobKey::from_bytes([9u8; 32]));
    Env {
        _dir: dir,
        db,
        blobs,
        blob_root,
    }
}

fn ctx<'a>(e: &'a Env, who: &'a dyn DigitalIdProvider) -> CamCtx<'a> {
    CamCtx {
        db: &e.db,
        tenant: TenantId::new(TENANT.to_string()).unwrap(),
        binary_hash: BinaryHash::from_bytes([0u8; 32]),
        identity: who,
        blobs: &e.blobs,
    }
}

fn draft(e: &Env, who: &dyn DigitalIdProvider) -> cam_programs::CamProgram {
    let machine = cam_programs::shipped_machine();
    cam_programs::store_draft(
        &ctx(e, who),
        NewDraft {
            program_bytes: GOOD.as_bytes(),
            program_number: 1001,
            step_bytes: b"ISO-10303-21; fake part",
            step_filename: "plate.step",
            job_bytes: Some(b"fcstd"),
            machine: &machine,
            freecad_version: "27.1.0 20261209 (Git shallow)",
            request: serde_json::json!({"program_number": 1001}),
            holes: serde_json::json!([{"x": 20.0, "y": 20.0}]),
            bores_not_drilled: serde_json::json!([]),
            milling: Default::default(),
            work_order_id: Some("wo_1"),
        },
    )
    .unwrap()
}

fn full_dry_run() -> DryRunInput {
    DryRunInput {
        machine: "DMG MORI CMX 50U #1".into(),
        graphic_check: true,
        air_cut: true,
        single_block_reduced_overrides: true,
        tool_lengths_checked: true,
        machine_limits_checked: true,
        notes: "Z offset +50".into(),
    }
}

fn ledger_kinds(e: &Env) -> Vec<String> {
    let conn = e.db.read().unwrap();
    let mut stmt = conn
        .prepare("SELECT kind FROM audit_ledger ORDER BY seq")
        .unwrap();
    stmt.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

#[test]
fn full_ceremony_reaches_released_only_after_first_article() {
    let e = env();
    let ervin = cleared("ervin");
    let p = draft(&e, &ervin);
    assert_eq!(p.state, CamState::Draft);
    assert!(!p.machine_verified);

    // Release straight from draft is refused.
    let err = cam_programs::release(
        &ctx(&e, &ervin),
        &p.program_id,
        &ReleaseInput {
            program_sha256: p.program_sha256.clone(),
        },
        false,
    )
    .unwrap_err();
    assert!(
        matches!(err, CamProgramError::IllegalTransition { .. }),
        "{err}"
    );

    let p = cam_programs::record_dry_run(&ctx(&e, &ervin), &p.program_id, &full_dry_run()).unwrap();
    assert_eq!(p.state, CamState::DryRunRecorded);

    // Signing bytes you did not review is refused.
    let err = cam_programs::release(
        &ctx(&e, &ervin),
        &p.program_id,
        &ReleaseInput {
            program_sha256: "0".repeat(64),
        },
        false,
    )
    .unwrap_err();
    assert!(matches!(err, CamProgramError::ReleaseRefused(_)), "{err}");

    let p = cam_programs::release(
        &ctx(&e, &ervin),
        &p.program_id,
        &ReleaseInput {
            program_sha256: p.program_sha256.clone(),
        },
        false,
    )
    .unwrap();
    assert_eq!(p.state, CamState::ReleasedFirstArticle);
    assert!(!p.state.is_production());

    let p = cam_programs::decide_first_article(
        &ctx(&e, &ervin),
        &p.program_id,
        &FirstArticleInput {
            passed: true,
            inspection_ref: "qci_01".into(),
            notes: String::new(),
        },
    )
    .unwrap();
    assert_eq!(p.state, CamState::Released);
    assert!(p.state.is_production());

    let conn = e.db.read().unwrap();
    let detail = cam_programs::get_detail(&conn, TENANT, &p.program_id)
        .unwrap()
        .unwrap();
    let actions: Vec<&str> = detail.events.iter().map(|ev| ev.action.as_str()).collect();
    assert_eq!(actions, ["dry_run", "release", "first_article_passed"]);
    let release = &detail.events[1].detail;
    assert_eq!(release["single_person"], true);
    assert_eq!(
        release["signed_record_id"],
        format!("{}@{}", p.program_id, p.program_sha256)
    );
    drop(conn);

    let kinds = ledger_kinds(&e);
    assert_eq!(
        kinds
            .iter()
            .filter(|k| k.as_str() == "cam.program_drafted")
            .count(),
        1
    );
    assert_eq!(
        kinds
            .iter()
            .filter(|k| k.as_str() == "cam.program_state_changed")
            .count(),
        3
    );
    assert!(kinds.iter().any(|k| k == "personnel.signature_applied"));
    assert!(kinds.iter().any(|k| k == "personnel.access_granted"));

    // Stored bytes come back identical, and the download name says released.
    assert_eq!(
        cam_programs::program_bytes(&e.blobs, &p).unwrap(),
        GOOD.as_bytes()
    );
    assert!(cam_programs::download_name(&p).starts_with("O1001_RELEASED_"));
}

#[test]
fn operator_without_clearance_is_denied_and_recorded() {
    let e = env();
    let p = draft(&e, &cleared("ervin"));
    let nobody = Person {
        id: "visitor",
        scopes: vec!["operator".into(), "signer".into()],
    };
    let err = cam_programs::record_dry_run(&ctx(&e, &nobody), &p.program_id, &full_dry_run())
        .unwrap_err();
    assert!(matches!(err, CamProgramError::Denied), "{err}");
    assert!(ledger_kinds(&e)
        .iter()
        .any(|k| k == "personnel.access_denied"));
    let conn = e.db.read().unwrap();
    let p = cam_programs::get_program(&conn, TENANT, &p.program_id)
        .unwrap()
        .unwrap();
    assert_eq!(p.state, CamState::Draft);
}

#[test]
fn pilot_mock_operator_without_cam_scope_is_denied() {
    // The bare mock operator (no cam-release) cannot release anything.
    let e = env();
    let p = draft(&e, &cleared("ervin"));
    let bare = MockProvider::new();
    let err =
        cam_programs::record_dry_run(&ctx(&e, &bare), &p.program_id, &full_dry_run()).unwrap_err();
    assert!(matches!(err, CamProgramError::Denied), "{err}");
}

#[test]
fn incomplete_dry_run_is_refused_while_machine_is_unverified() {
    let e = env();
    let ervin = cleared("ervin");
    let p = draft(&e, &ervin);
    let mut d = full_dry_run();
    d.machine_limits_checked = false;
    let err = cam_programs::record_dry_run(&ctx(&e, &ervin), &p.program_id, &d).unwrap_err();
    assert!(err.to_string().contains("machine limits"), "{err}");
}

#[test]
fn tampered_blob_blocks_the_release() {
    let e = env();
    let ervin = cleared("ervin");
    let p = draft(&e, &ervin);
    cam_programs::record_dry_run(&ctx(&e, &ervin), &p.program_id, &full_dry_run()).unwrap();
    // Replace the stored program with another valid encrypted program.
    let other_sha = e
        .blobs
        .put(
            GOOD.replace("X20.000 Y20.000 Z-3.403", "X21.000 Y20.000 Z-3.403")
                .as_bytes(),
            "nc",
        )
        .unwrap();
    std::fs::copy(
        e.blob_root.join(format!("{other_sha}.nc.enc")),
        e.blob_root.join(format!("{}.nc.enc", p.program_sha256)),
    )
    .unwrap();
    let err = cam_programs::release(
        &ctx(&e, &ervin),
        &p.program_id,
        &ReleaseInput {
            program_sha256: p.program_sha256.clone(),
        },
        false,
    )
    .unwrap_err();
    assert!(err.to_string().contains("unreadable"), "{err}");
}

#[test]
fn two_person_rule_needs_a_second_operator() {
    let e = env();
    let ervin = cleared("ervin");
    let second = cleared("second");
    let p = draft(&e, &ervin);
    cam_programs::record_dry_run(&ctx(&e, &ervin), &p.program_id, &full_dry_run()).unwrap();
    let input = ReleaseInput {
        program_sha256: p.program_sha256.clone(),
    };
    let err = cam_programs::release(&ctx(&e, &ervin), &p.program_id, &input, true).unwrap_err();
    assert!(err.to_string().contains("two people"), "{err}");
    let p = cam_programs::release(&ctx(&e, &second), &p.program_id, &input, true).unwrap();
    assert_eq!(p.state, CamState::ReleasedFirstArticle);
    let conn = e.db.read().unwrap();
    let detail = cam_programs::get_detail(&conn, TENANT, &p.program_id)
        .unwrap()
        .unwrap();
    assert_eq!(detail.events[1].detail["single_person"], false);
}

#[test]
fn failed_first_article_and_withdraw_return_to_draft() {
    let e = env();
    let ervin = cleared("ervin");
    let p = draft(&e, &ervin);
    let c = ctx(&e, &ervin);
    cam_programs::record_dry_run(&c, &p.program_id, &full_dry_run()).unwrap();
    let release = ReleaseInput {
        program_sha256: p.program_sha256.clone(),
    };
    cam_programs::release(&c, &p.program_id, &release, false).unwrap();
    let back = cam_programs::decide_first_article(
        &c,
        &p.program_id,
        &FirstArticleInput {
            passed: false,
            inspection_ref: "qci_02".into(),
            notes: "hole 3 oversize".into(),
        },
    )
    .unwrap();
    assert_eq!(back.state, CamState::Draft);
    // A draft again needs a NEW dry run: releasing now is refused.
    assert!(cam_programs::release(&c, &p.program_id, &release, false).is_err());

    cam_programs::record_dry_run(&c, &p.program_id, &full_dry_run()).unwrap();
    let short = cam_programs::withdraw(
        &c,
        &p.program_id,
        &WithdrawInput {
            reason: "no".into(),
        },
    );
    assert!(short.is_err());
    let w = cam_programs::withdraw(
        &c,
        &p.program_id,
        &WithdrawInput {
            reason: "fixture changed".into(),
        },
    )
    .unwrap();
    assert_eq!(w.state, CamState::Draft);
    // Withdrawing a draft is refused (nothing to withdraw).
    assert!(cam_programs::withdraw(
        &c,
        &p.program_id,
        &WithdrawInput {
            reason: "again please".into()
        }
    )
    .is_err());
}

#[test]
fn a_program_failing_the_fanuc_check_is_never_stored() {
    let e = env();
    let ervin = cleared("ervin");
    let machine = cam_programs::shipped_machine();
    let bad = GOOD.replace("M30\n", "");
    let err = cam_programs::store_draft(
        &ctx(&e, &ervin),
        NewDraft {
            program_bytes: bad.as_bytes(),
            program_number: 1001,
            step_bytes: b"x",
            step_filename: "p.step",
            job_bytes: None,
            machine: &machine,
            freecad_version: "v",
            request: serde_json::Value::Null,
            holes: serde_json::json!([]),
            bores_not_drilled: serde_json::json!([]),
            milling: Default::default(),
            work_order_id: None,
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("M30"), "{err}");
    let conn = e.db.read().unwrap();
    assert!(cam_programs::list_programs(&conn, TENANT)
        .unwrap()
        .is_empty());
}

/// D14 end to end through the real FreeCAD build: STEP in, encrypted draft
/// out, work directory gone. Skips when FreeCAD is not installed (CI).
#[test]
fn real_freecad_makes_a_stored_draft() {
    use base64::Engine as _;
    let runner = cam_programs::default_runner();
    let fc = std::env::var("ABERP_FREECAD_CMD").unwrap_or_else(|_| {
        "/Applications/FreeCAD.app/Contents/Resources/bin/freecadcmd".to_string()
    });
    if !std::path::Path::new(&fc).is_file() {
        eprintln!("skipping: no FreeCAD at {fc}");
        return;
    }
    let e = env();
    let ervin = cleared("ervin");
    add_tool(&e, 5, 8.0);
    add_tool(&e, 6, 6.0);
    let step = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../python/aberp-cad-extract/aberp_cad_extract/tests/fixtures/plate_4_through_holes.step"
    ))
    .unwrap();
    let work = e._dir.path().join("cam-work");
    let input = cam_programs::GenerateInput {
        step_filename: "plate_4_through_holes.step".into(),
        step_base64: base64::engine::general_purpose::STANDARD.encode(&step),
        program_number: 1001,
        through_breakthrough_mm: 1.0,
        tool_numbers: vec![5],
        mill_pockets: false,
        mill_outline: false,
        outline_clear_of_clamps: false,
        work_order_id: None,
    };
    let p = cam_programs::generate_draft(&ctx(&e, &ervin), &runner, &work, &input).unwrap();
    assert_eq!(p.state, CamState::Draft);
    assert_eq!(p.holes.as_array().unwrap().len(), 4);
    assert_eq!(p.step_sha256, cam_programs::sha256_hex(&step));
    assert_eq!(
        std::fs::read_dir(&work).unwrap().count(),
        0,
        "work dir left behind"
    );
    let text = String::from_utf8(cam_programs::program_bytes(&e.blobs, &p).unwrap()).unwrap();
    // Clearance comes from the placeholder profile (25 mm above the 12 mm top).
    assert!(text.contains("G0 G43 Z37.000 H5"), "{text}");
    // D22 — the estimate is stored with the draft.
    let ct = p.cycle_time.expect("cycle time estimate");
    assert_eq!(ct.tool_changes, 1);
    assert!(ct.feed_s > 0.0 && ct.total_s > ct.feed_s, "{ct:?}");

    // A drill size the part does not have is a refusal, not a crash.
    let mut wrong = input.clone();
    wrong.tool_numbers = vec![6];
    let err = cam_programs::generate_draft(&ctx(&e, &ervin), &runner, &work, &wrong).unwrap_err();
    assert!(
        matches!(err, cam_programs::GenerateError::Refused(_)),
        "{err}"
    );
}

/// D6 — every CNC-program route opens with `cam_preamble!`, which runs the
/// Defense-only gate before anything else. A new `/api/cam/` handler that
/// forgets it fails here, on every edition's build.
#[test]
fn every_cam_route_handler_runs_the_defense_gate_first() {
    let src = include_str!("../src/serve.rs");
    let mut handlers: Vec<&str> = Vec::new();
    // Collect handler names from the cam route block.
    let start = src
        .find("// ADR-0129 P1 — CNC programs (every handler")
        .unwrap();
    // The block ends at the first route that is not under /api/cam/.
    let tail = &src[start..];
    let end = tail
        .match_indices(".route(")
        .map(|(i, _)| i)
        .find(|&i| {
            !tail[i..]
                .trim_start_matches(".route(")
                .trim_start()
                .starts_with("\"/api/cam/")
        })
        .unwrap();
    let block = &tail[..end];
    for tok in block.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        if tok.starts_with("handle_") && !handlers.contains(&tok) {
            handlers.push(tok);
        }
    }
    assert_eq!(handlers.len(), 12, "{handlers:?}");
    for h in handlers {
        let at = src
            .find(&format!("async fn {h}("))
            .unwrap_or_else(|| panic!("{h} not found"));
        let body_start = src[at..].find(") -> Response {").unwrap() + at;
        let first = src[body_start..].lines().nth(1).unwrap_or_default().trim();
        assert!(
            first.starts_with("cam_preamble!("),
            "{h} must open with cam_preamble! (ADR-0129 D6), found {first:?}"
        );
    }
    assert!(src.contains("crate::build_profile::assert_cam_toolpaths_allowed(intent)"));
}

fn writer<'a>(e: &'a Env) -> aberp::cam_tools::ToolWriter<'a> {
    aberp::cam_tools::ToolWriter {
        db: &e.db,
        tenant: TenantId::new(TENANT.to_string()).unwrap(),
        binary_hash: BinaryHash::from_bytes([0u8; 32]),
        operator: "ervin",
        max_spindle_rpm: 8000,
    }
}

fn tool(n: u32, d: f64) -> aberp::cam_tools::CamToolInput {
    aberp::cam_tools::CamToolInput {
        tool_number: n,
        kind: "drill".into(),
        diameter_mm: d,
        point_angle_deg: 118.0,
        spindle_rpm: 2000,
        feed_mm_min: 120.0,
        peck_depth_mm: None,
        description: format!("drill {d} mm"),
        active: true,
        plunge_feed_mm_min: None,
        step_down_mm: None,
        max_depth_mm: None,
    }
}

fn add_tool(e: &Env, n: u32, d: f64) -> aberp::cam_tools::CamTool {
    aberp::cam_tools::save_tool(&writer(e), None, &tool(n, d)).unwrap()
}

/// D19–D21 — the library: unique T numbers, edits audited, deactivation
/// instead of delete, and drafts resolve only active drills.
#[test]
fn tool_library_feeds_drafts_and_is_audited() {
    use aberp::cam_tools::{self, CamToolError};
    let e = env();
    let t5 = add_tool(&e, 5, 8.0);
    add_tool(&e, 6, 6.0);
    let dup = cam_tools::save_tool(&writer(&e), None, &tool(5, 10.0)).unwrap_err();
    assert!(matches!(dup, CamToolError::Conflict(_)), "{dup}");
    let too_fast = cam_tools::save_tool(
        &writer(&e),
        None,
        &aberp::cam_tools::CamToolInput {
            spindle_rpm: 9000,
            ..tool(7, 5.0)
        },
    )
    .unwrap_err();
    assert!(matches!(too_fast, CamToolError::Invalid(_)), "{too_fast}");

    let conn = e.db.read().unwrap();
    let all = cam_tools::resolve_tools(&conn, TENANT, &[], false)
        .unwrap()
        .0;
    assert_eq!(
        all.iter().map(|d| d.tool_number).collect::<Vec<_>>(),
        [5, 6]
    );
    drop(conn);

    // Deactivate T5: it leaves the default set and can no longer be named.
    let off = cam_tools::save_tool(
        &writer(&e),
        Some(&t5.tool_id),
        &aberp::cam_tools::CamToolInput {
            active: false,
            ..tool(5, 8.0)
        },
    )
    .unwrap();
    assert!(!off.active);
    let conn = e.db.read().unwrap();
    let rest = cam_tools::resolve_tools(&conn, TENANT, &[], false)
        .unwrap()
        .0;
    assert_eq!(rest.len(), 1);
    let err = cam_tools::resolve_tools(&conn, TENANT, &[5], false).unwrap_err();
    assert!(
        err.to_string().contains("T5 is not an active drill"),
        "{err}"
    );
    assert_eq!(cam_tools::list_tools(&conn, TENANT).unwrap().len(), 2);
    drop(conn);

    let audited = ledger_kinds(&e)
        .iter()
        .filter(|k| k.as_str() == "quote.parameters_changed")
        .count();
    assert_eq!(audited, 3, "two creates and one update");
}

#[test]
fn empty_tool_library_refuses_a_draft_before_freecad() {
    use base64::Engine as _;
    let e = env();
    let ervin = cleared("ervin");
    let input = cam_programs::GenerateInput {
        step_filename: "p.step".into(),
        step_base64: base64::engine::general_purpose::STANDARD.encode(b"ISO-10303-21;"),
        program_number: 1,
        through_breakthrough_mm: 1.0,
        tool_numbers: vec![],
        mill_pockets: false,
        mill_outline: false,
        outline_clear_of_clamps: false,
        work_order_id: None,
    };
    // A runner pointing nowhere: reaching FreeCAD would be a different error.
    let runner = aberp_cam_wrapper::CamRunner::new("/nonexistent", "/nonexistent", "x");
    let err =
        cam_programs::generate_draft(&ctx(&e, &ervin), &runner, &e._dir.path().join("w"), &input)
            .unwrap_err();
    assert!(err.to_string().contains("no active drill"), "{err}");
}

fn end_mill(n: u32, d: f64) -> aberp::cam_tools::CamToolInput {
    aberp::cam_tools::CamToolInput {
        kind: "centre_cutting_end_mill".into(),
        point_angle_deg: 180.0,
        spindle_rpm: 4000,
        feed_mm_min: 600.0,
        plunge_feed_mm_min: Some(180.0),
        step_down_mm: Some(4.0),
        max_depth_mm: Some(25.0),
        description: format!("end mill {d} mm"),
        ..tool(n, d)
    }
}

/// P2b — end mills take part only in a draft that mills.
#[test]
fn end_mills_join_only_a_milling_draft() {
    use aberp::cam_tools::{resolve_tools, save_tool};
    let e = env();
    add_tool(&e, 5, 8.0);
    let none = resolve_tools(&e.db.read().unwrap(), TENANT, &[], true).unwrap_err();
    assert!(
        none.to_string().contains("needs an active end mill"),
        "{none}"
    );
    let saved = save_tool(&writer(&e), None, &end_mill(3, 10.0)).unwrap();
    assert_eq!(saved.max_depth_mm, Some(25.0));

    let conn = e.db.read().unwrap();
    let (d, m) = resolve_tools(&conn, TENANT, &[], false).unwrap();
    assert_eq!((d.len(), m.len()), (1, 0));
    let (d, m) = resolve_tools(&conn, TENANT, &[3], true).unwrap();
    assert_eq!((d.len(), m.len()), (0, 1));
    assert_eq!(m[0].plunge_feed_mm_min, 180.0);
    let err = resolve_tools(&conn, TENANT, &[3], false).unwrap_err();
    assert!(
        err.to_string().contains("T3 is not an active drill"),
        "{err}"
    );
}

/// A P2a database gains the new columns and keeps its rows.
#[test]
fn p2a_tables_migrate() {
    let conn = duckdb::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE cam_tools (tool_id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, \
         tool_number INTEGER NOT NULL, kind TEXT NOT NULL, diameter_mm DOUBLE NOT NULL, \
         point_angle_deg DOUBLE NOT NULL, spindle_rpm INTEGER NOT NULL, feed_mm_min DOUBLE NOT NULL, \
         peck_depth_mm DOUBLE, description TEXT NOT NULL, active BOOLEAN NOT NULL, \
         updated_by TEXT NOT NULL, updated_at_utc TEXT NOT NULL); \
         INSERT INTO cam_tools VALUES ('ctl_1','t',5,'drill',8,118,2000,120,NULL,'',true,'op','t');",
    )
    .unwrap();
    for _ in 0..2 {
        aberp::cam_tools::ensure_schema(&conn).unwrap();
    }
    let rows = aberp::cam_tools::list_tools(&conn, "t").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].max_depth_mm, None);
}

/// P2b through real FreeCAD and the store: the outline of the fixture plate.
#[test]
fn real_freecad_mills_an_outline_into_a_stored_draft() {
    use base64::Engine as _;
    let runner = cam_programs::default_runner();
    let fc = std::env::var("ABERP_FREECAD_CMD").unwrap_or_else(|_| {
        "/Applications/FreeCAD.app/Contents/Resources/bin/freecadcmd".to_string()
    });
    if !std::path::Path::new(&fc).is_file() {
        eprintln!("skipping: no FreeCAD at {fc}");
        return;
    }
    let e = env();
    let ervin = cleared("ervin");
    add_tool(&e, 5, 8.0);
    aberp::cam_tools::save_tool(&writer(&e), None, &end_mill(3, 10.0)).unwrap();
    let step = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../python/aberp-cad-extract/aberp_cad_extract/tests/fixtures/plate_4_through_holes.step"
    ))
    .unwrap();
    let mut input = cam_programs::GenerateInput {
        step_filename: "plate.step".into(),
        step_base64: base64::engine::general_purpose::STANDARD.encode(step),
        program_number: 1002,
        through_breakthrough_mm: 1.0,
        tool_numbers: vec![],
        mill_pockets: false,
        mill_outline: true,
        outline_clear_of_clamps: false,
        work_order_id: None,
    };
    let work = e._dir.path().join("w");
    let unconfirmed =
        cam_programs::generate_draft(&ctx(&e, &ervin), &runner, &work, &input).unwrap_err();
    assert!(unconfirmed.to_string().contains("clamps"), "{unconfirmed}");
    input.outline_clear_of_clamps = true;
    let p = cam_programs::generate_draft(&ctx(&e, &ervin), &runner, &work, &input).unwrap();
    let conn = e.db.read().unwrap();
    let stored = cam_programs::get_program(&conn, TENANT, &p.program_id)
        .unwrap()
        .unwrap();
    let milled = stored.milling.expect("milling").milled;
    assert_eq!(milled.len(), 1);
    assert_eq!(
        (milled[0].kind.as_str(), milled[0].tool_number),
        ("outline", 3)
    );
    assert_eq!(stored.cycle_time.unwrap().tool_changes, 2);
}
