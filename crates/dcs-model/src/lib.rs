//! Typed DCS mission model.
//!
//! Planned (phase 1): typed structs for coalitions, countries, groups, units,
//! waypoints, zones, triggers and options, built from the key catalogue of a real
//! mission corpus (`dcsm catalog`). Every struct keeps an `extra` table with all
//! fields it does not understand, so a `.miz -> model -> .miz` round trip never
//! loses data, even after DCS adds new fields.
