//! Git-friendly folder format for DCS missions.
//!
//! Planned (phase 1):
//! - one file per group / zone / trigger / static, named by a stable key instead
//!   of a Lua array index;
//! - references by stable key; runtime ids (`groupId`, `unitId`, `zoneId`) are
//!   assigned deterministically at build time;
//! - editor-only, constantly changing data (map view, dictionary counters) dropped;
//! - canonical, sorted output, so equal data gives equal bytes;
//! - import matches DCS-editor output to existing entities so diffs stay minimal,
//!   with a three-way merge against the last build snapshot in `.dcsm/`.
