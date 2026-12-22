//! An encounter (FHIR R4 `Encounter.status`, as in today's ClinicFlow) and its queue token, and why a patient
//! waits at the billing counter.
//!
//! Encounter: planned → arrived → triaged → in_progress → finished, or cancelled.
//! A booked visit that must pay before check-in stays `planned` until it is paid.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncounterStatus {
    /// Booked; not checked in yet (for example, waiting to pay first).
    Planned,
    /// Checked in, waiting.
    Arrived,
    /// The nurse took vitals.
    Triaged,
    /// With the doctor.
    InProgress,
    /// Doctor tapped Finish: bill, medicines, tests.
    Finished,
    Cancelled,
}

impl EncounterStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            EncounterStatus::Planned => "planned",
            EncounterStatus::Arrived => "arrived",
            EncounterStatus::Triaged => "triaged",
            EncounterStatus::InProgress => "in_progress",
            EncounterStatus::Finished => "finished",
            EncounterStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "planned" => EncounterStatus::Planned,
            "arrived" => EncounterStatus::Arrived,
            "triaged" => EncounterStatus::Triaged,
            "in_progress" => EncounterStatus::InProgress,
            "finished" => EncounterStatus::Finished,
            "cancelled" => EncounterStatus::Cancelled,
            _ => return None,
        })
    }

    pub fn is_active(self) -> bool {
        matches!(self, EncounterStatus::Planned | EncounterStatus::Arrived | EncounterStatus::Triaged | EncounterStatus::InProgress)
    }

    /// Steps staff may take from here.
    pub fn can_go_to(self, next: EncounterStatus) -> bool {
        use EncounterStatus::*;
        matches!(
            (self, next),
            (Planned, Arrived)
                | (Planned, Cancelled)
                | (Arrived, Triaged)
                | (Arrived, InProgress)
                | (Arrived, Cancelled)
                | (Triaged, InProgress)
                | (Triaged, Cancelled)
                | (InProgress, Finished)
        )
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("an encounter cannot go from {from:?} to {to:?}")]
pub struct BadStep {
    pub from: EncounterStatus,
    pub to: EncounterStatus,
}

pub fn step(from: EncounterStatus, to: EncounterStatus) -> Result<EncounterStatus, BadStep> {
    if from.can_go_to(to) { Ok(to) } else { Err(BadStep { from, to }) }
}

/// Queue token status (today's `queue_tokens.status`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenStatus {
    Waiting,
    Called,
    Acknowledged,
    InConsultation,
    Completed,
    Skipped,
    Absent,
    Cancelled,
}

impl TokenStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TokenStatus::Waiting => "waiting",
            TokenStatus::Called => "called",
            TokenStatus::Acknowledged => "acknowledged",
            TokenStatus::InConsultation => "in_consultation",
            TokenStatus::Completed => "completed",
            TokenStatus::Skipped => "skipped",
            TokenStatus::Absent => "absent",
            TokenStatus::Cancelled => "cancelled",
        }
    }
}

/// Tags on a "Ready to bill" card (reception billing counter).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadyReason {
    DoctorFinished,
    PayBeforeTests,
    PayBeforeCheckIn,
    EarlierDue,
}

impl ReadyReason {
    pub fn label(self) -> &'static str {
        match self {
            ReadyReason::DoctorFinished => "Doctor finished",
            ReadyReason::PayBeforeTests => "Tests: pay first",
            ReadyReason::PayBeforeCheckIn => "Booked. Pay before check-in",
            ReadyReason::EarlierDue => "Earlier due",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_allowed_steps() {
        assert!(step(EncounterStatus::Arrived, EncounterStatus::InProgress).is_ok());
        assert!(step(EncounterStatus::InProgress, EncounterStatus::Finished).is_ok());
        assert!(step(EncounterStatus::Finished, EncounterStatus::Arrived).is_err());
        for s in ["planned", "arrived", "triaged", "in_progress", "finished", "cancelled"] {
            assert_eq!(EncounterStatus::parse(s).unwrap().as_str(), s);
        }
        assert!(!EncounterStatus::Finished.is_active());
    }
}
