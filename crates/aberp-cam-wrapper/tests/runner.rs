//! ADR-0129 — the wrapper's refusals, driven by a stub `freecadcmd` shell
//! script (no FreeCAD needed), plus one end-to-end run through the real
//! FreeCAD build when it is installed.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aberp_cam_wrapper::{CamError, CamRequest, CamRunner, Drill, MachineProfile};

const PINNED: &str = aberp_cam_wrapper::PINNED_FREECAD_VERSION;
const PROGRAM: &str = "%\nO1001 (JOB)\nM30\n%\n";
// sha256 of PROGRAM
fn program_sha() -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(PROGRAM.as_bytes()))
}

fn request(step: &Path) -> CamRequest {
    CamRequest {
        step_path: step.to_path_buf(),
        program_number: 1001,
        through_breakthrough_mm: 1.0,
        machine: MachineProfile {
            name: "TEST FANUC 3AX".into(),
            control: "fanuc".into(),
            max_spindle_rpm: 12000,
            clearance_above_part_mm: 10.0,
        },
        drills: vec![Drill {
            tool_number: 5,
            diameter_mm: 8.0,
            point_angle_deg: 118.0,
            spindle_rpm: 2000,
            feed_mm_min: 120.0,
            peck_depth_mm: None,
        }],
        mills: vec![],
        mill_pockets: false,
        mill_outline: false,
        outline_clear_of_clamps: false,
    }
}

/// A stub freecadcmd: writes `program` and `result` into $ABERP_CAM_OUT_DIR
/// and exits with `code`. It also records the env it was given.
fn stub(dir: &Path, result: &str, program: Option<&str>, code: i32, sleep_s: u32) -> PathBuf {
    let path = dir.join("freecadcmd");
    let program_cmd = match program {
        Some(p) => format!("printf '%s' '{p}' > \"$ABERP_CAM_OUT_DIR/program.nc\""),
        None => String::new(),
    };
    let script = format!(
        "#!/bin/sh\nsleep {sleep_s}\necho \"$FREECAD_USER_HOME\" > \"$ABERP_CAM_OUT_DIR/home.txt\"\n{program_cmd}\ncat > \"$ABERP_CAM_OUT_DIR/result.json\" <<'JSON'\n{result}\nJSON\nexit {code}\n"
    );
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn ok_result(version: &str, sha: &str) -> String {
    format!(
        r#"{{"schema_version":2,"ok":true,"error":null,"freecad_version":"{version}","program_file":"program.nc","program_sha256":"{sha}","holes":[{{"x":20.0,"y":20.0,"diameter_mm":8.0,"through":true,"tool_number":5,"z_top":12.0,"tip_z":-3.4034}}],"bores_not_drilled":[],"violations":[]}}"#
    )
}

struct Case {
    _tmp: tempfile::TempDir,
    bin: PathBuf,
    out: PathBuf,
    step: PathBuf,
}

fn case(result: &str, program: Option<&str>, code: i32) -> Case {
    let tmp = tempfile::tempdir().unwrap();
    let bin = stub(tmp.path(), result, program, code, 0);
    let out = tmp.path().join("out");
    fs::create_dir(&out).unwrap();
    let step = tmp.path().join("part.step");
    fs::write(&step, "ISO-10303-21;").unwrap();
    Case {
        _tmp: tmp,
        bin,
        out,
        step,
    }
}

fn runner(bin: &Path) -> CamRunner {
    CamRunner::new(bin, "/unused/freecad_entry.py", PINNED)
}

#[test]
fn good_result_gives_a_draft_and_isolates_freecad_home() {
    let c = case(&ok_result(PINNED, &program_sha()), Some(PROGRAM), 0);
    let draft = runner(&c.bin).run(&request(&c.step), &c.out).unwrap();
    assert_eq!(draft.program_sha256, program_sha());
    assert_eq!(draft.holes.len(), 1);
    assert!(draft.holes[0].through);
    let home = fs::read_to_string(c.out.join("home.txt")).unwrap();
    assert_eq!(home.trim(), c.out.join(".freecad-home").to_str().unwrap());
    let req: serde_json::Value =
        serde_json::from_slice(&fs::read(c.out.join("request.json")).unwrap()).unwrap();
    assert_eq!(req["schema_version"], 2);
}

#[test]
fn tampered_program_is_refused() {
    let c = case(&ok_result(PINNED, &"0".repeat(64)), Some(PROGRAM), 0);
    let err = runner(&c.bin).run(&request(&c.step), &c.out).unwrap_err();
    assert!(matches!(err, CamError::HashMismatch { .. }), "{err}");
}

#[test]
fn other_freecad_build_is_refused() {
    let c = case(
        &ok_result("27.1.0 20261216", &program_sha()),
        Some(PROGRAM),
        0,
    );
    let err = runner(&c.bin).run(&request(&c.step), &c.out).unwrap_err();
    assert!(
        matches!(err, CamError::FreeCadVersionMismatch { .. }),
        "{err}"
    );
}

#[test]
fn runner_violations_reject_the_program() {
    let result = r#"{"schema_version":2,"ok":false,"error":null,"violations":["G43 without a Z word moves the axis by the offset: G43 H1"]}"#;
    let c = case(result, Some(PROGRAM), 3);
    match runner(&c.bin).run(&request(&c.step), &c.out).unwrap_err() {
        CamError::ProgramRejected { violations } => {
            assert_eq!(violations.len(), 1);
            assert!(violations[0].starts_with("G43 without a Z word"));
        }
        other => panic!("expected ProgramRejected, got {other}"),
    }
}

#[test]
fn refused_job_carries_the_reason() {
    let result = r#"{"schema_version":2,"ok":false,"error":"HoleError: no drill in the request for hole diameter(s) [8.5] mm","violations":[]}"#;
    let c = case(result, None, 2);
    match runner(&c.bin).run(&request(&c.step), &c.out).unwrap_err() {
        CamError::JobRefused(reason) => assert!(reason.contains("[8.5]")),
        other => panic!("expected JobRefused, got {other}"),
    }
}

#[test]
fn schema_mismatch_is_refused() {
    let c = case(r#"{"schema_version":1,"ok":true}"#, Some(PROGRAM), 0);
    let err = runner(&c.bin).run(&request(&c.step), &c.out).unwrap_err();
    assert!(
        matches!(err, CamError::SchemaVersionMismatch { got: 1, .. }),
        "{err}"
    );
}

#[test]
fn ok_with_nonzero_exit_is_refused() {
    let c = case(&ok_result(PINNED, &program_sha()), Some(PROGRAM), 1);
    let err = runner(&c.bin).run(&request(&c.step), &c.out).unwrap_err();
    assert!(matches!(err, CamError::InconsistentExit(Some(1))), "{err}");
}

#[test]
fn crash_without_result_reports_the_log() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("freecadcmd");
    fs::write(&bin, "#!/bin/sh\necho 'OCCT segfault' >&2\nexit 139\n").unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let out = tmp.path().join("out");
    fs::create_dir(&out).unwrap();
    match runner(&bin)
        .run(&request(&tmp.path().join("p.step")), &out)
        .unwrap_err()
    {
        CamError::NoResult { code, log_tail } => {
            assert_eq!(code, Some(139));
            assert!(log_tail.contains("OCCT segfault"));
        }
        other => panic!("expected NoResult, got {other}"),
    }
}

#[test]
fn stuck_freecad_times_out() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = stub(tmp.path(), "{}", None, 0, 5);
    let out = tmp.path().join("out");
    fs::create_dir(&out).unwrap();
    let err = runner(&bin)
        .with_timeout(Duration::from_millis(300))
        .run(&request(&tmp.path().join("p.step")), &out)
        .unwrap_err();
    assert!(matches!(err, CamError::Timeout(_)), "{err}");
}

#[test]
fn non_empty_out_dir_is_refused() {
    let c = case(&ok_result(PINNED, &program_sha()), Some(PROGRAM), 0);
    fs::write(c.out.join("leftover.nc"), "x").unwrap();
    let err = runner(&c.bin).run(&request(&c.step), &c.out).unwrap_err();
    assert!(matches!(err, CamError::OutDirNotEmpty(_)), "{err}");
}

#[test]
fn missing_freecad_is_reported() {
    let c = case("{}", None, 0);
    let err = runner(&c.out.join("nope"))
        .run(&request(&c.step), &c.out)
        .unwrap_err();
    assert!(matches!(err, CamError::FreeCadNotFound(_)), "{err}");
}

/// End to end through the real FreeCAD build. Skips (passes, with a note)
/// when FreeCAD is not installed, e.g. on CI; set ABERP_FREECAD_CMD to
/// point at a non-default install.
#[test]
fn real_freecad_drills_the_four_hole_plate() {
    let default = "/Applications/FreeCAD.app/Contents/Resources/bin/freecadcmd";
    let fc = std::env::var("ABERP_FREECAD_CMD").unwrap_or_else(|_| default.to_string());
    if !Path::new(&fc).is_file() {
        eprintln!("skipping: no FreeCAD at {fc}");
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let entry = root.join("python/aberp-cam/freecad_entry.py");
    let step = root.join(
        "python/aberp-cad-extract/aberp_cad_extract/tests/fixtures/plate_4_through_holes.step",
    );
    let tmp = tempfile::tempdir().unwrap();
    let draft = CamRunner::new(&fc, &entry, PINNED)
        .run(&request(&step), tmp.path())
        .unwrap();
    assert_eq!(
        draft.program_sha256,
        "751e548140a43734959c22ee2e7137a31ce81eb7e23c80bdafe426b76e12d4a8"
    );
    assert_eq!(draft.holes.len(), 4);
    assert!(draft.bores_not_drilled.is_empty());
    let program = fs::read_to_string(&draft.program_path).unwrap();
    assert!(program.starts_with("%\nO1001"));
    assert!(program.contains("G0 G43 Z22.000 H5"));
    assert!(program.trim_end().ends_with("M30\n%"));
    // The Rust checker (D13) agrees with the Python one on the real output.
    assert!(aberp_cam_wrapper::fanuc_check::check_program(&program, 1001).is_empty());
}
