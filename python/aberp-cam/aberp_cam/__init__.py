"""ADR-0129 — FreeCAD CAM runner for the ABERP Defense edition.

The wire contract with `crates/aberp-cam-wrapper` is two JSON files:
`request.json` (read) and `result.json` (written), both carrying
`schema_version`. Bump `SCHEMA_VERSION` here and `SCHEMA_VERSION` in the
wrapper together; each side pins the literal in its own tests.
"""

SCHEMA_VERSION = 1
