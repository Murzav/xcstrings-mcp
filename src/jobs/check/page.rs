//! Count every issue, materialize only the requested window.
use super::{Query, invalid};
use crate::{XcStringsError, service::semantic_merge::fingerprint};
use serde::Serialize;
use serde_json::Value;

pub(super) struct Page {
    pub version: String,
    pub total: usize,
    pub rows: Vec<Value>,
    offset: usize,
    limit: usize,
    advisories: bool,
}

impl Page {
    pub fn new(query: &Query, inputs: impl Serialize) -> Result<Self, XcStringsError> {
        if !(1..=100).contains(&query.limit) {
            return Err(invalid("limit must be 1..=100"));
        }
        let version = fingerprint(&serde_json::to_vec(&(
            "translation-report-v1",
            inputs,
            &query.locales,
            query.include_advisories,
        ))?);
        match &query.expected_report_version {
            None if query.offset > 0 => {
                return Err(invalid("offset > 0 requires expected_report_version"));
            }
            Some(expected) if expected != &version => {
                return Err(invalid(
                    "report_version_mismatch: inputs changed; restart at offset zero",
                ));
            }
            _ => {}
        }
        Ok(Self {
            version,
            total: 0,
            rows: Vec::new(),
            offset: query.offset,
            limit: query.limit,
            advisories: query.include_advisories,
        })
    }

    pub fn problem(&mut self, row: impl FnOnce() -> Value) {
        if self.total >= self.offset && self.rows.len() < self.limit {
            self.rows.push(row());
        }
        self.total += 1;
    }

    pub fn advisory(&mut self, row: impl FnOnce() -> Value) {
        if self.advisories {
            self.problem(row);
        }
    }

    pub fn next_offset(&self) -> Option<usize> {
        let end = self.offset.saturating_add(self.rows.len());
        (end < self.total).then_some(end)
    }
}
