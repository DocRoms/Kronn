//! Tests of `crate::db::trust` that reach into the layers above it.
#![allow(unused_imports)]
use crate::core::trust as policy;
use crate::db::trust::*;
use crate::models::{
    EffectiveTrust, TrustApproval, TrustAuditEntry, TrustLevel, TrustProofKind, TrustProofRefusal,
    TrustScope, TrustSetBy, TrustSetting,
};
use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
#[path = "../db/trust_tests.rs"]
mod trust_tests;
