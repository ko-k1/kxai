//! Test-only fakes and fault-injection fixtures.
//!
//! This module is compiled only for the infrastructure crate's own tests, so
//! its fakes cannot be selected by production composition code.

pub(crate) mod http;
