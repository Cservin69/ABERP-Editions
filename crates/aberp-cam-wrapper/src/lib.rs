//! ADR-0129 — `aberp-cam-wrapper`, the Rust subprocess shim around the
//! FreeCAD CAM runner in `python/aberp-cam`.
//!
//! ## What this crate is
//!
//! One blocking call, [`CamRunner::run`]: write `request.json` into an
//! empty output directory, run FreeCAD headless
//! (`freecadcmd python/aberp-cam/freecad_entry.py`), read back
//! `result.json`, and return a [`DraftProgram`] — or a typed [`CamError`].
//!
//! The same narrow-waist shape as `aberp-cad-extract-wrapper`, with one
//! deliberate difference: the runner talks through FILES, not stdout. A
//! posted program can be long, and FreeCAD writes its own chatter to
//! stdout; nothing here is parsed from a log.
//!
//! ## What it refuses (ADR-0129 D3)
//!
//! - a result whose `schema_version` is not [`SCHEMA_VERSION`];
//! - a result made by any FreeCAD build other than the pinned one
//!   (FreeCAD's CAM API moves between weekly builds — ADR-0129 F5);
//! - a result the runner flagged (`ok: false`), with its violations or
//!   error carried verbatim;
//! - a program file whose SHA-256 is not the one the runner reported;
//! - a non-empty output directory (no mixing of two runs' files).
//!
//! FreeCAD is started with `FREECAD_USER_HOME` set to a directory inside
//! the output directory, so add-ons and preferences in the user's own
//! FreeCAD profile cannot change the program.
//!
//! ## What it is not
//!
//! Every program it returns is a **draft** (ADR-0129 D4). Storing,
//! releasing or sending a program to a machine happens elsewhere, behind
//! the Defense gate `build_profile::assert_cam_toolpaths_allowed`, and
//! after a person signs it off.

pub mod cycle_time;
pub mod fanuc_check;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Wire-contract version shared with `python/aberp-cam`
/// (`aberp_cam.SCHEMA_VERSION`). Bumped together; each side pins the
/// literal in its own tests.
pub const SCHEMA_VERSION: u32 = 2;

/// Crate version stamp, recorded next to each draft program.
pub const WRAPPER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The FreeCAD build whose output was reviewed (ADR-0129 D3, F5). A result
/// from any other build is refused; moving this pin means reviewing the new
/// golden program first (`python/aberp-cam/README.md`).
pub const PINNED_FREECAD_VERSION: &str = "27.1.0 20261209 (Git shallow)";

/// A drilling job on a real part takes seconds; a FreeCAD that has not
/// answered in five minutes is stuck, not busy.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);

/// The machine the program is posted for. Every field is required; the
/// runner refuses a null (ADR-0129 Q2: real values come off the machine).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MachineProfile {
    /// Shown in the program; no parentheses (Fanuc comment syntax).
    pub name: String,
    /// Controller family. Only `"fanuc"` in P0.
    pub control: String,
    /// The spindle's top speed; a drill asking for more is refused.
    pub max_spindle_rpm: u32,
    /// Rapid height between holes, measured from the part's top face.
    pub clearance_above_part_mm: f64,
}

/// One drill the job may use. A hole is drilled only by a drill of its
/// exact diameter; there is no nearest-size fallback.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Drill {
    /// T number on the machine (1..=999).
    pub tool_number: u32,
    pub diameter_mm: f64,
    pub point_angle_deg: f64,
    pub spindle_rpm: u32,
    pub feed_mm_min: f64,
    /// `None` ⇒ G81; `Some(depth)` ⇒ G83 peck drilling.
    pub peck_depth_mm: Option<f64>,
}

/// A CENTRE-CUTTING end mill (P2b): the programs plunge straight down.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mill {
    pub tool_number: u32,
    pub diameter_mm: f64,
    pub spindle_rpm: u32,
    pub feed_mm_min: f64,
    pub plunge_feed_mm_min: f64,
    pub step_down_mm: f64,
    /// How deep below the part's top it may go (holder clearance).
    pub max_depth_mm: f64,
}

/// What to make. Serialised verbatim as `request.json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CamRequest {
    /// The decrypted STEP file (ADR-0083 decrypt-to-temp on the caller's side).
    pub step_path: PathBuf,
    /// Fanuc O number, 1..=9999.
    pub program_number: u32,
    /// How far the full drill diameter goes past the bottom of a through hole.
    pub through_breakthrough_mm: f64,
    pub machine: MachineProfile,
    pub drills: Vec<Drill>,
    pub mills: Vec<Mill>,
    pub mill_pockets: bool,
    pub mill_outline: bool,
    /// The person asking confirmed nothing holds the part by its sides; the
    /// runner refuses an outline without it.
    pub outline_clear_of_clamps: bool,
}

#[derive(Serialize)]
struct WireRequest<'a> {
    schema_version: u32,
    #[serde(flatten)]
    request: &'a CamRequest,
}

/// One hole the program drills.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrilledHole {
    pub x: f64,
    pub y: f64,
    pub diameter_mm: f64,
    pub through: bool,
    pub tool_number: u32,
    pub z_top: f64,
    /// Z of the drill tip at full depth (the G81/G83 Z word).
    pub tip_z: f64,
}

/// A bore the program does NOT drill (side hole, hole from below, …).
/// Shown to the operator so nobody mistakes the program for the whole part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoreNotDrilled {
    pub face: String,
    pub diameter_mm: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub axis: [f64; 3],
}

/// What was milled, and what was left (P2b).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Milling {
    #[serde(default)]
    pub milled: Vec<MilledFeature>,
    #[serde(default)]
    pub not_milled: Vec<RecessNotMilled>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MilledFeature {
    /// `pocket` or `outline`.
    pub kind: String,
    pub face: Option<String>,
    pub tool_number: u32,
    pub z_top: f64,
    pub z_bottom: f64,
}

/// A recess the program leaves alone, and why. Shown to the operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecessNotMilled {
    pub face: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
struct WireResult {
    schema_version: u32,
    ok: bool,
    error: Option<String>,
    freecad_version: Option<String>,
    program_file: Option<String>,
    program_sha256: Option<String>,
    #[serde(default)]
    holes: Vec<DrilledHole>,
    #[serde(default)]
    bores_not_drilled: Vec<BoreNotDrilled>,
    #[serde(flatten)]
    milling: Milling,
    #[serde(default)]
    violations: Vec<String>,
}

/// A program FreeCAD made and the runner and wrapper both checked. A
/// draft: nobody has signed it off.
#[derive(Debug, Clone, PartialEq)]
pub struct DraftProgram {
    pub program_path: PathBuf,
    /// The FreeCAD document, for an engineer to open.
    pub job_path: PathBuf,
    /// Lower-case hex SHA-256 of the program bytes, re-computed here.
    pub program_sha256: String,
    pub freecad_version: String,
    pub holes: Vec<DrilledHole>,
    pub bores_not_drilled: Vec<BoreNotDrilled>,
    pub milling: Milling,
}

/// Failure taxonomy for [`CamRunner::run`]. One variant per observable
/// failure; don't merge them.
#[derive(Debug, Error)]
pub enum CamError {
    #[error("output directory must exist and be empty: {0}")]
    OutDirNotEmpty(PathBuf),

    #[error("could not prepare the run: {0}")]
    Io(#[from] std::io::Error),

    #[error("freecadcmd not found at {0}")]
    FreeCadNotFound(PathBuf),

    #[error("freecadcmd exceeded timeout of {0:?}")]
    Timeout(Duration),

    #[error("FreeCAD exited with code {code:?} and wrote no result.json; log: {log_tail}")]
    NoResult { code: Option<i32>, log_tail: String },

    #[error("result.json is not valid: {0}")]
    MalformedResult(#[source] serde_json::Error),

    #[error("result schema_version mismatch: expected {expected}, got {got}")]
    SchemaVersionMismatch { expected: u32, got: u32 },

    /// The request or the part is something this slice must not machine
    /// (missing drill size, stepped hole, countersink, unclassifiable
    /// hole, …). Permanent: the same input fails the same way.
    #[error("CAM job refused: {0}")]
    JobRefused(String),

    /// FreeCAD posted a program and the runner's own Fanuc check found
    /// problems with it. The program file is left in the output directory
    /// for diagnosis; it must never be used.
    #[error("posted program failed its checks: {}", violations.join("; "))]
    ProgramRejected { violations: Vec<String> },

    #[error("made by FreeCAD {got:?}, but this build is pinned to {pinned:?}")]
    FreeCadVersionMismatch { pinned: String, got: String },

    #[error("program SHA-256 mismatch: runner said {reported}, file is {actual}")]
    HashMismatch { reported: String, actual: String },

    #[error("runner reported success but exited with code {0:?}")]
    InconsistentExit(Option<i32>),
}

/// Configured runner. Cheap to clone; no global state.
#[derive(Debug, Clone)]
pub struct CamRunner {
    freecad_cmd: PathBuf,
    entry_script: PathBuf,
    pinned_freecad_version: String,
    timeout: Duration,
}

impl CamRunner {
    /// `freecad_cmd`: the `freecadcmd` binary. `entry_script`:
    /// `python/aberp-cam/freecad_entry.py`. `pinned_freecad_version`: the
    /// exact `freecad_version` string the reviewed golden was made with.
    pub fn new(
        freecad_cmd: impl Into<PathBuf>,
        entry_script: impl Into<PathBuf>,
        pinned_freecad_version: impl Into<String>,
    ) -> Self {
        Self {
            freecad_cmd: freecad_cmd.into(),
            entry_script: entry_script.into(),
            pinned_freecad_version: pinned_freecad_version.into(),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Run one job into `out_dir` (must exist and be empty).
    pub fn run(&self, req: &CamRequest, out_dir: &Path) -> Result<DraftProgram, CamError> {
        if !out_dir.is_dir() || fs::read_dir(out_dir)?.next().is_some() {
            return Err(CamError::OutDirNotEmpty(out_dir.to_path_buf()));
        }
        if !self.freecad_cmd.is_file() {
            return Err(CamError::FreeCadNotFound(self.freecad_cmd.clone()));
        }

        let fc_home = out_dir.join(".freecad-home");
        fs::create_dir(&fc_home)?;
        let request_path = out_dir.join("request.json");
        let wire = WireRequest {
            schema_version: SCHEMA_VERSION,
            request: req,
        };
        fs::write(
            &request_path,
            serde_json::to_vec_pretty(&wire).map_err(std::io::Error::other)?,
        )?;
        let log_path = out_dir.join("freecad.log");
        let log = fs::File::create(&log_path)?;

        let mut child = Command::new(&self.freecad_cmd)
            .arg(&self.entry_script)
            .env("FREECAD_USER_HOME", &fc_home)
            .env("ABERP_CAM_REQUEST", &request_path)
            .env("ABERP_CAM_OUT_DIR", out_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log))
            .spawn()?;

        let deadline = Instant::now() + self.timeout;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CamError::Timeout(self.timeout));
            }
            std::thread::sleep(Duration::from_millis(50));
        };

        let result_path = out_dir.join("result.json");
        let raw = match fs::read(&result_path) {
            Ok(raw) => raw,
            Err(_) => {
                return Err(CamError::NoResult {
                    code: status.code(),
                    log_tail: log_tail(&log_path),
                })
            }
        };
        let result: WireResult = serde_json::from_slice(&raw).map_err(CamError::MalformedResult)?;
        if result.schema_version != SCHEMA_VERSION {
            return Err(CamError::SchemaVersionMismatch {
                expected: SCHEMA_VERSION,
                got: result.schema_version,
            });
        }
        if !result.ok {
            if !result.violations.is_empty() {
                return Err(CamError::ProgramRejected {
                    violations: result.violations,
                });
            }
            return Err(CamError::JobRefused(
                result
                    .error
                    .unwrap_or_else(|| "runner gave no reason".to_string()),
            ));
        }
        if !status.success() {
            return Err(CamError::InconsistentExit(status.code()));
        }

        let got = result.freecad_version.unwrap_or_default();
        if got != self.pinned_freecad_version {
            return Err(CamError::FreeCadVersionMismatch {
                pinned: self.pinned_freecad_version.clone(),
                got,
            });
        }

        let program_path = out_dir.join(result.program_file.as_deref().unwrap_or("program.nc"));
        let actual = hex::encode(Sha256::digest(fs::read(&program_path)?));
        let reported = result.program_sha256.unwrap_or_default();
        if actual != reported {
            return Err(CamError::HashMismatch { reported, actual });
        }

        Ok(DraftProgram {
            program_path,
            job_path: out_dir.join("job.FCStd"),
            program_sha256: actual,
            freecad_version: got,
            holes: result.holes,
            bores_not_drilled: result.bores_not_drilled,
            milling: result.milling,
        })
    }
}

fn log_tail(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap_or_default();
    let start = text.len().saturating_sub(2000);
    // Back off to a char boundary so the slice never panics.
    let start = (start..text.len())
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(text.len());
    text[start..].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_version_literal_is_pinned() {
        // Pinned on both sides of the wire; aberp_cam.SCHEMA_VERSION is 2 too.
        assert_eq!(SCHEMA_VERSION, 2);
    }

    #[test]
    fn request_serialises_with_schema_version_and_null_peck() {
        let req = CamRequest {
            step_path: PathBuf::from("/p/a.step"),
            program_number: 1001,
            through_breakthrough_mm: 1.0,
            machine: MachineProfile {
                name: "M".into(),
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
        };
        let v: serde_json::Value = serde_json::to_value(WireRequest {
            schema_version: SCHEMA_VERSION,
            request: &req,
        })
        .unwrap();
        assert_eq!(v["schema_version"], 2);
        assert_eq!(v["program_number"], 1001);
        assert_eq!(v["machine"]["control"], "fanuc");
        assert!(v["drills"][0]["peck_depth_mm"].is_null());
    }

    #[test]
    fn log_tail_is_char_boundary_safe() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("log");
        fs::write(&p, "é".repeat(1500)).unwrap();
        assert!(log_tail(&p).chars().all(|c| c == 'é'));
    }
}
