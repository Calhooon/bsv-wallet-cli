//! The wire oracle's harness, by concern: the fixture and its normalizer, the
//! worlds a fixture is served from, the recorder and the cases it records,
//! the judge of the corpus's coverage, the manifest of the recorded set, and
//! the dependents gate's text report.
//! The record, the replay and the planted cases are `tests/wire.rs`'s.

pub(crate) mod arc_stub;
pub(crate) mod cases;
pub(crate) mod cases_beta2;
pub(crate) mod cases_beta3;
pub(crate) mod cases_beta4;
pub(crate) mod cases_beta6;
pub(crate) mod cases_bounds;
pub(crate) mod cases_bundles;
pub(crate) mod cases_certificate_privacy;
pub(crate) mod cases_certificate_privileged;
pub(crate) mod cases_divergences;
pub(crate) mod cases_internalize_door;
pub(crate) mod cases_internalize_rules;
pub(crate) mod cases_named_refusals;
pub(crate) mod cases_not_spendable;
pub(crate) mod cases_one_offered;
pub(crate) mod cases_origin_gate;
pub(crate) mod cases_owner_door;
pub(crate) mod cases_page_bounds;
pub(crate) mod cases_probes;
pub(crate) mod cases_proof_64;
pub(crate) mod cases_received_held;
pub(crate) mod cases_received_rule;
pub(crate) mod cases_refusal_hold;
pub(crate) mod cases_routes;
pub(crate) mod cases_scripts;
pub(crate) mod cases_send_with;
pub(crate) mod cases_spending;
pub(crate) mod cases_spending_power;
pub(crate) mod cases_switch;
pub(crate) mod cases_window;
pub(crate) mod certificate_material;
pub(crate) mod fixture;
pub(crate) mod held_world;
pub(crate) mod judge;
pub(crate) mod manifest;
pub(crate) mod owner;
pub(crate) mod payments;
pub(crate) mod recorder;
pub(crate) mod review_race;
pub(crate) mod send_with;
pub(crate) mod send_with_callers;
pub(crate) mod store_fault_doors;
pub(crate) mod text_report;
pub(crate) mod tracker_fault;
pub(crate) mod trust;
pub(crate) mod world_names;
pub(crate) mod worlds;

/// The data of the 64-byte witnesses (GHSA-jjhc-7hvh-c3hm, BRC-237).
#[allow(dead_code)]
#[path = "../../src/test_support/proof_64.rs"]
pub(crate) mod proof_64_data;
